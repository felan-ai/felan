#[derive(Debug)]
pub struct UndoStack<T> {
    snapshots: Vec<T>,
}

impl<T> Default for UndoStack<T> {
    fn default() -> Self {
        Self {
            snapshots: Vec::new(),
        }
    }
}

impl<T> UndoStack<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, state: &T)
    where
        T: Clone,
    {
        self.snapshots.push(state.clone());
    }

    pub fn pop(&mut self) -> Option<T> {
        self.snapshots.pop()
    }

    pub fn clear(&mut self) {
        self.snapshots.clear();
    }

    pub fn len(&self) -> usize {
        self.snapshots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }
}
