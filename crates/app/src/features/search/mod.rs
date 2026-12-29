//! Search: the input in the search slot (placed by the shell) and the results
//! list that replaces the thread list while a query is active.
//!
//! Every change of the text runs `tidemail_search::search` on the background
//! executor. Only the newest query is kept: a new query drops the task of the
//! previous one, so a stale result is never applied.

mod snippet;

use std::ops::Range;

use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{SearchHit, ThreadRow};

use crate::{
    features::list::{row, step},
    format,
    state::{AppState, StateEvent},
    theme::colors,
    ui,
};

pub use snippet::Snippet;

/// Hits per query (`tidemail_search` caps it at one page).
const LIMIT: u32 = 100;

/// Emitted when focus should return to the shell.
pub enum SearchEvent {
    Leave,
}

impl EventEmitter<SearchEvent> for Search {}

pub struct Search {
    state: Entity<AppState>,
    input: Entity<InputState>,
    pub results: Entity<Results>,
    task: Option<Task<()>>,
    /// Enter was pressed while the query ran: open its first hit.
    open_first: bool,
    /// The query is not empty: the results list is shown.
    pub active: bool,
    pub focused: bool,
    _subscriptions: Vec<Subscription>,
}

impl Search {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let results = cx.new(|cx| Results::new(state.clone(), cx));
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
                InputEvent::Change => this.run(true, cx),
                InputEvent::PressEnter { .. } if this.active => {
                    if this.task.is_some() {
                        this.open_first = true;
                    } else {
                        this.results.update(cx, |r, cx| r.open_current(cx));
                    }
                    cx.emit(SearchEvent::Leave);
                }
                InputEvent::Focus | InputEvent::Blur => {
                    this.focused = matches!(event, InputEvent::Focus);
                    cx.notify();
                }
                _ => {}
            }),
            // Archive, trash and sync change what a query finds.
            cx.subscribe(&state, |this, _, event, cx| {
                if matches!(event, StateEvent::DataChanged { .. }) && this.active {
                    this.run(false, cx);
                }
            }),
        ];
        Self {
            state,
            input,
            results,
            task: None,
            open_first: false,
            active: false,
            focused: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Empty the query and show the thread list again.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        self.run(true, cx);
    }

    fn run(&mut self, new_query: bool, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_string();
        self.active = !query.is_empty();
        if new_query {
            self.open_first = false;
        }
        let active = self.active;
        let words = tidemail_search::words(&query);
        self.state.update(cx, |s, _| {
            s.searching = active;
            s.search_words = words;
        });
        if !self.active {
            self.task = None;
            self.results.update(cx, |r, cx| r.set(Ok(Vec::new()), true, cx));
            cx.notify();
            return;
        }
        let task = self.state.read(cx).db.read(cx, move |c| {
            tidemail_search::search(c, &query, LIMIT).map_err(|e| match e {
                tidemail_search::Error::Db(e) => e,
            })
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let hits = task.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                let open = std::mem::take(&mut this.open_first);
                this.results.update(cx, |r, cx| {
                    r.set(hits, new_query, cx);
                    if open {
                        r.open_current(cx);
                    }
                });
            });
        }));
        cx.notify();
    }
}

impl Render for Search {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .w_full()
            .h(ui::rem(26.))
            .px_2()
            .flex()
            .items_center()
            .rounded(px(ui::RADIUS))
            .bg(c.raised)
            .border(px(1.5))
            .border_color(match self.focused {
                true => c.accent,
                false if c.sheet_is_window() => c.line,
                false => transparent_black(),
            })
            // The input propagates Escape (it has nothing to dismiss).
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                this.clear(window, cx);
                cx.emit(SearchEvent::Leave);
            }))
            .child(ui::icon("icons/tide-search.svg", 14., c.muted_fg))
            .child(
                Input::new(&self.input)
                    .appearance(false)
                    .cleanable(true)
                    .text_size(ui::rem(ui::TEXT_SM + 1.)),
            )
            .when(!self.active, |d| d.child(ui::key("/", c)))
    }
}

struct Hit {
    thread: ThreadRow,
    snippet: Snippet,
}

pub struct Results {
    state: Entity<AppState>,
    hits: Vec<Hit>,
    error: Option<SharedString>,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl Results {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(&state, |_, _, event, cx| {
            if matches!(
                event,
                StateEvent::SelectionChanged
                    | StateEvent::ReadingChanged
                    | StateEvent::SettingsChanged
            ) {
                cx.notify();
            }
        });
        Self {
            state,
            hits: Vec::new(),
            error: None,
            scroll: UniformListScrollHandle::new(),
            _subscription: sub,
        }
    }

    fn set(&mut self, hits: Result<Vec<SearchHit>, String>, top: bool, cx: &mut Context<Self>) {
        match hits {
            Ok(hits) => {
                self.hits = hits
                    .into_iter()
                    .map(|h| Hit {
                        snippet: snippet::parse(&h.snippet_html),
                        thread: h.thread,
                    })
                    .collect();
                self.error = None;
            }
            Err(e) => {
                self.hits.clear();
                self.error = Some(e.into());
            }
        }
        if top {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    fn selected_index(&self, cx: &App) -> Option<usize> {
        let id = self.state.read(cx).selected?;
        self.hits.iter().position(|h| h.thread.id == id)
    }

    /// Thread the actions apply to: the current thread, if it is a result.
    pub fn current(&self, cx: &App) -> Option<ThreadRow> {
        self.selected_index(cx).map(|i| self.hits[i].thread.clone())
    }

    /// Select (or open) the result at `ix`, like the thread list.
    fn move_to(&mut self, ix: usize, open: bool, cx: &mut Context<Self>) {
        let Some(thread) = self.hits.get(ix).map(|h| h.thread.clone()) else {
            return;
        };
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.state.update(cx, |s, cx| match open {
            true => {
                let after = self.hits.iter().skip(ix + 1).map(|h| h.thread.id);
                s.open_in_list(&thread, after, cx)
            }
            false => s.select(&thread, cx),
        });
        cx.notify();
    }

    fn move_by(&mut self, by: isize, cx: &mut Context<Self>) {
        let ix = step(self.selected_index(cx), by, self.hits.len());
        let open = self.state.read(cx).opens_on_move();
        self.move_to(ix, open, cx);
    }

    pub fn select_next(&mut self, cx: &mut Context<Self>) {
        self.move_by(1, cx);
    }

    pub fn select_prev(&mut self, cx: &mut Context<Self>) {
        self.move_by(-1, cx);
    }

    /// Open the current result, or the first one if none.
    pub fn open_current(&mut self, cx: &mut Context<Self>) {
        let ix = self.selected_index(cx).unwrap_or(0);
        self.move_to(ix, true, cx);
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        range
            .map(|ix| {
                let hit = &self.hits[ix];
                let account = state
                    .account(hit.thread.account_id)
                    .map(|a| format::parse_color(&a.color));
                let r = row::Row {
                    selected: state.selected == Some(hit.thread.id),
                    account,
                    snippet: &hit.snippet.text,
                    marks: &hit.snippet.marks,
                    project: hit.thread.project.as_deref(),
                    ..row::Row::of(&hit.thread)
                };
                let id = hit.thread.id;
                let open = cx.listener(move |this, _, _, cx| {
                    if let Some(ix) = this.hits.iter().position(|h| h.thread.id == id) {
                        this.move_to(ix, true, cx);
                    }
                });
                row::thread(("hit", id as u64), &r, &hit.thread, &self.state, open, cx)
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for Results {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        // In the place of the list's header.
        let (left, right) = row::inset(self.state.read(cx).spec().row);
        let header = div()
            .h(ui::rem(44.))
            .flex_none()
            .pl(px(left))
            .pr(px(right))
            .flex()
            .items_center()
            .text_size(ui::rem(ui::TEXT_SM))
            .text_color(c.muted_fg)
            .child(match self.hits.len() {
                0 => "No results".to_string(),
                1 => "1 result".to_string(),
                // The query stops there: more mail can match.
                n if n == LIMIT as usize => format!("Newest {n} results"),
                n => format!("{n} results, newest first"),
            });
        let body = if let Some(e) = &self.error {
            ui::empty(format!("Search failed: {e}"), cx).into_any_element()
        } else if self.hits.is_empty() {
            ui::empty("Try from:, to:, label:, has:attachment, before: or after:", cx)
                .into_any_element()
        } else {
            uniform_list(
                "results",
                self.hits.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| this.render_rows(range, cx)),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }
}

#[cfg(test)]
mod tests {
    // No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
    use gpui_kit::{component::input::InputEvent, TestAppContext, AppContext};

    use super::Search;
    use crate::{actions, settings::Settings, state, theme};

    #[gpui_kit::test]
    fn enter_before_the_results_opens_the_first_hit(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            actions::bind_keys(cx);
        });
        let (state, dir) = state::for_test();
        tidemail_db::open(&dir.join("mail.db"))
            .unwrap()
            .execute_batch(
                "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'a@x.io', '#1', 0);
                 INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                                      message_count, unread_count, has_attachment, is_starred)
                 VALUES (7, 1, 't7', 1, 'Zebra', '', 'Bob', 1, 0, 0, 0);
                 INSERT INTO messages (id, account_id, gmail_id, thread_id, from_name, from_email, to_text,
                                       subject, snippet, internal_date, is_unread, is_starred,
                                       has_attachment, body_state)
                 VALUES (1, 1, 'm1', 7, 'Bob', 'b@x.io', '', 'Zebra', '', 1, 0, 0, 0, 0);
                 INSERT INTO messages_fts (rowid, from_name, from_email, to_text, subject, body_text)
                 VALUES (1, 'Bob', 'b@x.io', '', 'Zebra', '');",
            )
            .unwrap();
        let state = cx.new(|_| state);
        let shared = state.clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            theme::apply(&Settings::default(), window, cx);
            Search::new(shared, window, cx)
        });
        cx.run_until_parked();
        view.update_in(cx, |s, window, cx| {
            s.input.update(cx, |i, cx| i.set_value("zebra", window, cx));
            s.run(true, cx);
            s.input.update(cx, |_, cx| {
                cx.emit(InputEvent::PressEnter { secondary: false, shift: false })
            });
        });
        cx.run_until_parked();
        assert_eq!(state.read_with(cx, |s, _| (s.selected, s.reading)), (Some(7), true));
    }
}
