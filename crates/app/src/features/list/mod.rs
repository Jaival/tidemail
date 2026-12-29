//! Virtualized thread list for the current view. Pages through the database
//! with keyset cursors; j/k move the selection (and open per the preset). In
//! Tide the rows stand under day headings.

mod items;
pub(crate) mod row;

use std::{ops::Range, time::Duration};

use chrono::{Local, NaiveDate};
use gpui_kit::{base::{v_virtual_list, VirtualListScrollHandle}, *};
use tidemail_db::{
    read,
    types::{project_key, Cursor, InboxGroup, ThreadRow, View, ARCHIVE_KEY},
};

use crate::{
    data::PAGE,
    format,
    preset::RowStyle,
    state::{AppState, StateEvent},
    theme::colors,
    ui,
};
use items::{Item, Items};

/// Load the next page when the visible range comes this close to the end.
const LOAD_AHEAD: usize = 30;
/// Height of a day heading, in px at 100 % text size.
const HEADING: f32 = 32.0;

/// What the headings and their places depend on, besides the rows.
#[derive(Clone, Copy, PartialEq)]
struct Layout {
    today: NaiveDate,
    row_height: f32,
    text_scale: f32,
    /// Command has rows only.
    headings: bool,
}

impl Layout {
    fn now(state: &AppState) -> Self {
        let (spec, text_scale) = (state.spec(), state.settings.text_scale());
        Self {
            today: Local::now().date_naive(),
            row_height: spec.row_height * text_scale,
            text_scale,
            headings: spec.row == RowStyle::TwoLine,
        }
    }
}

pub struct ThreadList {
    state: Entity<AppState>,
    view: View,
    pub rows: Vec<ThreadRow>,
    next: Option<Cursor>,
    loading: Option<Task<()>>,
    refresh: Option<Task<()>>,
    pub error: Option<SharedString>,
    /// The rows and headings on screen, and what they were made for.
    items: Items,
    layout: Layout,
    /// Of the list with headings, and of the list with rows only.
    scroll: VirtualListScrollHandle,
    rows_scroll: UniformListScrollHandle,
    _subscription: Subscription,
    _midnight: Task<()>,
}

impl ThreadList {
    pub fn new(
        state: Entity<AppState>,
        first: tidemail_db::types::ThreadPage,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = state.read(cx).nav.view.clone();
        let sub = cx.subscribe(&state, |this, _, event, cx| match event {
            StateEvent::NavChanged => this.reset(cx),
            StateEvent::DataChanged {
                thread_ids,
                label_keys,
            } => {
                let hit = label_keys.contains(&this.view.label_key)
                    || label_keys.is_empty() && thread_ids.is_empty()
                    || thread_ids
                        .iter()
                        .any(|id| this.rows.iter().any(|r| r.id == *id));
                if hit {
                    this.schedule_refresh(cx);
                }
            }
            StateEvent::SettingsChanged => {
                // Not only in `render`: Command does not draw the list while
                // a mail is open, and `reveal` needs the new layout.
                this.follow_layout(cx);
                cx.notify();
            }
            StateEvent::SelectionChanged
            | StateEvent::AccountsChanged
            | StateEvent::ReadingChanged => cx.notify(),
            _ => {}
        });
        // A new day has new headings; `render` makes them.
        let midnight = cx.spawn(async move |this, cx| loop {
            let wait = format::until_midnight(Local::now()) + Duration::from_secs(1);
            cx.background_executor().timer(wait).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        });
        let layout = Layout::now(state.read(cx));
        Self {
            items: Items::of(&first.items, layout),
            layout,
            state,
            view,
            rows: first.items,
            next: first.next,
            loading: None,
            refresh: None,
            error: None,
            scroll: VirtualListScrollHandle::new(),
            rows_scroll: UniformListScrollHandle::new(),
            _subscription: sub,
            _midnight: midnight,
        }
    }

    /// Row height of the active preset at the current text size.
    pub fn row_height(&self) -> f32 {
        self.layout.row_height
    }

    /// Height of all loaded rows and their headings.
    pub fn height(&self) -> f32 {
        self.items.height()
    }

    /// The scroll position of the list on screen.
    pub fn scroll(&self) -> ScrollHandle {
        match self.layout.headings {
            true => self.scroll.base_handle().clone(),
            false => self.rows_scroll.0.borrow().base_handle.clone(),
        }
    }

    /// Put the headings between the rows, after the rows or the layout changed.
    fn arrange(&mut self, cx: &App) {
        self.layout = Layout::now(self.state.read(cx));
        self.items = Items::of(&self.rows, self.layout);
    }

    /// `arrange`, if the day, the preset or the text size is another one now.
    fn follow_layout(&mut self, cx: &App) {
        if self.layout != Layout::now(self.state.read(cx)) {
            self.arrange(cx);
        }
    }

    /// Scroll just enough to show the row at `ix`, with the heading above it.
    fn reveal(&self, ix: usize) {
        if !self.layout.headings {
            return self.rows_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        let handle = self.scroll.base_handle();
        let (row, room) = (self.items.span(ix), f32::from(handle.bounds().size.height));
        // Before the first draw there is no room: the list starts at its top.
        if room > 0. {
            let top = -f32::from(handle.offset().y);
            let top = top.max(row.end - room).min(row.start);
            handle.set_offset(point(px(0.), px(-top)));
        }
    }

    /// Another page exists beyond the loaded rows.
    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }

    fn selected_index(&self, cx: &App) -> Option<usize> {
        let id = self.state.read(cx).selected?;
        self.rows.iter().position(|r| r.id == id)
    }

    /// Open the row at `ix`, scroll to it and prefetch the next N threads.
    pub fn open_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.move_to(ix, true, cx);
    }

    /// Select (or open) the row at `ix` and scroll to it. Opening also
    /// prefetches the next N threads.
    fn move_to(&mut self, ix: usize, open: bool, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else {
            return;
        };
        self.reveal(ix);
        self.state.update(cx, |s, cx| match open {
            true => s.open_in_list(&row, self.rows.iter().skip(ix + 1).map(|r| r.id), cx),
            false => s.select(&row, cx),
        });
        if ix + LOAD_AHEAD >= self.rows.len() {
            self.load_more(cx);
        }
        cx.notify();
    }

    fn move_by(&mut self, by: isize, cx: &mut Context<Self>) {
        let ix = step(self.selected_index(cx), by, self.rows.len());
        let open = self.state.read(cx).opens_on_move();
        self.move_to(ix, open, cx);
    }

    pub fn select_next(&mut self, cx: &mut Context<Self>) {
        self.move_by(1, cx);
    }

    pub fn select_prev(&mut self, cx: &mut Context<Self>) {
        self.move_by(-1, cx);
    }

    /// Open the current thread, or the first row if none.
    pub fn open_current(&mut self, cx: &mut Context<Self>) {
        let ix = self.selected_index(cx).unwrap_or(0);
        self.open_index(ix, cx);
    }

    /// Thread ids the list actions apply to: the current thread.
    pub fn current(&self, cx: &App) -> Option<ThreadRow> {
        self.selected_index(cx).map(|i| self.rows[i].clone())
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.view = self.state.read(cx).nav.view.clone();
        self.rows.clear();
        self.next = None;
        self.error = None;
        self.refresh = None;
        self.arrange(cx);
        self.scroll.base_handle().set_offset(Point::default());
        self.rows_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.loading = None;
        self.load_more(cx);
        cx.notify();
    }

    /// The view has no mail.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.loading.is_none()
    }

    /// The inbox group of the view, if it has no mail and its first sync is done.
    pub fn clear_group(&self, cx: &App) -> Option<InboxGroup> {
        let s = self.state.read(cx);
        // The engine reports at the start how far each account is.
        let synced = !s.status.accounts.is_empty() && s.first_sync_done(self.view.account_id);
        InboxGroup::from_key(&self.view.label_key)
            .filter(|_| self.is_empty() && self.error.is_none() && !s.accounts.is_empty() && synced)
    }

    /// The rows before `end` are on screen or were passed.
    fn painted_to(&mut self, end: usize, cx: &mut Context<Self>) {
        if end + LOAD_AHEAD >= self.rows.len() {
            self.load_more(cx);
        }
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() || (!self.rows.is_empty() && self.next.is_none()) {
            return;
        }
        let (view, cursor) = (self.view.clone(), self.next);
        let task = self
            .state
            .read(cx)
            .db
            .read(cx, move |c| read::list_threads(c, &view, cursor, PAGE));
        self.loading = Some(cx.spawn(async move |this, cx| {
            let page = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = None;
                match page {
                    Ok(page) => {
                        this.rows.extend(page.items);
                        this.next = page.next;
                        this.arrange(cx);
                    }
                    Err(e) => this.error = Some(e.into()),
                }
                cx.notify();
            });
        }));
    }

    /// Re-read the loaded range once per burst of changes. If the opened
    /// thread left the view (archive, trash), open the row that took its place.
    fn schedule_refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            return;
        }
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let Ok((task, old_ix, old_id)) = this.update(cx, |this, cx| {
                let (view, want) = (this.view.clone(), this.rows.len().max(PAGE as usize));
                let task = this.state.read(cx).db.read(cx, move |c| {
                    let mut rows = Vec::with_capacity(want);
                    let mut cursor = None;
                    loop {
                        let page = read::list_threads(c, &view, cursor, PAGE)?;
                        rows.extend(page.items);
                        cursor = page.next;
                        if cursor.is_none() || rows.len() >= want {
                            return Ok((rows, cursor));
                        }
                    }
                });
                (task, this.selected_index(cx), this.state.read(cx).selected)
            }) else {
                return;
            };
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh = None;
                let Ok((rows, next)) = result else { return };
                this.rows = rows;
                this.next = next;
                this.arrange(cx);
                // While a search is shown the selection belongs to its results:
                // a thread that leaves the hidden list must not move it.
                let gone = !this.state.read(cx).searching
                    && old_id.is_some_and(|id| !this.rows.iter().any(|r| r.id == id));
                if let (true, Some(ix)) = (gone, old_ix) {
                    if this.rows.is_empty() {
                        this.state.update(cx, |s, cx| s.clear_selection(cx));
                    } else {
                        this.open_index(ix.min(this.rows.len() - 1), cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn render_row(&self, row: &ThreadRow, dots: bool, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let account = dots
            .then(|| {
                state
                    .account(row.account_id)
                    .map(|a| format::parse_color(&a.color))
            })
            .flatten();
        let project = row
            .project
            .as_deref()
            .filter(|p| project_key(p) != self.view.label_key);
        let r = row::Row {
            selected: state.selected == Some(row.id),
            account,
            project,
            new_star: state.is_new_star(row.id),
            ..row::Row::of(row)
        };
        let id = row.id;
        let open = cx.listener(move |this, _, _, cx| {
            if let Some(ix) = this.rows.iter().position(|r| r.id == id) {
                this.open_index(ix, cx)
            }
        });
        row::thread(("row", id as u64), &r, row, &self.state, open, cx).into_any_element()
    }
}

/// Names the days of the rows under it.
fn heading(text: SharedString, cx: &App) -> impl IntoElement {
    div()
        .debug_selector(|| format!("heading-{text}"))
        .size_full()
        .flex()
        .items_end()
        .pl(px(row::inset(RowStyle::TwoLine).0))
        .pb(px(5.))
        .text_size(ui::rem(ui::TEXT_XS))
        .text_color(colors(cx).muted_fg)
        .child(text.clone())
}

/// The row `by` rows from the current one, kept inside a list of `len`; the
/// first row if none is current.
pub fn step(current: Option<usize>, by: isize, len: usize) -> usize {
    current.map_or(0, |ix| ix.saturating_add_signed(by).min(len.saturating_sub(1)))
}

impl Render for ThreadList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(error) = &self.error {
            return ui::empty("Could not open the mailbox.", cx)
                .child(error.clone())
                .into_any_element();
        }
        if self.state.read(cx).accounts.is_empty() {
            let state = self.state.clone();
            return ui::no_accounts(
                move |_, _, cx| state.update(cx, |s, cx| s.add_account(cx)),
                cx,
            )
            .into_any_element();
        }
        if self.is_empty() {
            let s = self.state.read(cx);
            let text = if s.first_sync_done(self.view.account_id) {
                match InboxGroup::from_key(&self.view.label_key) {
                    Some(group) => format!("No mail in {}.", group.name()),
                    None if self.view.label_key == ARCHIVE_KEY => "No archived mail.".into(),
                    None => format!("No mail in {}.", s.nav.title),
                }
            } else {
                "Messages will appear here after sync starts.".into()
            };
            return ui::empty(text, cx).into_any_element();
        }
        self.follow_layout(cx);
        let dots = self.view.account_id.is_none();
        if self.layout.headings {
            return v_virtual_list(
                cx.entity(),
                "threads",
                self.items.sizes(),
                move |this, range, _window, cx| {
                    this.painted_to(this.items.rows_before(range.end), cx);
                    range
                        .map(|ix| match this.items.get(ix) {
                            Item::Heading(text) => heading(text.clone(), cx).into_any_element(),
                            Item::Row(ix) => this.render_row(&this.rows[*ix], dots, cx),
                        })
                        .collect()
                },
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element();
        }
        uniform_list(
            "threads",
            self.rows.len(),
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                this.painted_to(range.end, cx);
                range
                    .map(|ix| this.render_row(&this.rows[ix], dots, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.rows_scroll)
        .size_full()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn step_stays_inside_the_list() {
        assert_eq!(step(Some(1), 1, 3), 2);
        assert_eq!(step(Some(1), -1, 3), 0);
        // Both ends.
        assert_eq!(step(Some(2), 1, 3), 2);
        assert_eq!(step(Some(0), -1, 3), 0);
        // Nothing selected, and an empty list.
        assert_eq!(step(None, 1, 3), 0);
        assert_eq!(step(None, -1, 3), 0);
        assert_eq!(step(None, 1, 0), 0);
    }
}
