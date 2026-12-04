use std::{cell::RefCell, rc::Rc};

use felan_tui_core::{ComponentHandle, erase_component};

use crate::{HStack, ScrollView, Stack, StackEntry, StackOptions, VStack};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LayoutViewport {
    pub width: usize,
    pub height: usize,
}

pub type ScrollViewHandle = Rc<RefCell<ScrollView>>;

#[derive(Clone)]
pub enum LayoutComponent {
    Leaf(ComponentHandle),
    Vertical(Rc<RefCell<VStack>>),
    Horizontal(Rc<RefCell<HStack>>),
    Scroll(ScrollViewHandle),
}

pub enum LayoutNode {
    Stack {
        horizontal: bool,
        entries: Rc<Vec<StackEntry>>,
        options: StackOptions,
    },
    Scroll {
        child: LayoutComponent,
        state: ScrollViewHandle,
    },
}

pub fn get_layout_node(component: &LayoutComponent) -> Option<LayoutNode> {
    fn stack_node<const HORIZONTAL: bool>(stack: &Stack<HORIZONTAL>) -> LayoutNode {
        LayoutNode::Stack {
            horizontal: HORIZONTAL,
            entries: stack.entries.clone(),
            options: stack.options,
        }
    }

    match component {
        LayoutComponent::Leaf(_) => None,
        LayoutComponent::Vertical(stack) => Some(stack_node(&*stack.borrow())),
        LayoutComponent::Horizontal(stack) => Some(stack_node(&*stack.borrow())),
        LayoutComponent::Scroll(scroll) => Some(LayoutNode::Scroll {
            child: scroll.borrow().child.clone(),
            state: scroll.clone(),
        }),
    }
}

impl LayoutComponent {
    pub fn component(&self) -> ComponentHandle {
        match self {
            Self::Leaf(handle) => handle.clone(),
            Self::Vertical(handle) => erase_component(handle),
            Self::Horizontal(handle) => erase_component(handle),
            Self::Scroll(handle) => erase_component(handle),
        }
    }
}

impl From<ComponentHandle> for LayoutComponent {
    fn from(handle: ComponentHandle) -> Self {
        Self::Leaf(handle)
    }
}

impl From<Rc<RefCell<VStack>>> for LayoutComponent {
    fn from(handle: Rc<RefCell<VStack>>) -> Self {
        Self::Vertical(handle)
    }
}

impl From<Rc<RefCell<HStack>>> for LayoutComponent {
    fn from(handle: Rc<RefCell<HStack>>) -> Self {
        Self::Horizontal(handle)
    }
}

impl From<ScrollViewHandle> for LayoutComponent {
    fn from(handle: ScrollViewHandle) -> Self {
        Self::Scroll(handle)
    }
}
