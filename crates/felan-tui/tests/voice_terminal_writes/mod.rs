use super::*;
use std::{future::Future, pin::Pin, sync::Mutex, time::Duration};

use felan_tui_core::{colors::TerminalColorMode, terminal_image::TerminalCapabilities};
use felan_tui_input::set_kitty_protocol_active;
use felan_voice_protocol::{Listener, Subscription};
use serde_json::json;

struct RecordedTerminal {
    writes: Rc<RefCell<Vec<String>>>,
    stops: Rc<Cell<usize>>,
}
impl Terminal for RecordedTerminal {
    fn start(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn stop(&mut self) -> std::io::Result<()> {
        self.stops.set(self.stops.get() + 1);
        Ok(())
    }
    fn write(&mut self, data: &str) -> std::io::Result<()> {
        self.writes.borrow_mut().push(data.into());
        Ok(())
    }
    fn columns(&self) -> usize {
        100
    }
    fn rows(&self) -> usize {
        24
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct RecordedEngine {
    status: Mutex<Arc<VoiceStatus>>,
    commands: Mutex<Vec<VoiceCommand>>,
}
impl VoiceEngineHandle for RecordedEngine {
    fn status(&self) -> Arc<VoiceStatus> {
        self.status.lock().unwrap().clone()
    }
    fn dispatch(&self, command: VoiceCommand) {
        self.commands.lock().unwrap().push(command);
    }
    fn on_status(&self, _: Listener<Arc<VoiceStatus>>) -> Subscription {
        Subscription::empty()
    }
    fn close<'a, 'b>(&'a self) -> Pin<Box<dyn Future<Output = VoiceResult<()>> + Send + 'b>>
    where
        'a: 'b,
        Self: 'b,
    {
        panic!("the terminal must not close the engine")
    }
}

#[tokio::test]
async fn original_complete_terminal_writes() {
    let records = felan_json::parse(include_str!("../voice-input-cases.json")).unwrap();
    let mut matched = 0;
    for record in records.as_array().unwrap() {
        let name = record["name"].as_str().unwrap();
        set_kitty_protocol_active(record["kitty"].as_bool().unwrap());
        let writes = Rc::new(RefCell::new(Vec::new()));
        let stops = Rc::new(Cell::new(0));
        let engine = Arc::new(RecordedEngine {
            status: Mutex::new(Arc::new(
                serde_json::from_value(record["initial"].clone()).unwrap(),
            )),
            commands: Mutex::default(),
        });
        let themes = Rc::new(RefCell::new(
            ClientThemes::new(
                "felan-dark".into(),
                None,
                ClientThemes::appearance_hint("0;0"),
                ThemeOptions {
                    mode: TerminalColorMode::TrueColor,
                    attributes: true,
                },
            )
            .unwrap(),
        ));
        let input = Rc::new(RefCell::new(VoiceInput::default()));
        let reporting = Rc::new(Cell::new(false));
        let mut tui = voice_tui(
            RecordedTerminal {
                writes: writes.clone(),
                stops: stops.clone(),
            },
            engine.clone(),
            themes,
            input.clone(),
            reporting.clone(),
            Arc::new(Notify::new()),
            TerminalCapabilities {
                images: None,
                true_color: true,
                hyperlinks: false,
            },
        );
        start_terminal(&mut tui, engine.as_ref(), &reporting).unwrap();
        tui.set_terminal_color_scheme_notifications(true).unwrap();
        let colors = tui
            .query_terminal_colors(Duration::from_secs(1), None)
            .unwrap();
        tui.feed_input(b"\x1b[?1;2c").unwrap();
        tui.render_now(true).unwrap();
        for step in record["steps"].as_array().unwrap() {
            if let Some(data) = step["input"].as_str() {
                tui.feed_input(data.as_bytes()).unwrap();
            }
            if let Some(change) = step["update"].as_object() {
                let mut status = serde_json::to_value(engine.status()).unwrap();
                for (key, value) in change {
                    status[key] = value.clone();
                }
                *engine.status.lock().unwrap() = Arc::new(serde_json::from_value(status).unwrap());
                tui.request_render();
                tui.render_now(true).unwrap();
            }
            if step["abort"] == true {
                input.borrow_mut().quitting = true;
            }
        }
        let tui = Rc::new(RefCell::new(tui));
        let (reader, _writer) = tokio::io::duplex(64);
        drive_voice(
            tui.clone(),
            reader,
            engine.clone(),
            input.clone(),
            reporting.clone(),
            Cancellation::new(),
            std::future::ready(()),
        )
        .await
        .unwrap();
        stop_terminal(&mut tui.borrow_mut(), engine.as_ref(), &input, &reporting).unwrap();
        drop(colors);
        assert_eq!(stops.get(), 1, "{name}, terminal stops");
        assert_eq!(
            json!(*engine.commands.lock().unwrap()),
            record["expected"],
            "{name}, commands"
        );
        let actual = writes.borrow();
        let expected = record["writes"].as_array().unwrap();
        assert_eq!(
            actual.len(),
            expected.len(),
            "{name}, write count, actual lengths {:?}, expected lengths {:?}",
            actual.iter().map(String::len).collect::<Vec<_>>(),
            expected
                .iter()
                .map(|value| value.as_str().unwrap().len())
                .collect::<Vec<_>>()
        );
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(actual, expected.as_str().unwrap(), "{name}, write {index}");
        }
        matched += 1;
    }
    set_kitty_protocol_active(false);
    assert_eq!(matched, 28);
    println!("{matched} complete original terminal write scripts matched");
}
