use std::{cell::Cell, rc::Rc, time::Duration};

use felan_tui_core::terminal_colors::TerminalColors;
use felan_tui_screen::Tui;

#[derive(Default)]
pub(super) struct TitleSync {
    last_input: Option<(String, String)>,
    shown: Option<String>,
}

impl TitleSync {
    pub(super) fn update(&mut self, name: &str, cwd: &str, write: impl FnOnce(&str)) {
        if self
            .last_input
            .as_ref()
            .is_some_and(|(previous, directory)| previous == name && directory == cwd)
        {
            return;
        }
        self.last_input = Some((name.into(), cwd.into()));
        let title = terminal_title(name, cwd);
        if self.shown.as_ref() != Some(&title) {
            write(&title);
            self.shown = Some(title);
        }
    }
}

fn terminal_title(name: &str, cwd: &str) -> String {
    let sanitize = |text: &str| {
        text.split(|c: char| c.is_control() || c.is_whitespace() || c == '\u{feff}')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let name = sanitize(name);
    if !name.is_empty() {
        return name;
    }
    let directory = cwd.trim_end_matches(['/', '\\']);
    let folder = if directory.is_empty() {
        cwd
    } else {
        directory.rsplit(['/', '\\']).next().unwrap_or_default()
    };
    let folder = sanitize(folder);
    if folder.is_empty() {
        ".".into()
    } else {
        folder
    }
}

pub(super) fn watch_colors(
    tui: &mut Tui,
    timeout: Duration,
    publish: impl Fn(TerminalColors) + 'static,
) {
    let publish = Rc::new(publish);
    let replied_late = Rc::new(Cell::new(false));
    let on_late = {
        let (publish, replied_late) = (publish.clone(), replied_late.clone());
        Box::new(move |colors| {
            replied_late.set(true);
            publish(colors);
        })
    };
    if let Ok(initial) = tui.query_terminal_colors(timeout, Some(on_late)) {
        tokio::task::spawn_local(async move {
            if let Ok(colors) = initial.await
                && !replied_late.get()
            {
                publish(colors);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use felan_tui_screen::{Terminal, TuiOptions};
    use tokio::{sync::mpsc, task::LocalSet};

    use super::*;

    #[test]
    fn title_uses_folder_before_attach_and_only_writes_changes() {
        let mut sync = TitleSync::default();
        let mut titles = Vec::new();
        for (name, cwd) in [
            ("", "/tmp/work/"),
            ("", "C:\\work\\"),
            (" \x1bReview\n  draft\u{feff}", "/tmp/work"),
            ("Review draft", "/tmp/elsewhere"),
            ("", "/"),
        ] {
            sync.update(name, cwd, |title| titles.push(title.to_owned()));
        }
        assert_eq!(
            titles,
            ["work", "Review draft", "/"],
            "apps/felan/src/client/session-title.ts:4-10 and packages/ext-session-title/src/view.ts:3-13"
        );
    }

    struct Sink;

    impl Terminal for Sink {
        fn start(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn stop(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn write(&mut self, _: &str) -> io::Result<()> {
            Ok(())
        }
        fn columns(&self) -> usize {
            80
        }
        fn rows(&self) -> usize {
            40
        }
    }

    #[tokio::test]
    async fn applies_colors_that_arrive_after_the_deadline() {
        LocalSet::new()
            .run_until(async {
                let mut tui = Tui::new(Sink, TuiOptions::default());
                let (send, mut received) = mpsc::unbounded_channel();
                watch_colors(&mut tui, Duration::from_secs(1), move |colors| {
                    let _ = send.send(colors);
                });
                tui.expire_color_queries(tui.next_color_query_deadline().expect("query deadline"));
                assert_eq!(
                    received.recv().await,
                    Some(TerminalColors::default()),
                    "apps/felan/src/tui/run.ts:121-125 applies the initial result"
                );
                tui.handle_terminal_input("\x1b]11;#112233\x07");
                tui.handle_terminal_input("\x1b[?1;2c");
                assert_eq!(
                    received
                        .try_recv()
                        .expect("late reply")
                        .background
                        .map(|rgb| (rgb.r, rgb.g, rgb.b)),
                    Some((17., 34., 51.)),
                    "apps/felan/src/tui/run.ts:121-125 applies the late reply"
                );
            })
            .await;
    }
}
