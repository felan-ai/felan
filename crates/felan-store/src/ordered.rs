use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

pub(crate) struct Ordered<T> {
    values: HashMap<Arc<str>, (u64, T)>,
    order: BTreeMap<u64, Arc<str>>,
    next: u64,
}

impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Self {
            values: HashMap::new(),
            order: BTreeMap::new(),
            next: 0,
        }
    }
}

impl<T> Ordered<T> {
    pub(crate) fn get(&self, id: &str) -> Option<&T> {
        self.entry(id).map(|(_, value)| value)
    }

    pub(crate) fn entry(&self, id: &str) -> Option<(u64, &T)> {
        self.values.get(id).map(|(index, value)| (*index, value))
    }

    pub(crate) fn get_mut(&mut self, id: &str) -> Option<&mut T> {
        self.values.get_mut(id).map(|(_, value)| value)
    }

    pub(crate) fn insert(&mut self, id: &str, value: T) {
        if let Some(old) = self.get_mut(id) {
            *old = value;
        } else {
            self.place(id, self.next, value);
            self.next += 1;
        }
    }

    pub(crate) fn place(&mut self, id: &str, position: u64, value: T) {
        let id: Arc<str> = id.into();
        self.order.insert(position, id.clone());
        self.values.insert(id, (position, value));
    }

    pub(crate) fn remove(&mut self, id: &str) -> Option<(u64, T)> {
        let (position, value) = self.values.remove(id)?;
        self.order.remove(&position);
        Some((position, value))
    }

    pub(crate) fn preceding(&self, position: u64) -> Option<&str> {
        self.order
            .range(..position)
            .next_back()
            .map(|(_, id)| id.as_ref())
    }

    pub(crate) fn keys(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.order.values().map(Arc::as_ref)
    }

    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = (&str, &T)> {
        self.keys().map(|id| (id, &self.values[id].1))
    }

    pub(crate) fn values(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.iter().map(|(_, value)| value)
    }
}
