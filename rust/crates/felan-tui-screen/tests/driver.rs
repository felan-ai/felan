use std::{
    cell::{Cell, RefCell},
    future::{pending, poll_fn},
    io,
    pin::{Pin, pin},
    rc::Rc,
    task::Poll,
    time::Duration,
};

use felan_tui_core::{Component, Lines, TuiHostHandle, component_handle, lines};
use felan_tui_screen::{DriveExit, SharedTui, Terminal, Tui, TuiOptions, drive, run_local};
use tokio::{
    io::{AsyncWriteExt, duplex},
    sync::oneshot,
    time::{Instant, advance, pause, timeout},
};

struct FakeTerminal(Rc<Cell<bool>>);

impl Terminal for FakeTerminal {
    fn start(&mut self) -> io::Result<()> {
        self.0.set(true);
        Ok(())
    }
    fn stop(&mut self) -> io::Result<()> {
        self.0.set(false);
        Ok(())
    }
    fn write(&mut self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn columns(&self) -> usize {
        80
    }
    fn rows(&self) -> usize {
        24
    }
}

struct Editor {
    host: TuiHostHandle,
    initial: Option<oneshot::Sender<()>>,
    edited: Option<oneshot::Sender<String>>,
    text: String,
}

impl Component for Editor {
    fn render(&mut self, _width: usize) -> Lines {
        if let Some(initial) = self.initial.take() {
            let _ = initial.send(());
            self.host.request_render();
        }
        if !self.text.is_empty()
            && let Some(edited) = self.edited.take()
        {
            let _ = edited.send(self.text.clone());
        }
        lines([self.text.as_str()])
    }

    fn handles_input(&self) -> bool {
        true
    }
    fn handle_input(&mut self, data: &str) {
        self.text.push_str(data);
    }
}

fn fixture() -> (
    SharedTui,
    Rc<Cell<bool>>,
    oneshot::Receiver<()>,
    oneshot::Receiver<String>,
) {
    let raw = Rc::new(Cell::new(false));
    let mut tui = Tui::new(FakeTerminal(raw.clone()), TuiOptions::default());
    let (initial, initial_rx) = oneshot::channel();
    let (edited, edited_rx) = oneshot::channel();
    let editor = component_handle(Editor {
        host: tui.host(),
        initial: Some(initial),
        edited: Some(edited),
        text: String::new(),
    });
    tui.add_child(editor.clone());
    tui.set_focus(Some(editor));
    (Rc::new(RefCell::new(tui)), raw, initial_rx, edited_rx)
}

#[test]
fn driver_runs_local_tasks_and_renders_after_input() {
    let (tui, raw, initial, edited) = fixture();
    let result = run_local(async {
        let (reader, mut writer) = duplex(8);
        let app = async {
            let task = tokio::task::spawn_local(async move {
                initial.await.unwrap();
                writer.write_all(b"q").await.unwrap();
                let result = edited.await.unwrap();
                (writer, result)
            });
            task.await.unwrap()
        };
        let exit = timeout(Duration::from_secs(5), drive(tui, reader, app))
            .await
            .unwrap()
            .unwrap();
        match exit {
            DriveExit::Application((_, data)) => data,
            DriveExit::EndOfInput => panic!("Unexpected end of input"),
        }
    })
    .unwrap();
    assert_eq!(result, "q");
    assert!(!raw.get());
}

#[test]
fn dropping_driver_releases_terminal_while_tui_is_retained() {
    let (tui, raw, initial, _edited) = fixture();
    let remaining = tui.clone();
    run_local(async {
        let (reader, _writer) = duplex(8);
        let mut driver = Box::pin(drive(tui, reader, pending::<()>()));
        tokio::select! {
            result = timeout(Duration::from_secs(5), initial) => result.unwrap().unwrap(),
            result = &mut driver => panic!("Driver stopped before cancellation: {result:?}"),
        }
        assert!(raw.get());
        drop(driver);
        assert!(!raw.get());
        assert!(!remaining.borrow().is_running());
    })
    .unwrap();
}

#[test]
fn driver_merges_pending_frames_and_input_can_preempt_the_timer() {
    struct Frames(Rc<RefCell<Vec<Instant>>>);
    impl Component for Frames {
        fn render(&mut self, _: usize) -> Lines {
            self.0.borrow_mut().push(Instant::now());
            lines(["frame"])
        }

        fn handles_input(&self) -> bool {
            true
        }
    }

    async fn poll_driver<F: Future>(mut driver: Pin<&mut F>) {
        poll_fn(|cx| {
            assert!(driver.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }

    run_local(async {
        pause();
        let started = Instant::now();
        let frames = Rc::new(RefCell::new(Vec::new()));
        let mut tui = Tui::new(FakeTerminal(Rc::default()), TuiOptions::default());
        let component = component_handle(Frames(frames.clone()));
        tui.add_child(component.clone());
        tui.set_focus(Some(component));
        let tui = Rc::new(RefCell::new(tui));
        let (reader, mut writer) = duplex(8);
        let mut driver = pin!(drive(tui.clone(), reader, pending::<()>()));
        let ms = Duration::from_millis;

        poll_driver(driver.as_mut()).await;
        assert_eq!(&*frames.borrow(), &[started]);
        for _ in 0..15 {
            tui.borrow().request_render();
            advance(ms(1)).await;
            poll_driver(driver.as_mut()).await;
        }
        assert_eq!(&*frames.borrow(), &[started]);

        advance(ms(3)).await;
        poll_driver(driver.as_mut()).await;
        assert_eq!(&*frames.borrow(), &[started, started + ms(18)]);
        tui.borrow().request_render();
        advance(ms(1)).await;
        poll_driver(driver.as_mut()).await;
        writer.write_all(b"q").await.unwrap();
        poll_driver(driver.as_mut()).await;
        assert_eq!(
            &*frames.borrow(),
            &[started, started + ms(18), started + ms(19)]
        );

        advance(ms(100)).await;
        poll_driver(driver.as_mut()).await;
        assert_eq!(frames.borrow().len(), 3);
        tui.borrow().request_render();
        poll_driver(driver.as_mut()).await;
        assert_eq!(frames.borrow().last(), Some(&(started + ms(119))));
    })
    .unwrap();
}
