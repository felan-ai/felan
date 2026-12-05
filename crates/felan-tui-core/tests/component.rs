use std::rc::Rc;

use felan_tui_core::*;
use serde_json::{Value, json};

#[derive(Default)]
struct MutableText {
    focused: bool,
    value: &'static str,
    renders: usize,
    invalidations: usize,
}

impl Focusable for MutableText {
    fn focused(&self) -> bool {
        self.focused
    }
    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }
}

impl Component for MutableText {
    fn render(&mut self, width: usize) -> Lines {
        self.renders += 1;
        lines([self.value.to_string(), format!("width {width}")])
    }
    fn invalidate(&mut self) {
        self.invalidations += 1;
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }
}

#[derive(Default)]
struct MouseChild {
    event: Option<MouseEvent>,
}
impl Component for MouseChild {
    fn render(&mut self, _: usize) -> Lines {
        lines(["界"])
    }
    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        self.event = Some(event);
        Some(MouseResponse::Direct(MouseResult {
            capture: true,
            focus: true,
            render: Some(false),
            ..Default::default()
        }))
    }
}

fn render_json(lines: &Lines) -> Value {
    let strings: Vec<_> = lines.iter().map(|line| line.as_ref()).collect();
    json!(strings)
}

#[test]
fn replay_component_lifecycle() {
    let text = component_handle(MutableText {
        value: "a",
        ..Default::default()
    });
    let mouse = component_handle(MouseChild::default());
    let text_handle = erase_component(&text);
    let mouse_handle = erase_component(&mouse);
    let parent = component_handle(Container::default());
    parent.borrow_mut().add_child(text_handle.clone());
    parent.borrow_mut().add_child(mouse_handle.clone());
    parent.borrow_mut().add_child(text_handle.clone());
    let first = parent.borrow_mut().render(9);
    let cached = parent.borrow_mut().render(9);
    let initial = json!({"lines": render_json(&first), "cached": Rc::ptr_eq(&first, &cached), "renders": text.borrow().renders});
    text.borrow_mut().value = "changed";
    let changed = parent.borrow_mut().render(9);
    let updated = json!({"lines": render_json(&changed), "cached": Rc::ptr_eq(&cached, &changed)});
    parent.borrow_mut().invalidate();
    let invalidations = json!(text.borrow().invalidations);
    let event = MouseEvent {
        kind: MouseEventType::Press,
        button: MouseButton::Left,
        x: 2,
        y: 2,
        screen_x: 3,
        screen_y: 7,
        width: 9,
        height: changed.len(),
        shift: false,
        alt: false,
        ctrl: true,
        wheel_delta: None,
        click_count: None,
    };
    let dispatch = dispatch_mouse_event(&erase_component(&parent), event).unwrap();
    let target = &dispatch.target;
    let result = dispatch.result;
    let dispatched = json!({
        "result": {"handled": result.handled, "capture": result.capture, "focus": result.focus, "render": result.render},
        "target": Rc::ptr_eq(&target.component, &mouse_handle),
        "focusTarget": dispatch.focus_target.is_some_and(|target| Rc::ptr_eq(&target, &mouse_handle)),
        "originX": target.origin_x, "originY": target.origin_y, "width": target.width, "height": target.height,
        "localY": mouse.borrow().event.unwrap().y,
    });
    let retargeted = retarget_mouse_event(
        MouseEvent {
            screen_x: 1,
            screen_y: 1,
            ..event
        },
        target,
    );
    let retargeted = json!({"x": retargeted.x, "y": retargeted.y, "width": retargeted.width, "height": retargeted.height});
    parent.borrow_mut().remove_child(&text_handle);
    let removed = render_json(&parent.borrow_mut().render(9));
    parent.borrow_mut().clear();
    let cleared = render_json(&parent.borrow_mut().render(9));
    let focusable = json!([
        is_focusable(Some(&mut *text.borrow_mut())),
        is_focusable(Some(&mut *mouse.borrow_mut())),
        is_focusable(None)
    ]);
    for (name, actual, row) in [
        ("initial", initial),
        ("childUpdated", updated),
        ("invalidations", invalidations),
        ("mouse", dispatched),
        ("retarget", retargeted),
        ("removedFirst", removed),
        ("cleared", cleared),
        ("focusable", focusable),
        (
            "cursor",
            json!([
                CURSOR_MARKER,
                FAKE_CURSOR_START,
                FAKE_CURSOR_END,
                render_fake_cursor("界")
            ]),
        ),
    ]
    .into_iter()
    .zip(include_str!("../cases/component.jsonl").lines())
    .map(|((name, actual), row)| (name, actual, row))
    {
        let expected = felan_json::parse(row).unwrap();
        assert_eq!(
            felan_json::to_string(&json!([name, actual])),
            felan_json::to_string(&expected)
        );
    }
    println!("9 component cases matched");
}
