use std::{cell::RefCell, rc::Rc};

pub const CURSOR_MARKER: &str = "\x1b_pi:c\x07";
pub const FAKE_CURSOR_START: &str = "\x1b_pi:fc\x07";
pub const FAKE_CURSOR_END: &str = "\x1b_pi:/fc\x07";

pub type ComponentHandle = Rc<RefCell<dyn Component>>;
pub type Lines = Rc<[Rc<str>]>;
pub type TuiHostHandle = Rc<dyn TuiHost>;

pub fn component_handle<T: Component + 'static>(component: T) -> Rc<RefCell<T>> {
    Rc::new(RefCell::new(component))
}

pub fn erase_component<T: Component + 'static>(component: &Rc<RefCell<T>>) -> ComponentHandle {
    component.clone()
}

pub fn lines(items: impl IntoIterator<Item = impl Into<Rc<str>>>) -> Lines {
    items.into_iter().map(Into::into).collect()
}

pub fn render_fake_cursor(text: &str) -> String {
    format!("{FAKE_CURSOR_START}{text}{FAKE_CURSOR_END}")
}

pub trait TuiHost {
    fn request_render(&self);
    fn terminal_rows(&self) -> usize;
}

pub trait Focusable {
    fn focused(&self) -> bool;
    fn set_focused(&mut self, focused: bool);
}

pub trait Component {
    fn render(&mut self, width: usize) -> Lines;
    fn invalidate(&mut self) {}
    fn handle_input(&mut self, _data: &str) {}
    fn handles_input(&self) -> bool {
        false
    }
    fn wants_key_release(&self) -> bool {
        false
    }
    fn captures_viewport_input(&self) -> bool {
        false
    }
    fn focusable(&mut self) -> Option<&mut dyn Focusable> {
        None
    }
    fn handle_mouse(&mut self, _event: MouseEvent) -> Option<MouseResponse> {
        None
    }
}

pub fn is_focusable(component: Option<&mut dyn Component>) -> bool {
    component.and_then(Component::focusable).is_some()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseEventType {
    Press,
    Release,
    Move,
    Drag,
    Click,
    Wheel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    None,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MouseEvent {
    pub kind: MouseEventType,
    pub button: MouseButton,
    pub x: isize,
    pub y: isize,
    pub screen_x: isize,
    pub screen_y: isize,
    pub width: usize,
    pub height: usize,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub wheel_delta: Option<isize>,
    pub click_count: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MouseResult {
    pub handled: bool,
    pub capture: bool,
    pub focus: bool,
    pub render: Option<bool>,
}

#[derive(Clone)]
pub struct MouseTarget {
    pub component: ComponentHandle,
    pub origin_x: isize,
    pub origin_y: isize,
    pub width: usize,
    pub height: usize,
}

#[derive(Clone)]
pub struct MouseDispatch {
    pub result: MouseResult,
    pub target: MouseTarget,
    pub focus_target: Option<ComponentHandle>,
}

pub enum MouseResponse {
    Direct(MouseResult),
    Forwarded(MouseDispatch),
}

pub fn dispatch_mouse_event(
    component: &ComponentHandle,
    event: MouseEvent,
) -> Option<MouseDispatch> {
    let mut child = component.borrow_mut();
    match child.handle_mouse(event)? {
        MouseResponse::Forwarded(mut dispatch) => {
            if dispatch.result.focus && child.handles_input() {
                dispatch.focus_target = Some(component.clone());
            }
            Some(dispatch)
        }
        MouseResponse::Direct(result) if result.handled || result.capture || result.focus => {
            Some(MouseDispatch {
                result: MouseResult {
                    handled: true,
                    ..result
                },
                target: MouseTarget {
                    component: component.clone(),
                    origin_x: event.screen_x - event.x,
                    origin_y: event.screen_y - event.y,
                    width: event.width,
                    height: event.height,
                },
                focus_target: result.focus.then(|| component.clone()),
            })
        }
        MouseResponse::Direct(_) => None,
    }
}

pub fn retarget_mouse_event(event: MouseEvent, target: &MouseTarget) -> MouseEvent {
    MouseEvent {
        x: event.screen_x - target.origin_x,
        y: event.screen_y - target.origin_y,
        width: target.width,
        height: target.height,
        ..event
    }
}

pub struct ChildLines {
    pub width: usize,
    pub children: Vec<ComponentHandle>,
    pub parts: Vec<Lines>,
    pub lines: Lines,
}

pub fn render_child_lines(
    children: &[ComponentHandle],
    width: usize,
    previous: Option<Rc<ChildLines>>,
) -> Rc<ChildLines> {
    let matches_previous = previous.as_ref().is_some_and(|p| {
        p.width == width
            && p.children.len() == children.len()
            && p.children
                .iter()
                .zip(children)
                .all(|(a, b)| Rc::ptr_eq(a, b))
    });
    if matches_previous && let Some(previous) = previous.as_ref() {
        for (index, child) in children.iter().enumerate() {
            let part = child.borrow_mut().render(width);
            let old = &previous.parts[index];
            if !Rc::ptr_eq(old, &part) && *old != part {
                let mut parts = previous.parts[..index].to_vec();
                parts.push(part);
                parts.extend(
                    children[index + 1..]
                        .iter()
                        .map(|child| child.borrow_mut().render(width)),
                );
                return child_lines(children, width, parts);
            }
        }
        return previous.clone();
    }
    let parts = children
        .iter()
        .map(|child| child.borrow_mut().render(width))
        .collect();
    child_lines(children, width, parts)
}

fn child_lines(children: &[ComponentHandle], width: usize, parts: Vec<Lines>) -> Rc<ChildLines> {
    let lines = if let [part] = parts.as_slice() {
        part.clone()
    } else {
        parts.iter().flat_map(|part| part.iter().cloned()).collect()
    };
    Rc::new(ChildLines {
        width,
        children: children.to_vec(),
        parts,
        lines,
    })
}

pub fn dispatch_mouse_to_child_lines(
    layout: &ChildLines,
    mut event: MouseEvent,
) -> Option<MouseDispatch> {
    if event.y < 0 {
        return None;
    }
    let mut row = event.y as usize;
    for (child, part) in layout.children.iter().zip(&layout.parts) {
        if row < part.len() {
            event.y = row as isize;
            event.height = part.len();
            return dispatch_mouse_event(child, event);
        }
        row -= part.len();
    }
    None
}

#[derive(Default)]
pub struct Container {
    pub children: Vec<ComponentHandle>,
    child_lines: Option<Rc<ChildLines>>,
}

impl Container {
    pub fn add_child(&mut self, child: ComponentHandle) {
        self.children.push(child);
    }
    pub fn remove_child(&mut self, child: &ComponentHandle) {
        if let Some(index) = self
            .children
            .iter()
            .position(|item| Rc::ptr_eq(item, child))
        {
            self.children.remove(index);
        }
    }
    pub fn clear(&mut self) {
        self.children.clear();
    }
}

impl Component for Container {
    fn invalidate(&mut self) {
        for child in &self.children {
            child.borrow_mut().invalidate();
        }
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        if event.y < 0 || event.y as usize >= event.height {
            return None;
        }
        let rendered;
        let layout = match self.child_lines.as_deref() {
            Some(layout) if layout.width == event.width => layout,
            _ => {
                rendered = render_child_lines(&self.children, event.width, None);
                &rendered
            }
        };
        dispatch_mouse_to_child_lines(layout, event).map(MouseResponse::Forwarded)
    }

    fn render(&mut self, width: usize) -> Lines {
        let layout = render_child_lines(&self.children, width, self.child_lines.take());
        let result = layout.lines.clone();
        self.child_lines = Some(layout);
        result
    }
}
