//! Drafts view (ADR 0004): the local `drafts` table, newest first, in the
//! list pane while the view is "DRAFT". j/k move the selection; Enter or a
//! click opens the draft in compose (a reply inline under its thread).
//! Gmail's own drafts join the table in slice 4.

use std::ops::Range;

use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use tidemail_db::{
    read,
    types::{DraftRow, ThreadRow},
};

use crate::{
    features::list::row,
    format,
    state::{AppState, StateEvent},
};

/// The view key the Drafts view lists.
pub const DRAFT: &str = "DRAFT";

pub struct DraftList {
    state: Entity<AppState>,
    rows: Vec<DraftRow>,
    selected: Option<i64>,
    loading: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl DraftList {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(&state, |this, _, event, cx| match event {
            StateEvent::NavChanged => this.reload(cx),
            StateEvent::DataChanged { label_keys, .. }
                if label_keys.iter().any(|k| k == DRAFT) =>
            {
                this.reload(cx)
            }
            StateEvent::AccountsChanged | StateEvent::SettingsChanged => cx.notify(),
            _ => {}
        });
        let mut this = Self {
            state,
            rows: Vec::new(),
            selected: None,
            loading: None,
            scroll: UniformListScrollHandle::new(),
            _subscription: sub,
        };
        this.reload(cx);
        this
    }

    /// The Drafts view is the current view.
    pub fn active(state: &AppState) -> bool {
        state.nav.view.label_key == DRAFT
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        if !Self::active(s) {
            return;
        }
        let account = s.nav.view.account_id;
        let task = s.db.read(cx, move |c| read::list_drafts(c, account));
        self.loading = Some(cx.spawn(async move |this, cx| {
            let rows = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = None;
                if let Ok(rows) = rows {
                    this.rows = rows;
                    if this.selected.is_some_and(|id| !this.rows.iter().any(|r| r.id == id)) {
                        this.selected = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn index(&self) -> Option<usize> {
        let id = self.selected?;
        self.rows.iter().position(|r| r.id == id)
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.rows.get(ix) {
            self.selected = Some(r.id);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    pub fn select_next(&mut self, cx: &mut Context<Self>) {
        let ix = self
            .index()
            .map_or(0, |i| (i + 1).min(self.rows.len().saturating_sub(1)));
        self.select(ix, cx);
    }

    pub fn select_prev(&mut self, cx: &mut Context<Self>) {
        let ix = self.index().map_or(0, |i| i.saturating_sub(1));
        self.select(ix, cx);
    }

    /// Open the selected draft (or the first) in compose.
    pub fn open_current(&mut self, cx: &mut Context<Self>) {
        let ix = self.index().unwrap_or(0);
        if let Some(r) = self.rows.get(ix) {
            let id = r.id;
            self.select(ix, cx);
            self.state.update(cx, |s, cx| s.open_draft(id, cx));
        }
    }

    /// The selected draft.
    pub fn current(&self) -> Option<i64> {
        self.index().map(|i| self.rows[i].id)
    }

    fn render_row(&self, d: &DraftRow, dots: bool, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let spec = state.spec();
        let thread = ThreadRow {
            id: d.id,
            account_id: d.account_id,
            last_date: d.updated_at,
            subject: d.subject.clone(),
            snippet: d.snippet.clone(),
            participants: match d.to.as_str() {
                "" => "(no recipients)".into(),
                to => format!("To: {to}"),
            },
            message_count: 0,
            unread_count: 0,
            has_attachment: false,
            is_starred: false,
            has_draft: true,
            project: None,
        };
        let account = dots
            .then(|| state.account(d.account_id).map(|a| format::parse_color(&a.color)))
            .flatten();
        let r = row::Row {
            thread: &thread,
            selected: self.selected == Some(d.id),
            account,
            snippet: None,
            project: None,
        };
        let id = d.id;
        row::render(spec.row, spec.row_height, &r, cx)
            .id(("draft", id as u64))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(id);
                this.open_current(cx);
            }))
            .into_any_element()
    }
}

impl Render for DraftList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.read(cx).accounts.is_empty() {
            let state = self.state.clone();
            return crate::ui::no_accounts(
                move |_, _, cx| state.update(cx, |s, cx| s.add_account(cx)),
                cx,
            )
            .into_any_element();
        }
        if self.rows.is_empty() {
            let theme = cx.theme();
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(theme.muted_foreground)
                .child(div().text_lg().text_color(theme.foreground).child("No drafts"))
                .child("Messages you start and leave with Esc are kept here.")
                .into_any_element();
        }
        let dots = self.state.read(cx).nav.view.account_id.is_none();
        uniform_list(
            "drafts",
            self.rows.len(),
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                range
                    .map(|ix| this.render_row(&this.rows[ix], dots, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .into_any_element()
    }
}
