//! Window content: title bar with the search slot, sidebar, thread list, reader.
//! Owns keyboard focus and routes actions.

mod calm;
mod groups;
pub mod nav;
mod sidebar;
mod tabs;
#[cfg(test)]
mod tests;

use std::time::Duration;

use gpui_kit::component::{input::Escape, ActiveTheme, TitleBar};
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{
    ActionKind, InboxGroup, OutgoingMail, ReplyKind, ThreadPage, ARCHIVE_KEY,
};

use crate::{
    actions::*,
    features::{
        accounts::AccountsPanel,
        appearance::Appearance,
        compose::{Compose, ComposeEvent},
        drafts::DraftList,
        list::{row, ThreadList},
        palette::{
            self,
            toast::{Offer, Toast, Tone, Undo, GUIDE_URL},
            Picker,
        },
        reader::Reader,
        search::{Results, Search, SearchEvent},
        status::{self, ActivityPanel, Fix},
    },
    format, motion,
    preset::{NavStyle, ReaderPlacement},
    state::{AppState, Nav, Overlay, StateEvent},
    theme::colors,
    ui,
};
use sidebar::Sections;

/// List width from which "Mark all read" and "Archive all" fit beside the
/// inbox tabs.
const MARK_ALL_MIN: f32 = 380.0;
/// From the sheet to the window's edges, in px.
const SHEET_GAP: f32 = 8.0;
/// Widest sheet in Command, where it has the whole window; in px at 100 %.
const SHEET_MAX: f32 = 780.0;

/// The motions of this frame.
struct Moving {
    sections: Sections,
    calm: motion::Calm,
    /// Opacity of the mail behind a message that was sent.
    mail: f32,
}

/// The view of the top overlay.
enum Open {
    Picker(Overlay, Entity<Picker>),
    Appearance(Entity<Appearance>),
    Accounts(Entity<AccountsPanel>),
}

impl Open {
    fn overlay(&self, cx: &App) -> Overlay {
        match self {
            Open::Picker(overlay, _) => overlay.clone(),
            Open::Appearance(a) => a.read(cx).overlay(),
            Open::Accounts(_) => Overlay::Accounts,
        }
    }

    fn view(&self) -> AnyView {
        match self {
            Open::Picker(_, view) => view.clone().into(),
            Open::Appearance(view) => view.clone().into(),
            Open::Accounts(view) => view.clone().into(),
        }
    }
}

pub struct Shell {
    pub state: Entity<AppState>,
    pub list: Entity<ThreadList>,
    /// The Drafts view's list (replaces `list` while the view is Drafts).
    pub drafts: Entity<DraftList>,
    pub reader: Entity<Reader>,
    pub search: Entity<Search>,
    focus: FocusHandle,
    /// The top overlay. While it is open it has the focus: the single-key
    /// shortcuts are off.
    open: Option<Open>,
    /// While it is open (`AppState::activity_open`). Overlays draw over it.
    activity: Option<Entity<ActivityPanel>>,
    toast: Option<Toast>,
    /// Its number: each toast comes with its own motion.
    toast_number: usize,
    toast_timer: Option<Task<()>>,
    /// The last toast while it fades; the task takes it away.
    leaving: Option<(Toast, Task<()>)>,
    /// Compose form: a new message in the reader's place, a reply / forward
    /// inline at the bottom of the reader.
    compose: Option<(Entity<Compose>, Subscription)>,
    /// The form of a sent message while it leaves; the task takes it away.
    sent: Option<(Entity<Compose>, Task<()>)>,
    /// How many messages were sent: the mail behind each one comes back.
    sent_number: usize,
    /// The compose field that had focus when an overlay opened over it;
    /// focus goes back there when the last overlay closes.
    compose_focus: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        state: Entity<AppState>,
        first: ThreadPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let list = cx.new(|cx| ThreadList::new(state.clone(), first, cx));
        let drafts = cx.new(|cx| DraftList::new(state.clone(), cx));
        let reader = cx.new(|cx| Reader::new(state.clone(), window, cx));
        let search = cx.new(|cx| Search::new(state.clone(), window, cx));
        let sub = cx.subscribe_in(&state, window, |this, state, event, window, cx| match event {
            StateEvent::NavChanged
            | StateEvent::AccountsChanged
            | StateEvent::SidebarChanged
            | StateEvent::StatusChanged
            | StateEvent::ActivityChanged
            | StateEvent::ComposeChanged
            | StateEvent::SettingsChanged => cx.notify(),
            StateEvent::SelectionChanged => this.end_sent(cx),
            StateEvent::ReadingChanged => {
                this.end_sent(cx);
                cx.notify();
            }
            StateEvent::OverlaysChanged => {
                let open = state.read(cx).activity_open;
                let panel = this.activity.take().filter(|_| open);
                this.activity = panel.or_else(|| {
                    open.then(|| cx.new(|cx| ActivityPanel::new(state.clone(), cx)))
                });
                this.sync_open(window, cx);
                cx.notify();
            }
            StateEvent::ActionDone { text, action_ids, offer } => this.show_toast(
                Toast::new(Tone::Info, text.clone())
                    .undo(Undo::Actions(action_ids.clone()))
                    .offer(offer.clone().map(Offer::Rule)),
                window, cx,
            ),
            StateEvent::GroupSet {
                text,
                pattern,
                before,
            } => this.show_toast(
                Toast::new(Tone::Info, text.clone()).undo(Undo::Group {
                    pattern: pattern.clone(),
                    before: *before,
                }),
                window, cx,
            ),
            StateEvent::FixRun(fix) => {
                // Its "Undo" was used.
                if this.toast.as_ref().is_some_and(|t| same_undo(fix, t)) {
                    this.close_toast(cx);
                }
            }
            StateEvent::SendQueued { outbox_id } => this.show_toast(
                Toast::new(Tone::Info, "Sending…").undo(Undo::Send(*outbox_id)),
                window, cx,
            ),
            StateEvent::ReopenCompose(mail) => this.open_compose((**mail).clone(), window, cx),
            StateEvent::DraftDiscarded { key, reopen } => this.show_toast(
                Toast::new(Tone::Info, "Draft discarded").undo(Undo::Draft {
                    key: key.clone(),
                    reopen: *reopen,
                }),
                window, cx,
            ),
            StateEvent::ActionFailed { text } => {
                this.show_toast(Toast::new(Tone::Error, text.clone()), window, cx)
            }
            StateEvent::SetupNeeded { text } => this.show_toast(
                Toast::new(Tone::Error, text.clone()).offer(Some(Offer::SignInGuide)),
                window, cx,
            ),
            StateEvent::SendFinished { sent } => this.show_toast(
                match sent {
                    true => Toast::new(Tone::Success, "Message sent"),
                    false => Toast::new(
                        Tone::Error,
                        "Message not sent. It is in Drafts: open it to try again.",
                    ),
                },
                window, cx,
            ),
            StateEvent::Notice { text } => {
                this.show_toast(Toast::new(Tone::Info, text.clone()), window, cx)
            }
            _ => {}
        });
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let tick = this.update(cx, |this, cx| {
                this.state.update(cx, |s, cx| s.refresh_activity(cx))
            });
            if tick.is_err() {
                break;
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // The input hands focus back (Escape, Enter) so j/k work again.
        let leave = cx.subscribe_in(&search, window, |this, _, _: &SearchEvent, window, cx| {
            this.focus.focus(window, cx)
        });
        // The focused element went away (a plain-text body replaced by an
        // HTML one): without focus no shortcut would work.
        let lost = cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx));
        // Show or hide the results list when the query changes.
        let observe = cx.observe(&search, |_, _, cx| cx.notify());
        Self {
            state,
            list,
            drafts,
            reader,
            search,
            focus,
            open: None,
            activity: None,
            toast: None,
            toast_number: 0,
            toast_timer: None,
            leaving: None,
            compose: None,
            sent: None,
            sent_number: 0,
            compose_focus: None,
            _subscriptions: vec![sub, leave, lost, observe],
        }
    }

    /// Open or close the overlay's view to match the top overlay; focus goes
    /// back to the shell when no overlay is left.
    fn sync_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.state.read(cx).top_overlay().cloned();
        if self.open.as_ref().map(|o| o.overlay(cx)) == top {
            return;
        }
        if self.open.is_none() {
            let focused = self.compose().is_some_and(|c| c.read(cx).focused(window, cx));
            self.compose_focus = window.focused(cx).filter(|_| focused);
        }
        let before = self.open.take();
        if let Some(Open::Accounts(panel)) = &before {
            panel.update(cx, |p, cx| p.flush(cx));
        }
        let state = self.state.clone();
        self.open = match (top, before) {
            // It holds the settings to put back on Cancel.
            (Some(Overlay::Appearance { .. }), Some(open @ Open::Appearance(_))) => Some(open),
            (Some(Overlay::Appearance { fonts }), _) => {
                Some(Open::Appearance(cx.new(|cx| Appearance::new(state, fonts, window, cx))))
            }
            (Some(Overlay::Accounts), _) => {
                Some(Open::Accounts(cx.new(|cx| AccountsPanel::new(state, window, cx))))
            }
            (Some(overlay), _) => palette::open(&overlay, &state, window, cx)
                .map(|picker| Open::Picker(overlay, picker)),
            (None, _) => None,
        };
        if self.open.is_none() {
            match self.compose_focus.take().filter(|_| self.compose.is_some()) {
                Some(field) => field.focus(window, cx),
                None => self.focus.focus(window, cx),
            }
        }
        cx.notify();
    }

    /// Show a toast for its lifetime (replaces the current one).
    fn show_toast(&mut self, toast: Toast, window: &mut Window, cx: &mut Context<Self>) {
        let (lifetime, has_undo) = (toast.lifetime(), toast.undo.is_some());
        self.toast = Some(toast);
        self.toast_number += 1;
        self.leaving = None;
        self.toast_timer = Some(cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let active = || {
                this.update_in(cx, |_, window, _| window.is_window_active())
                    .unwrap_or(true)
            };
            palette::toast::expire(lifetime, has_undo, executor, active).await;
            let _ = this.update(cx, |this, cx| {
                this.close_toast(cx);
            });
        }));
        cx.notify();
    }

    /// Take the toast away. One that was on screen fades out.
    fn close_toast(&mut self, cx: &mut Context<Self>) -> Option<Toast> {
        let toast = self.toast.take()?;
        self.toast_timer = None;
        if !cx.reduce_motion() && !self.in_activity(&toast, cx) {
            let gone = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::TOAST_OUT).await;
                let _ = this.update(cx, |this, cx| {
                    this.leaving = None;
                    cx.notify();
                });
            });
            self.leaving = Some((toast.clone(), gone));
        }
        cx.notify();
        Some(toast)
    }

    /// The second button of the current toast.
    fn accept_offer(&mut self, cx: &mut Context<Self>) {
        if let Some(offer) = self.close_toast(cx).and_then(|t| t.offer) {
            match offer {
                Offer::Rule(rule) => self
                    .state
                    .update(cx, |s, cx| s.offer_rule(rule.pattern, rule.project, cx)),
                Offer::SignInGuide => {
                    let _ = tidemail_gmail::open_in_browser(GUIDE_URL);
                }
            }
        }
    }

    /// Undo the action of the current toast (Ctrl+Z or the button).
    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(Toast {
            undo: Some(undo), ..
        }) = self.close_toast(cx)
        {
            self.state.update(cx, |s, cx| match undo {
                Undo::Actions(ids) => s.undo(ids, cx),
                Undo::Send(id) => s.take_back_send(id, cx),
                Undo::Draft { key, reopen } => s.restore_draft(key, reopen, cx),
                Undo::Group { pattern, before } => s.set_group(pattern, before, false, cx),
            });
        }
    }

    /// The open compose form.
    pub fn compose(&self) -> Option<&Entity<Compose>> {
        self.compose.as_ref().map(|(c, _)| c)
    }

    /// Open compose with `mail` (empty for `c`; filled for reply / forward,
    /// undo and drafts). An open form is saved as a draft and replaced; the
    /// same draft again just gets focus.
    pub fn open_compose(&mut self, mail: OutgoingMail, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(compose) = self.compose.as_ref().map(|(c, _)| c.clone()) {
            if !mail.draft_key.is_empty() && compose.read(cx).draft_key() == mail.draft_key {
                if let Some(t) = compose.read(cx).thread() {
                    self.state.update(cx, |s, cx| s.show_thread(t, cx));
                }
                compose.update(cx, |c, cx| c.focus(window, cx));
                return;
            }
            self.save_and_close_compose(window, cx);
        }
        let account = match mail.account_id {
            0 => self.state.read(cx).compose_account(),
            id => Some(id),
        };
        let Some(account_id) = account else {
            let text = if self.state.read(cx).accounts.is_empty() {
                "Add a Gmail account first (Ctrl+K, Add account…)"
            } else {
                "Sign in to an account first (Ctrl+K, Sign in)"
            };
            self.show_toast(Toast::new(Tone::Info, text), window, cx);
            return;
        };
        self.end_sent(cx);
        let mail = OutgoingMail { account_id, ..mail };
        let inline = mail.reply.as_ref().map(|r| r.thread_id);
        let state = self.state.clone();
        let compose = cx.new(|cx| Compose::new(state, mail, window, cx));
        let sub = cx.subscribe_in(&compose, window, |this, _, event, window, cx| match event {
            ComposeEvent::Send(mail) => {
                let mail = (**mail).clone();
                this.state.update(cx, |s, cx| s.send(mail, cx));
                this.close_sent(window, cx);
            }
            ComposeEvent::Close => this.save_and_close_compose(window, cx),
        });
        self.reader
            .update(cx, |r, cx| r.set_compose(inline.map(|t| (compose.clone(), t)), cx));
        self.compose = Some((compose, sub));
        self.state.update(cx, |s, cx| {
            if let Some(t) = inline {
                s.show_thread(t, cx);
            }
            s.set_composing(Some(inline), cx)
        });
    }

    /// Esc, or another message opens: keep the form as a draft and close it.
    fn save_and_close_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(compose) = self.compose().cloned() else {
            return;
        };
        let kept = compose.update(cx, |c, cx| c.save(cx));
        self.close_compose(window, cx);
        if kept {
            self.show_toast(Toast::new(Tone::Info, "Draft saved"), window, cx);
        }
    }

    /// Ctrl+Shift+D: discard the open form, else the selected draft of the
    /// Drafts view; both with undo.
    fn discard_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(compose) = self.compose().cloned() {
            let mail = compose.update(cx, |c, cx| c.for_discard(cx));
            self.close_compose(window, cx);
            if let Some(mail) = mail {
                self.state.update(cx, |s, cx| s.discard_draft(mail, true, cx));
            }
            return;
        }
        if !self.in_drafts(cx) {
            return;
        }
        let Some(id) = self.drafts.read(cx).current() else {
            return;
        };
        // Read the row, then discard it with a newer revision.
        let engine = self.state.read(cx).engine.clone();
        let state = self.state.clone();
        let task = cx.background_spawn(async move { engine.open_draft(id) });
        cx.spawn(async move |_, cx| {
            match task.await {
                Ok(Some(mail)) => {
                    let mail = OutgoingMail {
                        draft_rev: mail.draft_rev + 1,
                        ..mail
                    };
                    state.update(cx, |s, cx| s.discard_draft(mail, false, cx));
                }
                Ok(None) => {}
                Err(e) => state.update(cx, |_, cx| {
                    cx.emit(StateEvent::ActionFailed {
                        text: format!("Discard failed. {}", format::user_error(&e)).into(),
                    })
                }),
            }
        })
        .detach();
    }

    pub fn close_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compose.take().is_some() {
            self.reader.update(cx, |r, cx| r.set_compose(None, cx));
            self.state.update(cx, |s, cx| s.set_composing(None, cx));
            self.focus.focus(window, cx);
        }
    }

    /// Close the form of a message that was sent. It leaves over the mail, which
    /// has the keys at once.
    fn close_sent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.compose().cloned();
        self.close_compose(window, cx);
        let Some(form) = form.filter(|_| !cx.reduce_motion()) else {
            return;
        };
        let time = match form.read(cx).thread() {
            Some(thread) => {
                self.reader.update(cx, |r, cx| r.show_sent(form.clone(), thread, cx));
                motion::SENT_FORM
            }
            None => {
                self.reader.update(cx, |r, cx| r.set_covered(true, cx));
                self.sent_number += 1;
                motion::SENT
            }
        };
        let gone = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| this.end_sent(cx));
        });
        self.sent = Some((form, gone));
    }

    /// The form of a sent message is gone, or something else is opened.
    fn end_sent(&mut self, cx: &mut Context<Self>) {
        if self.sent.take().is_some() {
            self.reader.update(cx, |r, cx| {
                r.set_compose(None, cx);
                r.set_covered(false, cx);
            });
            cx.notify();
        }
    }

    /// `r` / `a` / `f` on the current thread.
    fn reply(&mut self, kind: ReplyKind, cx: &mut Context<Self>) {
        if let Some(row) = self.current_row(cx) {
            self.state.update(cx, |s, cx| s.reply(row.id, kind, cx));
        }
    }

    /// A new message (not a reply) is open in the reader's place.
    fn compose_in_pane(&self, cx: &App) -> Option<Entity<Compose>> {
        let (compose, _) = self.compose.as_ref()?;
        compose.read(cx).thread().is_none().then(|| compose.clone())
    }

    /// Esc: close the top overlay (Appearance puts back its settings), else
    /// Activity. False if none is open.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(top) = self.state.read(cx).top_overlay().cloned() else {
            return self.state.update(cx, |s, cx| s.close_activity(cx));
        };
        match (&top, &self.open) {
            (Overlay::Appearance { .. }, Some(Open::Appearance(a))) => {
                a.update(cx, |a, cx| a.cancel(window, cx))
            }
            _ => self.state.update(cx, |s, cx| s.close_overlay(&top, cx)),
        }
        true
    }

    fn push_overlay(&mut self, overlay: Overlay, cx: &mut Context<Self>) {
        if self.state.read(cx).top_overlay() != Some(&overlay) {
            self.state.update(cx, |s, cx| s.push_overlay(overlay, cx));
        }
    }

    /// Open a thread picker (label, move) for the current thread.
    fn pick_for_thread(
        &mut self,
        overlay: impl FnOnce(i64, i64) -> Overlay,
        cx: &mut Context<Self>,
    ) {
        if let Some(row) = self.current_row(cx) {
            self.push_overlay(overlay(row.id, row.account_id), cx);
        }
    }

    /// The Drafts view is the current view.
    fn in_drafts(&self, cx: &App) -> bool {
        DraftList::active(self.state.read(cx))
    }

    /// The thread list, or the Drafts list in the Drafts view.
    fn list_view(&self, cx: &App) -> AnyView {
        match self.in_drafts(cx) {
            true => self.drafts.clone().into(),
            false => self.list.clone().into(),
        }
    }

    /// The inbox group that is empty, while nothing else is open: the shell says
    /// "All clear".
    fn clear_group(&self, cx: &App) -> Option<InboxGroup> {
        let busy = self.search.read(cx).active || self.state.read(cx).selected.is_some();
        self.list.read(cx).clear_group(cx).filter(|_| !busy)
    }

    /// What the sheet says while no mail is open.
    fn sheet_text(&self, cx: &App) -> &'static str {
        let empty = match self.in_drafts(cx) {
            true => self.drafts.read(cx).is_empty(),
            false => self.list.read(cx).is_empty(),
        };
        match self.results(cx) {
            Some(r) if r.read(cx).is_empty() => "No mail matches",
            Some(_) => "Pick a result",
            None if empty => "Nothing here",
            None => "Select a thread",
        }
    }

    /// The results list, while a query is active.
    fn results(&self, cx: &App) -> Option<Entity<Results>> {
        let s = self.search.read(cx);
        s.active.then(|| s.results.clone())
    }

    /// Run the method of the list on screen: the results, Drafts or the threads.
    fn on_list(
        &self,
        results: fn(&mut Results, &mut Context<Results>),
        drafts: fn(&mut DraftList, &mut Context<DraftList>),
        list: fn(&mut ThreadList, &mut Context<ThreadList>),
        cx: &mut Context<Self>,
    ) {
        match (self.results(cx), self.in_drafts(cx)) {
            (Some(r), _) => r.update(cx, results),
            (None, true) => self.drafts.update(cx, drafts),
            (None, false) => self.list.update(cx, list),
        }
    }

    /// Current row of the search results while a query is active, else of the list.
    fn current_row(&self, cx: &App) -> Option<tidemail_db::types::ThreadRow> {
        match self.results(cx) {
            Some(r) => r.read(cx).current(cx),
            None => self.list.read(cx).current(cx),
        }
    }

    /// Apply `kind` to the opened thread, with an undo toast.
    fn act(
        &mut self,
        kind: impl FnOnce(&tidemail_db::types::ThreadRow) -> (ActionKind, &'static str),
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.current_row(cx) else {
            return;
        };
        let (kind, text) = kind(&row);
        self.state.update(cx, |s, cx| {
            s.apply(kind, vec![row.id], Some(text.into()), cx)
        });
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composing = self
            .compose
            .as_ref()
            .is_some_and(|(c, _)| c.read(cx).focused(window, cx));
        let empty = self.clear_group(cx);
        let moving = Moving {
            sections: Sections::sample(&self.state, window, cx),
            calm: motion::calm(empty, window, cx),
            mail: motion::sent_mail(self.sent_number, window, cx),
        };
        let c = colors(cx);
        let theme = cx.theme();
        let spec = self.state.read(cx).spec();
        let mut context = KeyContext::default();
        // While a picker or the search input has focus the single-key
        // bindings must not match: the shell context is replaced.
        context.add(if self.open.is_some() {
            PICKER_CONTEXT
        } else if self.search.read(cx).focused || composing {
            SEARCH_CONTEXT
        } else {
            CONTEXT
        });
        if self.state.read(cx).reading {
            context.add(READING);
        }
        div()
            .id("shell")
            .key_context(context)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(c.window)
            .text_color(c.fg)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                this.on_list(Results::select_next, DraftList::select_next, ThreadList::select_next, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| {
                this.on_list(Results::select_prev, DraftList::select_prev, ThreadList::select_prev, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenThread, _, cx| {
                this.on_list(Results::open_current, DraftList::open_current, ThreadList::open_current, cx)
            }))
            .on_action(cx.listener(|this, _: &DiscardDraft, window, cx| {
                this.discard_draft(window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                // Command: results take the reader's place, so leave the reader.
                let s = this.state.read(cx);
                if s.spec().reader == ReaderPlacement::Replace && s.reading {
                    this.state.update(cx, |s, cx| s.close_reader(cx));
                }
                this.search.update(cx, |s, cx| s.focus(window, cx))
            }))
            .on_action(cx.listener(|this, _: &CloseReader, window, cx| {
                // Esc peels one layer: overlay, then search query, then reader.
                if this.dismiss(window, cx) {
                } else if this.results(cx).is_some() {
                    this.search.update(cx, |s, cx| s.clear(window, cx))
                } else {
                    this.state.update(cx, |s, cx| s.close_reader(cx))
                }
            }))
            // Esc: close the top overlay, else clear an active search query.
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if !this.dismiss(window, cx) && this.results(cx).is_some() {
                    this.search.update(cx, |s, cx| s.clear(window, cx))
                }
            }))
            // Activity lies over the search and compose fields: their Esc is
            // for it first.
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                let overlay = this.state.read(cx).overlay_open();
                if !overlay && this.state.update(cx, |s, cx| s.close_activity(cx)) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleActivity, _, cx| {
                this.state.update(cx, |s, cx| s.toggle_activity(cx))
            }))
            .on_action(cx.listener(|this, _: &CommandPalette, window, cx| {
                match this.state.read(cx).top_overlay() {
                    // Done or Cancel first: the palette would stack over it.
                    Some(Overlay::Appearance { .. }) => true,
                    Some(Overlay::Palette) => this.dismiss(window, cx),
                    _ => {
                        this.push_overlay(Overlay::Palette, cx);
                        true
                    }
                };
            }))
            .on_action(cx.listener(|this, _: &PickLabel, _, cx| {
                this.pick_for_thread(
                    |thread_id, account_id| Overlay::LabelPicker {
                        thread_id,
                        account_id,
                    },
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &PickGroup, _, cx| {
                if let Some(row) = this.current_row(cx) {
                    this.state.update(cx, |s, cx| s.pick_group(row.id, cx))
                }
            }))
            .on_action(cx.listener(|this, _: &PickMove, _, cx| {
                this.pick_for_thread(
                    |thread_id, account_id| Overlay::MovePicker {
                        thread_id,
                        account_id,
                    },
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &PickProject, _, cx| {
                this.pick_for_thread(
                    |thread_id, account_id| Overlay::ProjectPicker {
                        thread_id,
                        account_id,
                    },
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &GoProject, _, cx| {
                this.push_overlay(Overlay::GoProjectPicker, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GoLabel, _, cx| this.push_overlay(Overlay::GoPicker, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::actions::Undo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &crate::actions::ReaderCopy, _, cx| {
                if !this.reader.update(cx, |r, cx| r.copy_selection(cx)) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::actions::ReaderSelectAll, _, cx| {
                if !this.reader.update(cx, |r, cx| r.select_all(cx)) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &TextLarger, window, cx| {
                let size = this.state.read(cx).settings.next_text_size(true);
                this.state.update(cx, |s, cx| s.set_text_size(size, window, cx))
            }))
            .on_action(cx.listener(|this, _: &TextSmaller, window, cx| {
                let size = this.state.read(cx).settings.next_text_size(false);
                this.state.update(cx, |s, cx| s.set_text_size(size, window, cx))
            }))
            .on_action(cx.listener(|this, _: &TextReset, window, cx| {
                this.state.update(cx, |s, cx| s.set_text_size(100, window, cx))
            }))
            .on_action(cx.listener(|this, _: &crate::actions::SyncNow, _, cx| {
                this.state.update(cx, |s, cx| s.sync_now(None, cx))
            }))
            .on_action(cx.listener(|this, _: &ComposeNew, window, cx| {
                this.open_compose(OutgoingMail::default(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &Reply, _, cx| this.reply(ReplyKind::Reply, cx)))
            .on_action(
                cx.listener(|this, _: &ReplyAll, _, cx| this.reply(ReplyKind::ReplyAll, cx)),
            )
            .on_action(cx.listener(|this, _: &Forward, _, cx| this.reply(ReplyKind::Forward, cx)))
            .on_action(cx.listener(|this, _: &GoInbox, _, cx| {
                this.state.update(cx, |s, cx| s.navigate(Nav::inbox(), cx))
            }))
            .on_action(cx.listener(|this, _: &GoArchive, _, cx| {
                let nav = nav::nav(ARCHIVE_KEY, None, "Archive");
                this.state.update(cx, |s, cx| s.navigate(nav, cx))
            }))
            .on_action(cx.listener(|this, _: &GoMain, _, cx| {
                this.state.update(cx, |s, cx| s.go_group(InboxGroup::Main, cx))
            }))
            .on_action(cx.listener(|this, _: &GoUpdates, _, cx| {
                this.state.update(cx, |s, cx| s.go_group(InboxGroup::Updates, cx))
            }))
            .on_action(cx.listener(|this, _: &GoBulk, _, cx| {
                this.state.update(cx, |s, cx| s.go_group(InboxGroup::Bulk, cx))
            }))
            .on_action(cx.listener(|this, _: &Archive, _, cx| {
                let in_archive = this.state.read(cx).in_archive();
                this.act(
                    |_| match in_archive {
                        true => (ActionKind::Unarchive, "Moved to Inbox"),
                        false => (ActionKind::Archive, "Archived"),
                    },
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Trash, _, cx| {
                this.act(|_| (ActionKind::Trash, "Moved to Trash"), cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleStar, _, cx| {
                match this.current_row(cx) {
                    Some(row) if !row.is_starred => {
                        this.state.update(cx, |s, cx| s.star(row.id, cx))
                    }
                    _ => this.act(|_| (ActionKind::Unstar, "Unstarred"), cx),
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleRead, _, cx| {
                this.act(
                    |r| match r.unread_count > 0 {
                        true => (ActionKind::MarkRead, "Marked read"),
                        false => (ActionKind::MarkUnread, "Marked unread"),
                    },
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &MarkAllRead, _, cx| {
                this.state.update(cx, |s, cx| s.mark_all_read(cx))
            }))
            .on_action(cx.listener(|this, _: &ArchiveAll, _, cx| {
                this.state.update(cx, |s, cx| s.confirm_archive_all(cx))
            }))
            .relative()
            .child(self.title_bar(window, cx))
            .child(self.body(&moving, window, cx))
            .when(spec.hint_bar, |d| d.child(self.hint_bar(cx)))
            .children(self.activity.clone())
            .when_some(self.open.as_ref(), |d, open| d.child(open.view()))
    }
}

/// The button of a job and the "Undo" of the toast do the same.
fn same_undo(fix: &Fix, toast: &Toast) -> bool {
    match (fix, &toast.undo) {
        (Fix::Undo(ids), Some(Undo::Actions(of))) => ids.iter().any(|id| of.contains(id)),
        (Fix::TakeBack(id), Some(Undo::Send(of))) => id == of,
        _ => false,
    }
}

impl Shell {
    /// Activity shows a job with the same "Undo".
    fn in_activity(&self, toast: &Toast, cx: &App) -> bool {
        let s = self.state.read(cx);
        let mut fixes = s.activity.jobs.iter().flat_map(|j| &j.fixes);
        s.activity_open && toast.offer.is_none() && fixes.any(|fix| same_undo(fix, toast))
    }

    /// The toast, or the last one while it fades. `place` puts it on its card.
    fn toast_view(
        &self,
        stacked: bool,
        place: impl FnOnce(Div) -> Div,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.toast.as_ref().filter(|t| !self.in_activity(t, cx));
        let toast = shown.or(self.leaving.as_ref().map(|(t, _)| t))?;
        let view = place(palette::toast::content(
            toast,
            stacked,
            cx.listener(|this, _, _, cx| this.accept_offer(cx)),
            cx.listener(|this, _, _, cx| this.undo(cx)),
            cx.listener(|this, _, _, cx| {
                this.close_toast(cx);
            }),
            cx,
        ));
        Some(match shown {
            Some(_) => motion::toast_in(self.toast_number, view).into_any_element(),
            None => motion::toast_out(self.toast_number, view).into_any_element(),
        })
    }

    fn title_bar(&self, window: &Window, cx: &App) -> impl IntoElement {
        let s = self.state.read(cx);
        let c = colors(cx);
        // Command: the input replaces the tabs while it has focus or a query is active.
        let search_open = self.search.read(cx).active || self.search.read(cx).focused;
        let tabs = s.spec().nav == NavStyle::Tabs && !search_open;
        TitleBar::new().h(ui::rem(34.)).bg(c.window).border_b_0().child(
            div()
                .flex_1()
                .min_w_0()
                // Room for the title bar's left padding (12 px) and three
                // window buttons (34 px each): it never gets narrower than
                // its content.
                .max_w(window.viewport_size().width - px(114.))
                .flex()
                .items_center()
                .gap_3()
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child("Tidemail"))
                .when(tabs, |d| d.child(tabs::render(&self.state, cx)))
                // The search box is 360 px wide, but gives way to the tabs
                // down to 200 px.
                .child(
                    div()
                        .flex_1()
                        .min_w(ui::rem(200.))
                        .flex()
                        .map(|d| if tabs { d.justify_end() } else { d.justify_center() })
                        // The title bar drags the window on mouse down + move and
                        // marks itself a drag area; that ate clicks on the input's
                        // clear button. The slot keeps its clicks.
                        .child(
                            div()
                                .id("search-slot")
                                .w_full()
                                .max_w(ui::rem(360.))
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(self.search.clone()),
                        ),
                )
                .when(tabs, |d| d.child(div().w(ui::rem(12.))))
                .text_color(c.fg),
        )
    }

    /// Above the list, `width` px wide: the inbox tabs, or the view's title and
    /// unread count.
    fn list_header(&self, width: f32, cx: &App) -> impl IntoElement {
        let s = self.state.read(cx);
        let c = colors(cx);
        // Drafts lists the drafts table: the DRAFT label count does not apply.
        let unread = if DraftList::active(s) { 0 } else { s.unread(&s.nav.view) };
        let spec = s.spec();
        let groups = groups::render(&self.state, spec.nav == NavStyle::Tabs, cx);
        let (left, right) = row::inset(spec.row);
        // The three tabs with their counts need the whole of a narrow list.
        let fits = groups.is_none() || width >= MARK_ALL_MIN * s.settings.text_scale();
        let mark_all = unread > 0 && fits;
        let archive_all = s.can_archive_all() && fits;
        let ended_project = s.open_project().is_some_and(|p| p.ended);
        div()
            .h(ui::rem(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(left))
            .pr(px(right))
            .map(|d| match groups {
                Some(tabs) => d.child(tabs),
                None => d
                    .child(
                        div()
                            .text_size(ui::rem(ui::TEXT_LG))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(s.nav.title.clone()),
                    )
                    .when(ended_project, |d| d.child(ui::tag("Ended", c)))
                    .when(unread > 0, |d| {
                        d.child(
                            div()
                                .text_size(ui::rem(ui::TEXT_SM))
                                .text_color(c.muted_fg)
                                .child(format!("{unread} unread")),
                        )
                    }),
            })
            .when(mark_all || archive_all, |d| d.child(div().flex_1()))
            .when(mark_all, |d| {
                d.child(
                    div()
                        .id("mark-all-read")
                        .flex_none()
                        .py_1()
                        .cursor_pointer()
                        .text_size(ui::rem(ui::TEXT_SM))
                        .text_color(c.muted_fg)
                        .hover(|d| d.text_color(c.fg))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(MarkAllRead), cx)
                        })
                        .child("Mark all read"),
                )
            })
            .when(archive_all, |d| {
                d.child(
                    ui::icon_button("archive-all", "icons/tide-archive.svg", "Archive all  Shift+E", cx)
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(ArchiveAll), cx)),
                )
            })
    }

    fn body(&self, moving: &Moving, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let spec = s.spec();
        let c = colors(cx);
        let searching = self.search.read(cx).active;
        let clear = self.clear_group(cx).map(|group| calm::render(group, moving.calm, &self.state, cx));
        // A new message that was sent leaves over what was behind it.
        let sent = self.sent.as_ref().map(|(form, _)| form.clone());
        let sent = sent.filter(|form| form.read(cx).thread().is_none());
        let sheet = |view: AnyElement| {
            let sheet = ui::sheet(c).debug_selector(|| "sheet".into());
            let Some(form) = sent else {
                return sheet.child(view);
            };
            let form = motion::sent_form(div().size_full().child(form));
            sheet
                .relative()
                .child(div().size_full().opacity(moving.mail).child(view))
                .child(div().absolute().inset_0().overflow_hidden().child(form))
        };
        let card = |toast: Div| {
            let card = palette::toast::card(toast, cx);
            div().absolute().bottom_3().left_3().right_3().child(card)
        };
        let row = div().flex_1().min_h_0().flex();
        if spec.reader == ReaderPlacement::Replace {
            // Command: one pane; the reader replaces the list while reading.
            let open = match self.compose_in_pane(cx) {
                Some(compose) => Some(compose.into_any_element()),
                None => s.reading.then(|| self.reader.clone().into_any_element()),
            };
            let pane = div().size_full().flex();
            return row.child(match (open, searching) {
                (Some(view), _) => pane
                    .justify_center()
                    .px(px(SHEET_GAP))
                    .child(sheet(view).max_w(ui::rem(SHEET_MAX))),
                (None, true) => pane.child(self.search.read(cx).results.clone()),
                (None, false) => pane
                    .flex_col()
                    .child(self.list_header(window.viewport_size().width.into(), cx))
                    .child(div().flex_1().min_h_0().map(|d| match clear {
                        Some(clear) => d.px(px(SHEET_GAP)).child(clear),
                        None => d.child(self.list_view(cx)),
                    })),
            });
        }
        let list_width = spec.list_width_in(
            window.viewport_size().width.into(),
            s.settings.text_scale(),
        );
        row.when(spec.nav == NavStyle::Sidebar, |d| {
            d.child(sidebar::render(&self.state, &moving.sections, cx))
        })
        .child(
            div()
                .w(px(list_width))
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .relative()
                .when(!searching, |d| d.child(self.list_header(list_width, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        // The toast sits over the list.
                        .relative()
                        .map(|d| match (searching, &clear) {
                            (true, _) => d.child(self.search.read(cx).results.clone()),
                            (false, None) => d.child(self.list_view(cx)),
                            // The sheet says it.
                            (false, Some(_)) => d,
                        })
                        // Over Activity too, but not over an overlay: that
                        // comes later.
                        .children(self.toast_view(true, card, cx).map(deferred)),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .pr(px(SHEET_GAP))
                .pb(px(SHEET_GAP))
                .child(sheet(match (self.compose_in_pane(cx), clear) {
                    (Some(compose), _) => compose.into_any_element(),
                    (None, Some(clear)) => clear.into_any_element(),
                    (None, None) if s.selected.is_none() => {
                        ui::empty(self.sheet_text(cx), cx).into_any_element()
                    }
                    (None, None) => self.reader.clone().into_any_element(),
                })),
        )
    }

    /// Command: key hints (a click does the same) and the status line along
    /// the bottom.
    fn hint_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let c = colors(cx);
        let archive = if s.in_archive() { "To Inbox" } else { "Archive" };
        let hints: &[(&[&str], &str, &dyn Action)] = if self.compose.is_some() {
            &[
                (&["Ctrl", "Enter"], "Send", &SendMail),
                (&["Tab"], "Next field", &FocusNextField),
                (&["Esc"], "Save draft", &Escape),
                (&["Ctrl", "Shift", "D"], "Discard", &DiscardDraft),
            ]
        } else if s.reading {
            &[
                (&["Esc"], "Back", &CloseReader),
                (&["r"], "Reply", &Reply),
                (&["j"], "Next", &SelectNext),
                (&["k"], "Previous", &SelectPrev),
                (&["e"], archive, &Archive),
                (&["#"], "Trash", &Trash),
                (&["s"], "Star", &ToggleStar),
                (&["l"], "Label", &PickLabel),
                (&["p"], "Project", &PickProject),
            ]
        } else {
            &[
                (&["c"], "Compose", &ComposeNew),
                (&["j"], "Next", &SelectNext),
                (&["k"], "Previous", &SelectPrev),
                (&["Enter"], "Open", &OpenThread),
                (&["e"], archive, &Archive),
                (&["#"], "Trash", &Trash),
                (&["/"], "Search", &FocusSearch),
                (&["g", "p"], "Projects", &GoProject),
                (&["g", "l"], "Labels", &GoLabel),
                (&["Ctrl", "K"], "Commands", &CommandPalette),
            ]
        };
        // The open form handles its keys, also while focus is elsewhere.
        let target = self.compose().map_or(self.focus.clone(), |f| f.focus_handle(cx));
        let toast = self.toast_view(false, |toast| toast, cx);
        let toasting = toast.is_some();
        div()
            .h(ui::rem(30.))
            .flex_none()
            .px_3()
            .flex()
            .items_center()
            .gap_4()
            .map(|d| match toast {
                // Toasts take the place of the hints (never over the webview).
                Some(t) => d.child(t),
                // Hints that do not fit wrap to a second line, out of sight.
                None => d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_wrap()
                        .gap_x_4()
                        .overflow_hidden()
                        .children(hints.iter().map(|(keys, text, action)| {
                            let (action, target) = (action.boxed_clone(), target.clone());
                            ui::key_hint(keys, text, cx)
                                .id(*text)
                                .h_full()
                                .cursor_pointer()
                                .hover(|d| d.text_color(c.fg))
                                // Focus stays in the compose field.
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .on_click(move |_, window, cx| {
                                    target.dispatch_action(action.as_ref(), window, cx)
                                })
                        })),
                ),
            })
            .when(toasting, |d| d.child(div().flex_1()))
            .child(
                div()
                    .flex_none()
                    .h(ui::rem(26.))
                    .max_w(ui::rem(300.))
                    // Its text ends at the padding of the bar.
                    .mr_neg_2()
                    .child(status::line(&self.state, cx)),
            )
    }
}
