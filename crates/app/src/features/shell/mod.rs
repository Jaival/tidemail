//! Window content: title bar with the search slot, sidebar, thread list, reader.
//! Owns keyboard focus and routes actions.

mod groups;
pub mod nav;
mod sidebar;
mod tabs;
#[cfg(test)]
mod tests;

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
        list::ThreadList,
        palette::{
            self,
            toast::{Tone, Toast, Undo},
            Picker,
        },
        reader::Reader,
        search::{Results, Search, SearchEvent},
        status::{self, SyncDetails},
    },
    preset::{NavStyle, ReaderPlacement},
    state::{AppState, Nav, Overlay, StateEvent},
    theme::colors,
    ui,
};

/// List width from which "Mark all read" and "Archive all" fit beside the
/// inbox tabs.
const MARK_ALL_MIN: f32 = 380.0;

pub struct Shell {
    pub state: Entity<AppState>,
    pub list: Entity<ThreadList>,
    /// The Drafts view's list (replaces `list` while the view is Drafts).
    pub drafts: Entity<DraftList>,
    pub reader: Entity<Reader>,
    pub search: Entity<Search>,
    focus: FocusHandle,
    /// The picker for the top overlay.
    picker: Option<(Overlay, Entity<Picker>)>,
    /// The Appearance overlay, while it is the top overlay.
    appearance: Option<Entity<Appearance>>,
    /// The Accounts and sync overlay, while it is the top overlay.
    accounts: Option<Entity<AccountsPanel>>,
    /// The Sync details overlay, while it is the top overlay.
    sync_details: Option<Entity<SyncDetails>>,
    toast: Option<Toast>,
    toast_timer: Option<Task<()>>,
    /// Compose form: a new message in the reader's place, a reply / forward
    /// inline at the bottom of the reader.
    compose: Option<(Entity<Compose>, Subscription)>,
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
        let sub = cx.subscribe_in(&state, window, |this, _, event, window, cx| match event {
            StateEvent::NavChanged
            | StateEvent::AccountsChanged
            | StateEvent::SidebarChanged
            | StateEvent::StatusChanged
            | StateEvent::ReadingChanged
            | StateEvent::ComposeChanged
            | StateEvent::SettingsChanged => cx.notify(),
            StateEvent::OverlaysChanged => this.sync_picker(window, cx),
            StateEvent::ActionDone { text, action_ids, offer } => this.show_toast(
                Toast {
                    text: text.clone(),
                    undo: Some(Undo::Actions(action_ids.clone())),
                    tone: Tone::Info,
                    offer: offer.clone(),
                },
                window, cx,
            ),
            StateEvent::GroupSet {
                text,
                pattern,
                before,
            } => this.show_toast(
                Toast {
                    text: text.clone(),
                    undo: Some(Undo::Group {
                        pattern: pattern.clone(),
                        before: *before,
                    }),
                    tone: Tone::Info,
                    offer: None,
                },
                window, cx,
            ),
            StateEvent::SendQueued { outbox_id } => this.show_toast(
                Toast {
                    text: "Sending…".into(),
                    undo: Some(Undo::Send(*outbox_id)),
                    tone: Tone::Info,
                    offer: None,
                },
                window, cx,
            ),
            StateEvent::ReopenCompose(mail) => this.open_compose((**mail).clone(), window, cx),
            StateEvent::DraftDiscarded { key, reopen } => this.show_toast(
                Toast {
                    text: "Draft discarded".into(),
                    undo: Some(Undo::Draft {
                        key: key.clone(),
                        reopen: *reopen,
                    }),
                    tone: Tone::Info,
                    offer: None,
                },
                window, cx,
            ),
            StateEvent::ActionFailed { text } => this.show_toast(
                Toast {
                    text: text.clone(),
                    undo: None,
                    tone: Tone::Error,
                    offer: None,
                },
                window, cx,
            ),
            StateEvent::SendFinished { sent } => this.show_toast(
                Toast {
                    text: if *sent {
                        "Message sent".into()
                    } else {
                        "Message not sent. It is in Drafts: open it to try again.".into()
                    },
                    undo: None,
                    tone: if *sent { Tone::Success } else { Tone::Error },
                    offer: None,
                },
                window,
                cx,
            ),
            StateEvent::Notice { text } => this.show_toast(
                Toast {
                    text: text.clone(),
                    undo: None,
                    tone: Tone::Info,
                    offer: None,
                },
                window, cx,
            ),
            _ => {}
        });
        // The "Synced N s ago" text ages: repaint now and then.
        let mut age = std::time::Duration::ZERO;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(status::SEND_TICK).await;
            let tick = this.update(cx, |this, cx| {
                age += status::SEND_TICK;
                if age >= status::TICK || this.state.read(cx).status.pending_sends > 0 {
                    age = std::time::Duration::ZERO;
                    cx.notify();
                }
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
            picker: None,
            appearance: None,
            accounts: None,
            sync_details: None,
            toast: None,
            toast_timer: None,
            compose: None,
            compose_focus: None,
            _subscriptions: vec![sub, leave, lost, observe],
        }
    }

    /// Open or close the picker to match the top overlay; focus goes back to
    /// the shell when no picker is left.
    fn sync_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.state.read(cx).top_overlay().cloned();
        let shown = match (&self.picker, &self.appearance, &self.accounts) {
            (Some((o, _)), ..) => Some(o.clone()),
            (None, Some(a), _) => Some(a.read(cx).overlay()),
            (None, None, Some(_)) => Some(Overlay::Accounts),
            (None, None, None) => self.sync_details.as_ref().map(|_| Overlay::SyncDetails),
        };
        if shown == top {
            return;
        }
        if shown.is_none() {
            let focused = self.compose().is_some_and(|c| c.read(cx).focused(window, cx));
            self.compose_focus = window.focused(cx).filter(|_| focused);
        }
        self.appearance = match top {
            Some(Overlay::Appearance { fonts }) => Some(self.appearance.take().unwrap_or_else(|| {
                cx.new(|cx| Appearance::new(self.state.clone(), fonts, window, cx))
            })),
            _ => None,
        };
        self.accounts = match top {
            Some(Overlay::Accounts) => Some(self.accounts.take().unwrap_or_else(|| {
                cx.new(|cx| AccountsPanel::new(self.state.clone(), window, cx))
            })),
            _ => {
                if let Some(panel) = self.accounts.take() {
                    panel.update(cx, |p, cx| p.flush(cx));
                }
                None
            }
        };
        self.sync_details = matches!(top, Some(Overlay::SyncDetails))
            .then(|| cx.new(|cx| SyncDetails::new(self.state.clone(), window, cx)));
        self.picker =
            top.and_then(|o| palette::open(&o, &self.state, window, cx).map(|picker| (o, picker)));
        if !self.overlay_shown() {
            match self.compose_focus.take().filter(|_| self.compose.is_some()) {
                Some(field) => field.focus(window, cx),
                None => self.focus.focus(window, cx),
            }
        }
        cx.notify();
    }

    /// An overlay has the focus: the single-key shortcuts are off.
    fn overlay_shown(&self) -> bool {
        self.picker.is_some()
            || self.appearance.is_some()
            || self.accounts.is_some()
            || self.sync_details.is_some()
    }

    /// Show a toast for its lifetime (replaces the current one).
    fn show_toast(&mut self, toast: Toast, window: &mut Window, cx: &mut Context<Self>) {
        let timing = Toast {
            text: SharedString::default(),
            undo: toast.undo.clone(),
            tone: toast.tone,
            offer: toast.offer.clone(),
        };
        self.toast = Some(toast);
        self.toast_timer = Some(cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let active = || {
                this.update_in(cx, |_, window, _| window.is_window_active())
                    .unwrap_or(true)
            };
            palette::toast::expire(&timing, executor, active).await;
            let _ = this.update(cx, |this, cx| this.close_toast(cx));
        }));
        cx.notify();
    }

    fn close_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = None;
        self.toast_timer = None;
        cx.notify();
    }

    /// "Always for this sender" on the current toast.
    fn accept_offer(&mut self, cx: &mut Context<Self>) {
        if let Some(offer) = self.toast.take().and_then(|t| t.offer) {
            self.toast_timer = None;
            self.state.update(cx, |s, cx| s.offer_rule(offer.pattern, offer.project, cx));
            cx.notify();
        }
    }

    /// Undo the action of the current toast (Ctrl+Z or the button).
    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(Toast {
            undo: Some(undo), ..
        }) = self.toast.take()
        {
            self.toast_timer = None;
            self.state.update(cx, |s, cx| match undo {
                Undo::Actions(ids) => s.undo(ids, cx),
                Undo::Send(id) => s.take_back_send(id, cx),
                Undo::Draft { key, reopen } => s.restore_draft(key, reopen, cx),
                Undo::Group { pattern, before } => s.set_group(pattern, before, false, cx),
            });
            cx.notify();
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
            self.show_toast(
                Toast {
                    text: if self.state.read(cx).accounts.is_empty() {
                        "Add a Gmail account first (Ctrl+K, Add account…)".into()
                    } else {
                        "Sign in to an account first (Ctrl+K, Sign in)".into()
                    },
                    undo: None,
                    tone: Tone::Info,
                    offer: None,
                },
                window, cx,
            );
            return;
        };
        let mail = OutgoingMail { account_id, ..mail };
        let inline = mail.reply.as_ref().map(|r| r.thread_id);
        let state = self.state.clone();
        let compose = cx.new(|cx| Compose::new(state, mail, window, cx));
        let sub = cx.subscribe_in(&compose, window, |this, _, event, window, cx| match event {
            ComposeEvent::Send(mail) => {
                let mail = (**mail).clone();
                this.state.update(cx, |s, cx| s.send(mail, cx));
                this.close_compose(window, cx);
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
            self.show_toast(
                Toast {
                    text: "Draft saved".into(),
                    undo: None,
                    tone: Tone::Info,
                    offer: None,
                },
                window, cx,
            );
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
            if let Ok(Some(mail)) = task.await {
                let mail = OutgoingMail {
                    draft_rev: mail.draft_rev + 1,
                    ..mail
                };
                state.update(cx, |s, cx| s.discard_draft(mail, false, cx));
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

    /// Esc: close the top overlay (Appearance puts back its settings).
    /// False if none is open.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(top) = self.state.read(cx).top_overlay().cloned() else {
            return false;
        };
        match (&top, self.appearance.clone()) {
            (Overlay::Appearance { .. }, Some(a)) => a.update(cx, |a, cx| a.cancel(window, cx)),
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

    /// The results list, while a query is active.
    fn results(&self, cx: &App) -> Option<Entity<Results>> {
        let s = self.search.read(cx);
        s.active.then(|| s.results.clone())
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
        let theme = cx.theme();
        let spec = self.state.read(cx).spec();
        let mut context = KeyContext::default();
        // While a picker or the search input has focus the single-key
        // bindings must not match: the shell context is replaced.
        context.add(if self.overlay_shown() {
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
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                match (this.results(cx), this.in_drafts(cx)) {
                    (Some(r), _) => r.update(cx, |r, cx| r.select_next(cx)),
                    (None, true) => this.drafts.update(cx, |l, cx| l.select_next(cx)),
                    (None, false) => this.list.update(cx, |l, cx| l.select_next(cx)),
                }
            }))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| {
                match (this.results(cx), this.in_drafts(cx)) {
                    (Some(r), _) => r.update(cx, |r, cx| r.select_prev(cx)),
                    (None, true) => this.drafts.update(cx, |l, cx| l.select_prev(cx)),
                    (None, false) => this.list.update(cx, |l, cx| l.select_prev(cx)),
                }
            }))
            .on_action(cx.listener(|this, _: &OpenThread, _, cx| {
                match (this.results(cx), this.in_drafts(cx)) {
                    (Some(r), _) => r.update(cx, |r, cx| r.open_current(cx)),
                    (None, true) => this.drafts.update(cx, |l, cx| l.open_current(cx)),
                    (None, false) => this.list.update(cx, |l, cx| l.open_current(cx)),
                }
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
                this.state.update(cx, |s, cx| s.sync_now(cx))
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
                this.act(
                    |r| match r.is_starred {
                        true => (ActionKind::Unstar, "Unstarred"),
                        false => (ActionKind::Star, "Starred"),
                    },
                    cx,
                )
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
            .child(self.body(window, cx))
            .when(spec.hint_bar, |d| d.child(self.hint_bar(cx)))
            .when_some(self.picker.as_ref(), |d, (_, p)| d.child(p.clone()))
            .when_some(self.appearance.clone(), |d, a| d.child(a))
            .when_some(self.accounts.clone(), |d, a| d.child(a))
            .when_some(self.sync_details.clone(), |d, s| d.child(s))
    }
}

impl Shell {
    fn toast_content(&self, stacked: bool, cx: &Context<Self>) -> Option<Div> {
        let toast = self.toast.as_ref()?;
        Some(palette::toast::content(
            toast,
            stacked,
            cx.listener(|this, _, _, cx| this.accept_offer(cx)),
            cx.listener(|this, _, _, cx| this.undo(cx)),
            cx.listener(|this, _, _, cx| this.close_toast(cx)),
            cx,
        ))
    }

    fn title_bar(&self, window: &Window, cx: &App) -> impl IntoElement {
        let s = self.state.read(cx);
        let c = colors(cx);
        // Command: the input replaces the tabs while it has focus or a query is active.
        let search_open = self.search.read(cx).active || self.search.read(cx).focused;
        let tabs = s.spec().nav == NavStyle::Tabs && !search_open;
        TitleBar::new().h(ui::rem(34.)).child(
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

    /// Above the list (Tide), `width` px wide: the inbox tabs, or the view's
    /// title and unread count.
    fn list_header(&self, width: f32, cx: &App) -> impl IntoElement {
        let s = self.state.read(cx);
        let c = colors(cx);
        // Drafts lists the drafts table: the DRAFT label count does not apply.
        let unread = if DraftList::active(s) { 0 } else { s.unread(&s.nav.view) };
        let groups = groups::render(&self.state, false, cx);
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
            .map(|d| match groups {
                Some(tabs) => d.px_2().child(tabs),
                None => d
                    .px_4()
                    .child(
                        div()
                            .text_size(ui::rem(ui::TEXT_LG + 2.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(s.nav.title.clone()),
                    )
                    .when(ended_project, |d| {
                        d.child(
                            div()
                                .px(px(6.))
                                .h(ui::rem(18.))
                                .flex()
                                .items_center()
                                .rounded(px(ui::RADIUS_SM))
                                .border_1()
                                .border_color(c.border)
                                .text_size(ui::rem(ui::TEXT_XS))
                                .text_color(c.muted_fg)
                                .child("Ended"),
                        )
                    })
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
                        .px_2()
                        .py_1()
                        .rounded(px(ui::RADIUS))
                        .cursor_pointer()
                        .text_size(ui::rem(ui::TEXT_SM))
                        .text_color(c.muted_fg)
                        .hover(|d| d.bg(c.border).text_color(c.fg))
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

    fn body(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let spec = s.spec();
        let c = colors(cx);
        let searching = self.search.read(cx).active;
        let row = div().flex_1().min_h_0().flex();
        if spec.reader == ReaderPlacement::Replace {
            // Command: one pane; the reader replaces the list while reading.
            let compose = self.compose_in_pane(cx);
            return row.child(div().size_full().map(|d| match (compose, s.reading, searching) {
                (Some(compose), ..) => d.child(compose),
                (None, true, _) => d.child(self.reader.clone()),
                (None, false, true) => d.child(self.search.read(cx).results.clone()),
                (None, false, false) => match groups::render(&self.state, true, cx) {
                    Some(tabs) => d
                        .flex()
                        .flex_col()
                        .child(tabs.h(ui::rem(36.)).flex_none().px_3())
                        .child(div().flex_1().min_h_0().child(self.list_view(cx))),
                    None => d.child(self.list_view(cx)),
                },
            }));
        }
        let list_width = spec.list_width_in(
            window.viewport_size().width.into(),
            s.settings.text_scale(),
        );
        row.when(spec.nav == NavStyle::Sidebar, |d| {
            d.child(sidebar::render(&self.state, cx))
        })
        .child(
            div()
                .w(px(list_width))
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .relative()
                .bg(c.bg)
                .border_x_1()
                .border_color(c.border)
                .when(!searching, |d| d.child(self.list_header(list_width, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        // The toast sits over the list.
                        .relative()
                        .child(match searching {
                            true => self.search.read(cx).results.clone().into_any_element(),
                            false => self.list_view(cx).into_any_element(),
                        })
                        .when_some(self.toast_content(true, cx), |d, t| {
                            let tone = self.toast.as_ref().map_or(Tone::Info, |t| t.tone);
                            d.child(
                                div()
                                    .absolute()
                                    .bottom_3()
                                    .left_3()
                                    .right_3()
                                    .child(palette::toast::card(t, tone, cx)),
                            )
                        }),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(c.bg)
                .map(|d| match self.compose_in_pane(cx) {
                    Some(compose) => d.child(compose),
                    None => d.child(self.reader.clone()),
                }),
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
        div()
            .h(ui::rem(30.))
            .flex_none()
            .px_3()
            .flex()
            .items_center()
            .gap_4()
            .bg(c.chrome)
            .border_t_1()
            .border_color(c.border)
            .map(|d| match self.toast_content(false, cx) {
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
            .when(self.toast.is_some(), |d| d.child(div().flex_1()))
            .child(div().flex_none().child(status::line(&self.state, cx)))
    }
}
