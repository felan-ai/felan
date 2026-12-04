use indexmap::IndexMap;

pub struct ElementNavigation<T> {
    states: IndexMap<String, T>,
}
impl<T> Default for ElementNavigation<T> {
    fn default() -> Self {
        Self {
            states: IndexMap::new(),
        }
    }
}
impl<T> ElementNavigation<T> {
    pub fn get(&self, id: &str) -> Option<&T> {
        self.states.get(id)
    }
    pub fn has(&self, id: &str) -> bool {
        self.states.contains_key(id)
    }
    pub fn set(&mut self, id: String, state: T) {
        self.states.insert(id, state);
        if self.states.len() > 128 {
            self.states.shift_remove_index(0);
        }
    }
    pub fn get_mut(&mut self, id: &str) -> Option<&mut T> {
        self.states.get_mut(id)
    }
    pub fn delete(&mut self, id: &str) {
        self.states.shift_remove(id);
    }
}
