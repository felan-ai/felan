use std::{
    cell::RefCell,
    rc::Rc,
    task::{Context, Poll, Waker},
};

use felan_tui_core::utils::{autocomplete_boundary, autocomplete_separator};
use felan_tui_widgets::{SelectList, SelectListLayoutOptions};

use super::{Editor, State};
use crate::{
    AutocompleteItem, AutocompleteProvider, AutocompleteSuggestions, CancellationToken,
    CompletionFuture,
    text::{Action, byte, js_space},
};

#[derive(Clone, Copy)]
struct Request {
    force: bool,
    tab: bool,
    timer: Option<u64>,
}

struct Active {
    request: Request,
    snapshot: State,
    cancel: CancellationToken,
    future: CompletionFuture<Option<AutocompleteSuggestions>>,
}

pub(super) struct Menu {
    pub(super) list: SelectList,
    pub(super) prefix: String,
    pub(super) mouse_selected: Rc<RefCell<Option<AutocompleteItem>>>,
    force: bool,
}

pub(super) struct CompletionState {
    provider: Option<Rc<dyn AutocompleteProvider>>,
    pub(super) triggers: Vec<char>,
    pub(super) max_visible: usize,
    pub(super) menu: Option<Menu>,
    queued: Option<Request>,
    active: Option<Active>,
    abort: Option<CancellationToken>,
    next_id: u64,
    waker: Option<Waker>,
}

impl CompletionState {
    pub(super) fn new(max_visible: usize) -> Self {
        Self {
            provider: None,
            max_visible,
            menu: None,
            queued: None,
            active: None,
            abort: None,
            next_id: 0,
            waker: None,
            triggers: vec!['@', '#'],
        }
    }

    pub(super) fn matches_trigger(&self, before: &str) -> bool {
        let wrapped = |c| matches!(c, '(' | '[' | '{' | '<' | '`');
        if let Some((head, quoted)) = before.rsplit_once("@\"")
            && !quoted.contains('"')
            && autocomplete_boundary(head.trim_end_matches(wrapped))
        {
            return true;
        }
        let word = before
            .rsplit(|c: char| autocomplete_separator(c.encode_utf8(&mut [0; 4])))
            .next()
            .unwrap_or("")
            .trim_start_matches(wrapped);
        word.starts_with(|c| self.triggers.contains(&c))
    }

    fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker.wake_by_ref();
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AutocompleteTimer {
    pub revision: u64,
    pub delay_ms: u64,
}

impl Editor {
    pub fn is_showing_autocomplete(&self) -> bool {
        self.completion.menu.is_some()
    }

    pub(super) fn slash_context(&self) -> bool {
        self.state.line == 0
            && self
                .before_cursor()
                .trim_start_matches(js_space)
                .starts_with('/')
    }

    pub(super) fn slash_name_context(&self) -> bool {
        self.slash_context()
            && !self
                .before_cursor()
                .trim_start_matches(js_space)
                .contains(' ')
    }

    pub fn autocomplete_max_visible(&self) -> usize {
        self.completion.max_visible
    }

    pub(super) fn replace_provider(&mut self, provider: Option<Rc<dyn AutocompleteProvider>>) {
        self.cancel_autocomplete();
        let triggers = &mut self.completion.triggers;
        triggers.truncate(2);
        if let Some(provider) = &provider {
            for &c in provider.trigger_characters() {
                if c != '/' && c.len_utf16() == 1 && !js_space(c) && !triggers.contains(&c) {
                    triggers.push(c);
                }
            }
        }
        self.completion.provider = provider;
    }

    pub fn force_file_autocomplete(&mut self, explicit_tab: bool) {
        self.request_autocomplete(true, explicit_tab);
    }

    pub(super) fn request_autocomplete(&mut self, force: bool, tab: bool) {
        let Some(provider) = &self.completion.provider else {
            return;
        };
        if force && !provider.should_trigger_file_completion(&self.state.lines, self.cursor()) {
            return;
        }
        let debounce = !force && !tab && self.completion.matches_trigger(self.before_cursor());
        if let Some(abort) = self.completion.abort.take() {
            abort.cancel();
        }
        self.completion.next_id = self.completion.next_id.wrapping_add(1);
        self.completion.queued = Some(Request {
            force,
            tab,
            timer: debounce.then_some(self.completion.next_id),
        });
        self.completion.wake();
    }

    pub(super) fn update_autocomplete(&mut self) {
        if let Some(menu) = &self.completion.menu {
            self.request_autocomplete(menu.force, false);
        }
    }

    pub fn cancel_autocomplete(&mut self) {
        self.completion.queued = None;
        self.completion.menu = None;
        if let Some(abort) = self.completion.abort.take() {
            abort.cancel();
        }
    }

    pub fn autocomplete_timer(&self) -> Option<AutocompleteTimer> {
        self.completion
            .queued?
            .timer
            .map(|revision| AutocompleteTimer {
                revision,
                delay_ms: 20,
            })
    }

    pub fn fire_autocomplete_timer(&mut self, revision: u64) {
        if let Some(request) = &mut self.completion.queued
            && request.timer == Some(revision)
        {
            request.timer = None;
            self.completion.wake();
        }
    }

    pub fn poll_autocomplete(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if !self
            .completion
            .waker
            .as_ref()
            .is_some_and(|w| w.will_wake(cx.waker()))
        {
            self.completion.waker = Some(cx.waker().clone());
        }
        // A cancelled provider may still settle later. Start the newest request only after it settles.
        loop {
            if let Some(active) = &mut self.completion.active {
                let Poll::Ready(suggestions) = active.future.as_mut().poll(cx) else {
                    return Poll::Pending;
                };
                if let Some(active) = self.completion.active.take()
                    && !active.cancel.is_cancelled()
                    && active.snapshot == self.state
                {
                    self.completion.abort = None;
                    self.finish_autocomplete(active.request, suggestions);
                }
            }
            let Some(request) = self.completion.queued.filter(|q| q.timer.is_none()) else {
                return Poll::Ready(());
            };
            self.completion.queued = None;
            let Some(provider) = &self.completion.provider else {
                return Poll::Ready(());
            };
            let cancel = CancellationToken::new();
            self.completion.abort = Some(cancel.clone());
            let future = provider.get_suggestions(
                self.state.lines.clone(),
                self.cursor(),
                request.force,
                cancel.clone(),
            );
            self.completion.active = Some(Active {
                request,
                snapshot: self.state.clone(),
                cancel,
                future,
            });
        }
    }

    fn finish_autocomplete(
        &mut self,
        request: Request,
        suggestions: Option<AutocompleteSuggestions>,
    ) {
        if let Some(AutocompleteSuggestions { prefix, items }) =
            suggestions.filter(|s| !s.items.is_empty())
        {
            if request.force && request.tab && items.len() == 1 {
                if self.apply_completion(&items[0], &prefix) {
                    self.changed();
                }
            } else {
                let best = if prefix.is_empty() {
                    None
                } else {
                    items
                        .iter()
                        .position(|item| item.value == prefix)
                        .or_else(|| {
                            items
                                .iter()
                                .position(|item| item.value.starts_with(&prefix))
                        })
                };
                let layout = if prefix.starts_with('/') {
                    SelectListLayoutOptions {
                        min_primary_column_width: Some(12),
                        max_primary_column_width: Some(32),
                        ..Default::default()
                    }
                } else {
                    SelectListLayoutOptions::default()
                };
                let mut list = SelectList::new(
                    items,
                    self.completion.max_visible,
                    self.theme.select_list.clone(),
                    layout,
                );
                if let Some(i) = best {
                    list.set_selected_index(i as isize);
                }
                let mouse_selected = Rc::new(RefCell::new(None));
                let selected = mouse_selected.clone();
                list.on_select = Some(Box::new(move |item| {
                    *selected.borrow_mut() = Some(item.clone());
                }));
                self.completion.menu = Some(Menu {
                    list,
                    prefix,
                    force: request.force,
                    mouse_selected,
                });
            }
        } else {
            self.cancel_autocomplete();
        }
        self.host.request_render();
    }

    pub(super) fn apply_selected_completion(&mut self) -> bool {
        let Some(menu) = &self.completion.menu else {
            return false;
        };
        let Some(item) = menu.list.get_selected_item().cloned() else {
            return false;
        };
        let prefix = menu.prefix.clone();
        self.apply_completion(&item, &prefix)
    }

    pub(super) fn apply_mouse_completion(&mut self, item: &AutocompleteItem) {
        let Some(menu) = &self.completion.menu else {
            return;
        };
        let prefix = menu.prefix.clone();
        if self.apply_completion(item, &prefix) {
            self.changed();
        }
    }

    fn apply_completion(&mut self, item: &AutocompleteItem, prefix: &str) -> bool {
        let Some(provider) = &self.completion.provider else {
            return false;
        };
        let reply =
            provider.apply_completion(self.state.lines.clone(), self.cursor(), item, prefix);
        self.snapshot();
        self.action = Action::None;
        self.state.lines = if reply.lines.is_empty() {
            vec![Rc::default()]
        } else {
            reply.lines
        };
        self.state.line = reply.cursor.line.min(self.state.lines.len() - 1);
        self.set_col(byte(self.current_line(), reply.cursor.col));
        self.cancel_autocomplete();
        true
    }
}
