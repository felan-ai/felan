use std::{
    cell::RefCell,
    future::{Future, pending},
    io,
    rc::Rc,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    task::LocalSet,
    time::{Instant, sleep_until},
};

use crate::Tui;

pub type SharedTui = Rc<RefCell<Tui>>;

#[derive(Debug, PartialEq, Eq)]
pub enum DriveExit<T> {
    Application(T),
    EndOfInput,
}

pub async fn drive<R, F, T>(tui: SharedTui, input: R, application: F) -> io::Result<DriveExit<T>>
where
    R: AsyncRead + Unpin,
    F: Future<Output = T>,
{
    drive_with_resize(tui, input, pending(), application).await
}

#[cfg(unix)]
pub async fn drive_unix<R, F, T>(
    tui: SharedTui,
    input: R,
    application: F,
) -> io::Result<DriveExit<T>>
where
    R: AsyncRead + Unpin,
    F: Future<Output = T>,
{
    use tokio::signal::unix::{SignalKind, signal};

    let mut resize = signal(SignalKind::window_change())?;
    drive_with_resize(
        tui,
        input,
        std::future::poll_fn(|cx| resize.poll_recv(cx)),
        application,
    )
    .await
}

pub fn run_local<F: Future>(application: F) -> io::Result<F::Output> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = LocalSet::new();
    Ok(local.block_on(&runtime, application))
}

struct TerminalLease(SharedTui);

impl TerminalLease {
    fn stop(&self) -> io::Result<()> {
        let mut tui = self.0.borrow_mut();
        if tui.is_running() {
            tui.stop(false)?;
        }
        Ok(())
    }
}

impl Drop for TerminalLease {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

async fn wait_until(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        sleep_until(deadline).await;
    } else {
        pending().await
    }
}

async fn drive_with_resize<R, S, F, T>(
    tui: SharedTui,
    mut input: R,
    resize: S,
    application: F,
) -> io::Result<DriveExit<T>>
where
    R: AsyncRead + Unpin,
    S: Future<Output = Option<()>>,
    F: Future<Output = T>,
{
    let lease = TerminalLease(tui.clone());
    let schedule = {
        let mut tui = tui.borrow_mut();
        if !tui.is_running() {
            tui.start()?;
        }
        tui.render_schedule()
    };
    let mut buffer = [0; 8192];
    let mut resize_ended = false;
    tokio::pin!(application, resize);
    let result = loop {
        let (running, terminal_deadline, color_deadline, viewport_deadline) = {
            let tui = tui.borrow();
            (
                tui.is_running(),
                tui.terminal().next_deadline(),
                tui.next_color_query_deadline(),
                tui.next_viewport_deadline(),
            )
        };
        let render_pending = tui.borrow().render_requested();
        tokio::select! {
            result = &mut application => break DriveExit::Application(result),
            read = input.read(&mut buffer), if running => {
                let mut tui = tui.borrow_mut();
                let count = read?;
                if count == 0 {
                    tui.end_input()?;
                    tui.flush_render()?;
                    break DriveExit::EndOfInput;
                }
                tui.feed_input(&buffer[..count])?;
            }
            signal = &mut resize, if !resize_ended => {
                if signal.is_some() {
                    tui.borrow_mut().resize()?;
                } else {
                    resize_ended = true;
                }
            }
            _ = wait_until(terminal_deadline.filter(|_| running).map(Instant::from_std)) => {
                tui.borrow_mut().service_terminal_timeout(Instant::now().into_std())?;
            }
            _ = wait_until(color_deadline.map(Instant::from_std)) => {
                tui.borrow_mut().expire_color_queries(Instant::now().into_std());
            }
            _ = wait_until(viewport_deadline.filter(|_| running).map(Instant::from_std)) => {
                tui.borrow_mut().service_viewport_timeout(Instant::now().into_std());
            }
            _ = async {}, if render_pending => { tui.borrow_mut().flush_render()?; }
            _ = schedule.wake.notified() => ()
        }
    };
    lease.stop()?;
    Ok(result)
}
