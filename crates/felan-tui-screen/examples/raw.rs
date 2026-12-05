#[cfg(unix)]
fn main() -> std::io::Result<()> {
    use std::{cell::RefCell, io, rc::Rc};

    use felan_tui_core::{Component, Lines, component_handle, lines};
    use felan_tui_screen::{ProcessTerminal, Tui, TuiOptions, UnixInput, drive_unix, run_local};
    use tokio::sync::oneshot;

    struct Prompt(Option<oneshot::Sender<()>>);
    impl Component for Prompt {
        fn render(&mut self, _width: usize) -> Lines {
            lines(["Raw mode active. Press q to exit."])
        }
        fn handles_input(&self) -> bool {
            true
        }
        fn handle_input(&mut self, data: &str) {
            if matches!(data, "q" | "\x03")
                && let Some(exit) = self.0.take()
            {
                let _ = exit.send(());
            }
        }
    }

    run_local(async {
        let input = UnixInput::open()?;
        let (sender, receiver) = oneshot::channel();
        let prompt = component_handle(Prompt(Some(sender)));
        let mut tui = Tui::new(ProcessTerminal::new(), TuiOptions::default());
        tui.add_child(prompt.clone());
        tui.set_focus(Some(prompt));
        let _ = drive_unix(Rc::new(RefCell::new(tui)), input, receiver).await?;
        Ok::<(), io::Error>(())
    })?
}

#[cfg(not(unix))]
fn main() {
    eprintln!("This example needs a Unix terminal.");
}
