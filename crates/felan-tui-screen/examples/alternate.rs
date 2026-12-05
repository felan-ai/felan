#[cfg(unix)]
fn main() -> std::io::Result<()> {
    use std::{cell::RefCell, io, rc::Rc};

    use felan_tui_core::{Component, Lines, component_handle, lines};
    use felan_tui_screen::{
        AltScreenOptions, ProcessTerminal, Tui, TuiOptions, UnixInput, drive_unix, run_local,
    };
    use tokio::sync::oneshot;

    struct Transcript {
        rows: Lines,
        exit: Option<oneshot::Sender<()>>,
    }

    impl Component for Transcript {
        fn render(&mut self, _width: usize) -> Lines {
            self.rows.clone()
        }
        fn handles_input(&self) -> bool {
            true
        }
        fn handle_input(&mut self, data: &str) {
            if matches!(data, "q" | "\x03")
                && let Some(exit) = self.exit.take()
            {
                let _ = exit.send(());
            }
        }
    }

    run_local(async {
        let input = UnixInput::open()?;
        let (sender, receiver) = oneshot::channel();
        let transcript = component_handle(Transcript {
            rows: lines((1..=48).map(|row| format!("Transcript row {row:02}"))),
            exit: Some(sender),
        });
        let mut tui = Tui::new_alternate(
            ProcessTerminal::new(),
            TuiOptions::default(),
            AltScreenOptions::default(),
        );
        tui.add_child(transcript.clone());
        tui.set_focus(Some(transcript));
        let tui = Rc::new(RefCell::new(tui));
        let app = async {
            receiver.await.map_err(io::Error::other)?;
            tui.borrow_mut().stop(true)
        };
        if let felan_tui_screen::DriveExit::Application(result) =
            drive_unix(tui.clone(), input, app).await?
        {
            result?;
        }
        Ok::<(), io::Error>(())
    })?
}

#[cfg(not(unix))]
fn main() {
    eprintln!("This example needs a Unix terminal.");
}
