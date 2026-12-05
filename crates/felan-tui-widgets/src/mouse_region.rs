use std::boxed::Box;

use felan_tui_core::{
    Component, ComponentHandle, Lines, MouseEvent, MouseResponse, MouseResult, dispatch_mouse_event,
};

pub type MouseRegionHandler = Box<dyn FnMut(MouseEvent) -> Option<MouseResult>>;

pub struct MouseRegion {
    child: ComponentHandle,
    on_mouse: MouseRegionHandler,
}

impl MouseRegion {
    pub fn new(child: ComponentHandle, on_mouse: MouseRegionHandler) -> Self {
        Self { child, on_mouse }
    }
}

impl Component for MouseRegion {
    fn render(&mut self, width: usize) -> Lines {
        self.child.borrow_mut().render(width)
    }

    fn handle_mouse(&mut self, event: MouseEvent) -> Option<MouseResponse> {
        dispatch_mouse_event(&self.child, event)
            .map(MouseResponse::Forwarded)
            .or_else(|| (self.on_mouse)(event).map(MouseResponse::Direct))
    }

    fn invalidate(&mut self) {
        self.child.borrow_mut().invalidate();
    }
}
