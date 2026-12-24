//! Shared app state: one entity per window. Frozen for Phase 1G-B; changes
//! go through docs/HANDOFF.md.
//!
//! Views read fields directly and call methods to change them. Every change
//! emits a [`StateEvent`]; views subscribe to the ones they need.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui_kit::{App, AppContext, Context, EventEmitter, SharedString, Task, Window};
use tidemail_db::{
    read, rules,
    types::{
        is_project_key, own_domain, project_key, Account, AccountSyncState, ActionKind, ActionRequest,
        InboxGroup, Label, OutgoingMail, ReplyKind, SyncStatus, ThreadRow, ThreadSender,
        UnreadCount, View, ARCHIVE_KEY,
    },
    write,
};
use tidemail_sync::Engine;

use crate::{
    data::{self, Db},
    features::{
        palette::{threads, toast::RuleOffer},
        status::Peaks,
    },
    format,
    preset::{Preset, PresetSpec},
    settings::{Settings, ThemePref},
};

/// "Archive all" offers the threads older than this first (30 days).
const ARCHIVE_AGE_MS: i64 = 30 * 86_400_000;

/// A section of the Tide sidebar that can be collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Accounts,
    Projects,
    Labels,
}

/// What the rule picker offers for a thread (`AppState::pick_rule`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleInfo {
    /// Sender of the newest received message.
    pub email: String,
    /// "@x.io", unless a mail provider.
    pub domain: Option<String>,
    /// The thread's project, if active: what a new rule sends mail to.
    pub project: Option<String>,
    pub sender_rule: Option<String>,
    pub domain_rule: Option<String>,
}

/// "ann@x.io", or "everyone at x.io" for a domain pattern.
pub fn rule_who(pattern: &str) -> String {
    match pattern.strip_prefix('@') {
        Some(domain) => format!("everyone at {domain}"),
        None => pattern.to_owned(),
    }
}

/// One project (`Projects/<name>`), joined across accounts by name (ADR 0005).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Cross-account `thread_labels` key (`p:<lowercase name>`).
    pub key: String,
    /// Display name without the `Projects/` prefix.
    pub name: String,
    /// Hidden (`labelListVisibility = labelHide`) in every account that has it.
    pub ended: bool,
}

/// A list in the sidebar: a label, unified or for one account.
#[derive(Debug, Clone, PartialEq)]
pub struct Nav {
    pub view: View,
    pub title: SharedString,
}

impl Nav {
    pub fn inbox() -> Self {
        Self {
            view: data::inbox(),
            title: "Inbox".into(),
        }
    }
}

/// Something drawn over the panes. While any is open the reader hides its
/// webview (the OS draws it above GPUI).
#[derive(Debug, Clone, PartialEq)]
pub enum Overlay {
    Palette,
    LabelPicker {
        thread_id: i64,
        account_id: i64,
    },
    MovePicker {
        thread_id: i64,
        account_id: i64,
    },
    /// Put the thread in a project, or create one (`p`).
    ProjectPicker {
        thread_id: i64,
        account_id: i64,
    },
    /// Inbox group for a thread's sender or domain (`t`).
    GroupPicker(ThreadSender),
    /// Project rules for a thread's sender or domain (Ctrl+K).
    RulePicker(RuleInfo),
    /// "Always add mail from ann@x.io to House?", with the stored threads in
    /// no project that it adds now.
    RuleConfirm {
        pattern: String,
        project: String,
        threads: Vec<i64>,
    },
    /// "Go to project": active projects (`g p`).
    GoProjectPicker,
    /// "Go to label": every label, for the tabs (`g l`).
    GoPicker,
    /// Installed spell check languages.
    SpellLanguagePicker,
    /// "Sign out?": keep the mail on this PC, or delete it (with what that
    /// deletes); the only path to `sign_out`.
    SignOutConfirm {
        account_id: i64,
        email: String,
        drafts: i64,
        unsent: i64,
        files: i64,
    },
    /// "Archive in Updates?": the threads older than 30 days, or all. They are
    /// the threads that were counted: mail that arrives meanwhile stays.
    ArchiveConfirm {
        title: String,
        /// In Main, where the starred threads are. They stay.
        starred: bool,
        old: Vec<i64>,
        all: Vec<i64>,
    },
    /// New name for a user label (Ctrl+K in the label, or its sidebar menu).
    LabelRename {
        account_id: i64,
        label_key: String,
        name: String,
    },
    /// "Delete label Work?", with the threads that lose it.
    LabelDeleteConfirm {
        account_id: i64,
        label_key: String,
        name: String,
        threads: usize,
    },
    /// New name for a project (Ctrl+K in the project, or its sidebar menu).
    ProjectRename {
        project_key: String,
        name: String,
    },
    /// "Delete project House?", with the threads that lose it.
    ProjectDeleteConfirm {
        project_key: String,
        name: String,
        threads: usize,
    },
    /// Theme, accent and fonts (`features::appearance`); `fonts` opens the Fonts tab.
    Appearance { fonts: bool },
    /// How much mail each account keeps; download older mail (`features::accounts`).
    Accounts,
    /// Last and next check, what is left, the last error (`features::status`).
    SyncDetails,
    /// Not pushed: toasts sit in the list pane or hint bar, never over the webview (ADR 0002).
    #[allow(dead_code)]
    Toast,
}

#[derive(Debug, Clone)]
pub enum StateEvent {
    NavChanged,
    /// The current thread changed (`AppState::selected`).
    SelectionChanged,
    /// The reader opened or closed (`AppState::reading`).
    ReadingChanged,
    /// Rows changed in the database (sync or a local action).
    DataChanged {
        thread_ids: Vec<i64>,
        label_keys: Vec<String>,
    },
    AccountsChanged,
    /// A sidebar section was collapsed or expanded (saved without
    /// `SettingsChanged`, which would reload the reader page).
    SidebarChanged,
    StatusChanged,
    OverlaysChanged,
    SettingsChanged,
    /// A user action was applied locally. `action_ids` undo it. `offer`:
    /// the toast also offers a project rule.
    ActionDone {
        text: SharedString,
        action_ids: Vec<i64>,
        offer: Option<RuleOffer>,
    },
    /// A sender or domain got another inbox group; `before` undoes it.
    GroupSet {
        text: SharedString,
        pattern: String,
        before: Option<InboxGroup>,
    },
    ActionFailed {
        text: SharedString,
    },
    /// A queued message was sent, or failed for good (toast).
    SendFinished {
        sent: bool,
    },
    /// Information for a toast without undo (sign-in progress).
    Notice {
        text: SharedString,
    },
    /// Compose opened or closed (`AppState::composing`).
    ComposeChanged,
    /// A message went into the send queue; `outbox_id` undoes it.
    SendQueued {
        outbox_id: i64,
    },
    /// Open compose with this message (reply / forward, undo send, edit a
    /// failed send).
    ReopenCompose(Box<OutgoingMail>),
    /// A draft was discarded; `key` restores it (undo toast). `reopen`: it
    /// was open in compose, so undo opens it again.
    DraftDiscarded { key: String, reopen: bool },
    /// "Spell check language…" picked this language (the open compose
    /// switches to it).
    SpellLanguage(String),
}

pub struct AppState {
    pub db: Arc<Db>,
    pub engine: Arc<Engine>,
    pub accounts: Vec<Account>,
    pub labels: Vec<Label>,
    /// Unread threads per account and label; reloaded with `labels`.
    pub unread: Vec<UnreadCount>,
    pub nav: Nav,
    /// Account whose Starred / Sent / Drafts rows the sidebar shows. A label
    /// does not change it: the labels below would move under the mouse.
    pub open_account: Option<i64>,
    /// Current thread: selected in the list, shown by the reader.
    pub selected: Option<i64>,
    /// The project the reader suggests for its thread: (thread, project key).
    /// The `p` picker lists it first at once, so `p` `Enter` accepts it.
    pub suggested: Option<(i64, String)>,
    /// The reader is on screen. With `ReaderPlacement::Replace` it replaces the list.
    pub reading: bool,
    /// A search query is active: its results replace the thread list.
    pub searching: bool,
    /// Compose is open: in the reader's place, or inline under a thread.
    pub composing: bool,
    /// Thread whose reply / forward is open inline at the bottom of the reader.
    pub compose_thread: Option<i64>,
    pub status: SyncStatus,
    pub status_peaks: Peaks,
    pub settings: Settings,
    /// Spell check language of the open compose (the picker checks it).
    pub spell_language: Option<String>,
    settings_path: PathBuf,
    /// The last write of `settings.json`; the next one waits for it.
    settings_write: Task<()>,
    overlays: Vec<Overlay>,
    labels_reload: Option<Task<()>>,
}

impl EventEmitter<StateEvent> for AppState {}

impl AppState {
    pub fn new(
        db: Arc<Db>,
        engine: Arc<Engine>,
        accounts: Vec<Account>,
        labels: Vec<Label>,
        unread: Vec<UnreadCount>,
        settings_path: PathBuf,
        preset_override: Option<Preset>,
    ) -> Self {
        let status = engine.status();
        let mut status_peaks = Peaks::default();
        status_peaks.update(&status);
        let mut settings = Settings::load(&settings_path);
        if let Some(p) = preset_override {
            settings.preset = p;
        }
        Self {
            db,
            engine,
            accounts,
            labels,
            unread,
            nav: Nav::inbox(),
            open_account: None,
            selected: None,
            suggested: None,
            reading: false,
            searching: false,
            composing: false,
            compose_thread: None,
            status_peaks,
            status,
            settings,
            spell_language: None,
            settings_path,
            settings_write: Task::ready(()),
            overlays: Vec::new(),
            labels_reload: None,
        }
    }

    pub fn account(&self, id: i64) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// Projects across every account, joined by name (case-insensitive) and
    /// sorted alphabetically. Ended when every account's label is hidden.
    pub fn projects(&self) -> Vec<Project> {
        let mut out: Vec<Project> = Vec::new();
        for l in &self.labels {
            let Some(name) = l.project_name() else {
                continue;
            };
            let key = project_key(name);
            if let Some(existing) = out.iter_mut().find(|p| p.key == key) {
                if existing.ended && !l.hidden {
                    existing.name = name.to_owned();
                }
                existing.ended &= l.hidden;
            } else {
                out.push(Project {
                    key,
                    name: name.to_owned(),
                    ended: l.hidden,
                });
            }
        }
        out.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    /// The project currently open in the thread list, if any.
    pub fn open_project(&self) -> Option<Project> {
        let key = &self.nav.view.label_key;
        if !is_project_key(key) {
            return None;
        }
        self.projects().into_iter().find(|p| p.key == *key)
    }

    /// The account needs a new Google sign-in: signed out with its mail kept,
    /// or Google refused its token (expired or revoked).
    pub fn needs_sign_in(&self, account: &Account) -> bool {
        account.signed_out
            || self
                .status
                .accounts
                .iter()
                .any(|s| s.account_id == account.id && s.state == AccountSyncState::AuthError)
    }

    /// Unread threads in a view (summed over accounts when unified).
    pub fn unread(&self, view: &View) -> i64 {
        self.unread
            .iter()
            .filter(|u| u.label_key == view.label_key)
            .filter(|u| view.account_id.is_none_or(|a| a == u.account_id))
            .map(|u| u.count)
            .sum()
    }

    pub fn spec(&self) -> &'static PresetSpec {
        self.settings.preset.spec()
    }

    pub fn navigate(&mut self, nav: Nav, cx: &mut Context<Self>) {
        if self.nav != nav {
            if !nav.view.label_key.starts_with("u:") && !is_project_key(&nav.view.label_key) {
                self.open_account = nav.view.account_id;
            }
            self.nav = nav;
            self.selected = None;
            cx.emit(StateEvent::NavChanged);
            cx.emit(StateEvent::SelectionChanged);
            self.close_reader(cx);
        }
    }

    /// The open label or project was renamed, converted or deleted (in Gmail):
    /// follow the new name/view, or go to the inbox.
    pub(crate) fn follow_label_list(&mut self, cx: &mut Context<Self>) {
        let key = self.nav.view.label_key.clone();
        if is_project_key(&key) {
            match self.projects().into_iter().find(|p| p.key == key) {
                None => self.navigate(Nav::inbox(), cx),
                Some(p) if self.nav.title != p.name => {
                    self.nav.title = p.name.into();
                    cx.notify();
                }
                Some(_) => {}
            }
            return;
        }
        if !key.starts_with("u:") {
            return;
        }
        match self.labels.iter().find(|l| l.label_key == key) {
            None => self.navigate(Nav::inbox(), cx),
            Some(l) if l.project_name().is_some() => {
                let name = l.project_name().unwrap().to_owned();
                let pk = project_key(&name);
                self.navigate(
                    Nav {
                        view: View {
                            label_key: pk,
                            account_id: None,
                        },
                        title: name.into(),
                    },
                    cx,
                );
            }
            Some(l) if self.nav.title != l.name => {
                self.nav.title = l.name.clone().into();
                cx.notify();
            }
            Some(_) => {}
        }
    }

    /// Show an inbox group: of the account whose inbox is open, else of all.
    pub fn go_group(&mut self, group: InboxGroup, cx: &mut Context<Self>) {
        let mut nav = match InboxGroup::from_key(&self.nav.view.label_key) {
            Some(_) => self.nav.clone(),
            None => Nav::inbox(),
        };
        nav.view.label_key = group.key().into();
        self.navigate(nav, cx);
    }

    /// Open the group picker for the sender of a thread.
    pub fn pick_group(&mut self, thread_id: i64, cx: &mut Context<Self>) {
        let task = self.db.read(cx, move |c| read::thread_sender(c, thread_id));
        cx.spawn(async move |this, cx| {
            let sender = task.await;
            let _ = this.update(cx, |this, cx| match sender {
                Ok(Some(_)) if this.overlay_open() => {}
                Ok(Some(sender)) => this.push_overlay(Overlay::GroupPicker(sender), cx),
                Ok(None) => cx.emit(StateEvent::Notice {
                    text: "No received mail in this thread".into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Reading the sender failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Put the mail of a sender ("ann@x.io") or a domain ("@x.io") in a group;
    /// `None` follows Gmail's category again. `toast`: say so, with undo.
    pub fn set_group(
        &mut self,
        pattern: String,
        group: Option<InboxGroup>,
        toast: bool,
        cx: &mut Context<Self>,
    ) {
        let p = pattern.clone();
        let task = self.db.read(cx, move |c| write::set_sender_group(c, &p, group));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok((before, moved)) => {
                    let text = group_text(&pattern, group, moved.len());
                    let keys = InboxGroup::ALL.map(|g| g.key().to_owned()).to_vec();
                    this.on_data_changed(moved, keys, cx);
                    if toast {
                        cx.emit(StateEvent::GroupSet {
                            text,
                            pattern,
                            before,
                        });
                    }
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Changing the group failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Make a thread current without opening it (no mark read).
    pub fn select(&mut self, thread: &ThreadRow, cx: &mut Context<Self>) {
        if self.selected != Some(thread.id) {
            self.selected = Some(thread.id);
            cx.emit(StateEvent::SelectionChanged);
        }
    }

    /// Open a thread: select it, show the reader, mark it read (silent: no
    /// toast, no undo).
    pub fn open(&mut self, thread: &ThreadRow, cx: &mut Context<Self>) {
        self.select(thread, cx);
        if !self.reading {
            self.reading = true;
            cx.emit(StateEvent::ReadingChanged);
        }
        // A signed-out account is read-only: its mail stays unread.
        let signed_out = self.account(thread.account_id).is_some_and(|a| a.signed_out);
        if thread.unread_count > 0 && !signed_out {
            self.apply(ActionKind::MarkRead, vec![thread.id], None, cx);
        }
    }

    /// Leave the reader; the selection stays.
    pub fn close_reader(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            self.reading = false;
            cx.emit(StateEvent::ReadingChanged);
        }
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_some() {
            cx.emit(StateEvent::SelectionChanged);
        }
        self.close_reader(cx);
    }

    /// Apply an action locally now (the engine sends it to Gmail later).
    /// With `text`, emits `ActionDone` for the undo toast.
    pub fn apply(
        &mut self,
        kind: ActionKind,
        thread_ids: Vec<i64>,
        text: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let req = ActionRequest { thread_ids, kind };
        let task = cx.background_spawn(async move { engine.apply_action(req) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match (result, text) {
                (Ok(ticket), Some(text)) => cx.emit(StateEvent::ActionDone {
                    text,
                    action_ids: ticket.action_ids,
                    offer: None,
                }),
                (Ok(_), None) => {}
                (Err(e), text) => cx.emit(StateEvent::ActionFailed {
                    text: format!(
                        "{} failed. {}",
                        text.unwrap_or("Action".into()),
                        format::user_error(&e)
                    )
                    .into(),
                }),
            });
        })
        .detach();
    }

    /// Mark every unread thread in the current view read, with an undo toast.
    /// Not while search results hide the view.
    pub fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        if self.searching {
            return;
        }
        let view = self.nav.view.clone();
        let task = self.db.read(cx, move |c| read::unread_thread_ids(c, &view));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(ids) if ids.is_empty() => {}
                Ok(ids) => {
                    let text = format!("Marked {} read", ids.len());
                    this.apply(ActionKind::MarkRead, ids, Some(text.into()), cx);
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Mark all read failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// The Archive list is on screen: `e` moves a thread back to the inbox.
    pub fn in_archive(&self) -> bool {
        !self.searching && self.nav.view.label_key == ARCHIVE_KEY
    }

    /// "Archive all" works in the inbox groups. Not while search results hide
    /// the view.
    pub fn can_archive_all(&self) -> bool {
        !self.searching && InboxGroup::from_key(&self.nav.view.label_key).is_some()
    }

    /// Count the threads of the current inbox group, then ask.
    pub fn confirm_archive_all(&mut self, cx: &mut Context<Self>) {
        let view = self.nav.view.clone();
        let Some(group) = InboxGroup::from_key(&view.label_key).filter(|_| self.can_archive_all())
        else {
            return;
        };
        let title = match view.account_id.and_then(|id| self.account(id)) {
            Some(a) => format!("Archive in {} of {}?", group.name(), a.email),
            None => format!("Archive in {}?", group.name()),
        };
        let task = self.db.read(cx, move |c| read::unstarred_threads(c, &view));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) if this.overlay_open() => {}
                Ok(threads) if threads.is_empty() => cx.emit(StateEvent::Notice {
                    text: format!("Nothing to archive in {}", group.name()).into(),
                }),
                Ok(threads) => {
                    let before = tidemail_db::now_ms() - ARCHIVE_AGE_MS;
                    let old = threads.iter().filter(|(_, date)| *date < before);
                    let overlay = Overlay::ArchiveConfirm {
                        title,
                        starred: group == InboxGroup::Main,
                        old: old.map(|(id, _)| *id).collect(),
                        all: threads.iter().map(|(id, _)| *id).collect(),
                    };
                    this.push_overlay(overlay, cx)
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Archive all failed. {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Archive the threads the user confirmed, with an undo toast.
    pub fn archive_all(&mut self, ids: Vec<i64>, text: SharedString, cx: &mut Context<Self>) {
        // Else the list opens the row that takes its place, and marks it read.
        if self.selected.is_some_and(|id| ids.contains(&id)) {
            self.clear_selection(cx);
        }
        self.apply(ActionKind::Archive, ids, Some(text), cx);
    }

    /// Create a label in the thread's account (in Gmail too), then put the
    /// thread in it.
    pub fn create_label(&mut self, thread_id: i64, account_id: i64, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.create_label(account_id, name.clone()).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(label_key) => {
                    let text = format!("Added label {}", name.trim()).into();
                    this.apply(ActionKind::AddLabel { label_key }, vec![thread_id], Some(text), cx)
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Create label failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    pub fn rename_label(&mut self, account_id: i64, label_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let done = format!("Renamed label to {}", name.trim());
        let change = async move { engine.rename_label(account_id, label_key, name).await };
        self.change_label(change, done, "Rename label", cx);
    }

    /// Hide a label from the sidebar (and Gmail's label list), or show it.
    pub fn set_label_hidden(&mut self, account_id: i64, label_key: String, name: String, hidden: bool, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let done = if hidden {
            format!("Hid label {name}. Go to label (g l) still opens it")
        } else {
            format!("Label {name} is in the sidebar again")
        };
        let change = async move { engine.set_label_hidden(account_id, label_key, hidden).await };
        self.change_label(change, done, if hidden { "Hide label" } else { "Show label" }, cx);
    }

    /// Count the threads of a label, then ask.
    pub fn confirm_delete_label(&mut self, account_id: i64, label_key: String, name: String, cx: &mut Context<Self>) {
        let key = label_key.clone();
        let task = self.db.read(cx, move |c| {
            c.query_row("SELECT count(*) FROM thread_labels WHERE label_key = ?1", [&key], |r| {
                r.get::<_, i64>(0)
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) if this.overlay_open() => {}
                Ok(n) => {
                    let threads = n as usize;
                    this.push_overlay(Overlay::LabelDeleteConfirm { account_id, label_key, name, threads }, cx)
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Delete label failed. {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Delete a label the user confirmed, in Gmail too. No mail is deleted.
    pub fn delete_label(&mut self, account_id: i64, label_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let change = async move { engine.delete_label(account_id, label_key).await };
        self.change_label(change, format!("Deleted label {name}. The mail stays"), "Delete label", cx);
    }

    /// Put a thread in a project (creating `Projects/<name>` in its account if
    /// needed, offline too), or remove it from its project (`None`).
    /// Adding offers "Always for this sender" in the toast, unless the
    /// sender's rule already names this project.
    pub fn set_project(&mut self, thread_id: i64, name: Option<String>, cx: &mut Context<Self>) {
        let Some(project) = name.map(|n| n.trim().to_owned()) else {
            let text = "Removed from project".into();
            self.apply(ActionKind::SetProject { name: None }, vec![thread_id], Some(text), cx);
            return;
        };
        let p = project.clone();
        let sender = self.db.read(cx, move |c| {
            let Some(email) = read::thread_sender(c, thread_id)?.map(|s| s.email) else {
                return Ok(None);
            };
            let same = rules::rule_for(c, &email)?.is_some_and(|r| project_key(&r) == project_key(&p));
            Ok((!same).then_some(email))
        });
        let engine = self.engine.clone();
        let req = ActionRequest {
            thread_ids: vec![thread_id],
            kind: ActionKind::SetProject { name: Some(project.clone()) },
        };
        let applied = cx.background_spawn(async move { engine.apply_action(req) });
        cx.spawn(async move |this, cx| {
            let (result, sender) = (applied.await, sender.await);
            let offer = match sender {
                Ok(email) => email.map(|pattern| RuleOffer { pattern, project: project.clone() }),
                Err(e) => {
                    eprintln!("tidemail: reading the sender failed: {e}");
                    None
                }
            };
            let _ = this.update(cx, |_, cx| match result {
                Ok(ticket) => cx.emit(StateEvent::ActionDone {
                    text: format!("Added to project {project}").into(),
                    action_ids: ticket.action_ids,
                    offer,
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Added to project {project} failed. {}", format::user_error(&e))
                        .into(),
                }),
            });
        })
        .detach();
    }

    /// "Always for this sender" (or domain): count the stored threads in no
    /// project that the rule adds, and ask when there are any.
    pub fn offer_rule(&mut self, pattern: String, project: String, cx: &mut Context<Self>) {
        let p = pattern.clone();
        let task = self.db.read(cx, move |c| rules::stored_threads(c, &p));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(threads) if threads.is_empty() => this.save_rule(pattern, project, threads, cx),
                Ok(_) if this.overlay_open() => {}
                Ok(threads) => {
                    this.push_overlay(Overlay::RuleConfirm { pattern, project, threads }, cx)
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Reading the sender's mail failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Save a confirmed rule and put `threads` (stored mail of the sender) in
    /// the project, with undo for the threads.
    pub fn save_rule(
        &mut self,
        pattern: String,
        project: String,
        thread_ids: Vec<i64>,
        cx: &mut Context<Self>,
    ) {
        let (p, name) = (pattern.clone(), project.clone());
        let task = self.db.read(cx, move |c| rules::set_rule(c, &p, Some(&name)));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let done = format!("New mail from {} goes to {project}", rule_who(&pattern));
                match result {
                    Err(e) => cx.emit(StateEvent::ActionFailed {
                        text: format!("Saving the rule failed: {e}").into(),
                    }),
                    Ok(_) if thread_ids.is_empty() => cx.emit(StateEvent::Notice { text: done.into() }),
                    Ok(_) => {
                        let text = format!("{done}. Added {}", threads(thread_ids.len()));
                        let kind = ActionKind::SetProject { name: Some(project) };
                        this.apply(kind, thread_ids, Some(text.into()), cx)
                    }
                }
            });
        })
        .detach();
    }

    /// Remove the rule for a sender or domain. Threads stay in the project.
    pub fn stop_rule(&mut self, pattern: String, cx: &mut Context<Self>) {
        let p = pattern.clone();
        let task = self.db.read(cx, move |c| rules::set_rule(c, &p, None));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(project) => cx.emit(StateEvent::Notice {
                    text: format!(
                        "New mail from {} no longer goes to {}",
                        rule_who(&pattern),
                        project.unwrap_or_default()
                    )
                    .into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Removing the rule failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// × on a suggestion: no more project suggestions for this sender.
    pub fn suggest_off(&mut self, email: String, cx: &mut Context<Self>) {
        let task = self.db.read(cx, move |c| rules::suggest_off(c, &email));
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(StateEvent::ActionFailed {
                        text: format!("Saving the choice failed: {e}").into(),
                    })
                });
            }
        })
        .detach();
    }

    /// Open the rule picker for the sender of a thread.
    pub fn pick_rule(&mut self, thread_id: i64, cx: &mut Context<Self>) {
        let task = self.db.read(cx, move |c| {
            let Some(email) = read::thread_sender(c, thread_id)?.map(|s| s.email) else {
                return Ok(None);
            };
            let project: Option<String> =
                c.query_row("SELECT project FROM threads WHERE id = ?1", [thread_id], |r| r.get(0))?;
            let active = rules::active_projects(c)?;
            let domain = own_domain(&email).map(str::to_owned);
            let domain_rule = match &domain {
                Some(d) => rules::rule_for(c, d)?,
                None => None,
            };
            Ok(Some(RuleInfo {
                sender_rule: rules::rule_for(c, &email)?,
                project: project.and_then(|p| active.get(&project_key(&p)).cloned()),
                email,
                domain,
                domain_rule,
            }))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(_)) if this.overlay_open() => {}
                Ok(Some(info)) => this.push_overlay(Overlay::RulePicker(info), cx),
                Ok(None) => cx.emit(StateEvent::Notice {
                    text: "No received mail in this thread".into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Reading the sender failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Turn a regular label into a project by renaming it to `Projects/<name>`.
    pub fn make_label_project(
        &mut self,
        account_id: i64,
        label_key: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let old_key = label_key.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.make_label_project(account_id, label_key).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(new_key) => {
                    // Drop any stale in-flight reload before switching view.
                    this.labels_reload = None;
                    this.reload_accounts(cx);
                    if this.nav.view.label_key == old_key {
                        this.navigate(
                            Nav {
                                view: View {
                                    label_key: new_key,
                                    account_id: None,
                                },
                                title: name.clone().into(),
                            },
                            cx,
                        );
                    }
                    cx.emit(StateEvent::Notice {
                        text: format!("Made {name} a project").into(),
                    });
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Make project failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Rename a project across every account that has it.
    pub fn rename_project(&mut self, old_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let trimmed = name.trim().to_owned();
        let prev_key = old_key.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.rename_project(old_key, name).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(new_key) => {
                    // Drop any stale in-flight reload before switching view.
                    this.labels_reload = None;
                    this.reload_accounts(cx);
                    if this.nav.view.label_key == prev_key {
                        let account_id = this.nav.view.account_id;
                        this.navigate(
                            Nav {
                                view: View {
                                    label_key: new_key,
                                    account_id,
                                },
                                title: trimmed.clone().into(),
                            },
                            cx,
                        );
                    }
                    cx.emit(StateEvent::Notice {
                        text: format!("Renamed project to {trimmed}").into(),
                    });
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Rename project failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// End a project (hide from navigation and pickers, threads keep label) or reopen it.
    pub fn set_project_ended(
        &mut self,
        project_key: String,
        name: String,
        ended: bool,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let done = if ended {
            format!("Ended project {name}. Ctrl+K opens it again")
        } else {
            format!("Reopened project {name}")
        };
        let change = async move { engine.set_project_ended(project_key, ended).await };
        self.change_label(
            change,
            done,
            if ended { "End project" } else { "Reopen project" },
            cx,
        );
    }

    /// Count the threads of a project across all accounts, then ask.
    pub fn confirm_delete_project(&mut self, project_key: String, name: String, cx: &mut Context<Self>) {
        let key = project_key.clone();
        let task = self.db.read(cx, move |c| {
            c.query_row("SELECT count(*) FROM thread_labels WHERE label_key = ?1", [&key], |r| {
                r.get::<_, i64>(0)
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) if this.overlay_open() => {}
                Ok(n) => {
                    let threads = n as usize;
                    this.push_overlay(
                        Overlay::ProjectDeleteConfirm {
                            project_key,
                            name,
                            threads,
                        },
                        cx,
                    )
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Delete project failed. {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Delete a project the user confirmed, across every account. No mail is deleted.
    pub fn delete_project(&mut self, project_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let change = async move { engine.delete_project(project_key).await };
        self.change_label(
            change,
            format!("Deleted project {name}. The mail stays"),
            "Delete project",
            cx,
        );
    }

    /// Run a label change; a notice when it is done, the error when not.
    /// The engine's `data_changed` reloads the labels.
    fn change_label(
        &mut self,
        change: impl std::future::Future<Output = tidemail_sync::Result<()>> + 'static,
        done: String,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = change.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(()) => cx.emit(StateEvent::Notice { text: done.into() }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("{what} failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    pub fn undo(&mut self, action_ids: Vec<i64>, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { engine.undo_action(&action_ids) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(StateEvent::ActionFailed {
                        text: format!("Undo failed. {}", format::user_error(&e)).into(),
                    })
                });
            }
        })
        .detach();
    }

    /// Compose opened (`Some`; with a thread when it is inline under it) or
    /// closed (`None`).
    pub fn set_composing(&mut self, open: Option<Option<i64>>, cx: &mut Context<Self>) {
        let (on, thread) = (open.is_some(), open.flatten());
        if self.composing != on || self.compose_thread != thread {
            self.composing = on;
            self.compose_thread = thread;
            cx.emit(StateEvent::ComposeChanged);
        }
    }

    /// Select a thread by id and show the reader (inline reply).
    pub fn show_thread(&mut self, thread_id: i64, cx: &mut Context<Self>) {
        if self.selected != Some(thread_id) {
            self.selected = Some(thread_id);
            cx.emit(StateEvent::SelectionChanged);
        }
        if !self.reading {
            self.reading = true;
            cx.emit(StateEvent::ReadingChanged);
        }
    }

    /// Reply, reply all or forward the last message of a thread: compose
    /// opens filled in (`ReopenCompose`) once the original is loaded.
    pub fn reply(&mut self, thread_id: i64, kind: ReplyKind, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { engine.reply_source(thread_id).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(src) => {
                    let date = format::quote_date(src.date_ms);
                    cx.emit(StateEvent::ReopenCompose(Box::new(tidemail_sync::reply_mail(&src, kind, &date))))
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Cannot reply. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Account a new message is sent from: the one of the current view, else
    /// the first; signed-in accounts only.
    pub fn compose_account(&self) -> Option<i64> {
        self.nav
            .view
            .account_id
            .filter(|id| self.account(*id).is_some_and(|a| !a.signed_out))
            .or_else(|| self.accounts.iter().find(|a| !a.signed_out).map(|a| a.id))
    }

    /// The first download of this account (`None`: of every account) is done.
    /// A signed-out account does not download.
    pub fn first_sync_done(&self, account_id: Option<i64>) -> bool {
        self.status
            .accounts
            .iter()
            .filter(|a| account_id.is_none_or(|id| id == a.account_id))
            .filter(|a| !self.account(a.account_id).is_some_and(|a| a.signed_out))
            .all(|a| a.last_sync_at.is_some() && a.backfill.as_ref().is_none_or(|b| b.older))
    }

    /// Queue a message (sent after the 10 s undo window). On failure the
    /// message comes back in compose.
    pub fn send(&mut self, mail: OutgoingMail, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let task = cx.background_spawn({
            let mail = mail.clone();
            async move { engine.queue_send(mail) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(ticket) => cx.emit(StateEvent::SendQueued {
                    outbox_id: ticket.outbox_id,
                }),
                Err(e) => {
                    cx.emit(StateEvent::ActionFailed {
                        text: format!("Not sent. {}", format::user_error(&e)).into(),
                    });
                    cx.emit(StateEvent::ReopenCompose(Box::new(mail)));
                }
            });
        })
        .detach();
    }

    /// Count what sign-out deletes, then ask (ADR 0004).
    pub fn confirm_sign_out(&mut self, account_id: i64, email: String, cx: &mut Context<Self>) {
        let task = self.db.read(cx, move |c| read::sign_out_losses(c, account_id));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok((drafts, unsent, files)) => this.push_overlay(
                    Overlay::SignOutConfirm { account_id, email, drafts, unsent, files },
                    cx,
                ),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Sign-out failed. {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Take a queued message back (Undo send, or Edit after a failure) and
    /// open it in compose.
    pub fn take_back_send(&mut self, outbox_id: i64, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { engine.cancel_send(outbox_id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(Some(mail)) => cx.emit(StateEvent::ReopenCompose(Box::new(mail))),
                Ok(None) => cx.emit(StateEvent::Notice {
                    text: "Too late to undo: the message is on its way".into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Undo failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Run a draft write on the background executor; errors become a toast.
    fn draft_write(
        &self,
        what: &'static str,
        cx: &mut Context<Self>,
        write: impl FnOnce(&Engine) -> tidemail_sync::Result<()> + Send + 'static,
    ) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { write(&engine) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(StateEvent::ActionFailed {
                        text: format!("{what} failed. {}", format::user_error(&e)).into(),
                    })
                });
            }
        })
        .detach();
    }

    /// Set an account's signature (here at once, in the database after).
    pub fn set_signature(&mut self, account_id: i64, signature: String, cx: &mut Context<Self>) {
        match self.accounts.iter_mut().find(|a| a.id == account_id) {
            Some(a) if a.signature != signature => a.signature = signature.clone(),
            _ => return,
        }
        self.draft_write("Saving the signature", cx, move |e| {
            e.set_signature(account_id, &signature)
        });
    }

    /// Save compose's fields as its draft (`mail.draft_key`, `draft_rev`).
    pub fn save_draft(&mut self, mail: OutgoingMail, cx: &mut Context<Self>) {
        self.draft_write("Saving the draft", cx, move |e| e.save_draft(&mail));
    }

    /// Delete a draft at once (compose emptied and closed).
    pub fn delete_draft(&mut self, key: String, cx: &mut Context<Self>) {
        self.draft_write("Deleting the draft", cx, move |e| e.delete_draft(&key));
    }

    /// Discard a draft with an undo toast; `reopen` puts it back in compose
    /// on undo (it was discarded from compose).
    pub fn discard_draft(&mut self, mail: OutgoingMail, reopen: bool, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let key = mail.draft_key.clone();
        let task = cx.background_spawn(async move { engine.discard_draft(&mail) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(()) => cx.emit(StateEvent::DraftDiscarded { key, reopen }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Discard failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Undo a discard.
    pub fn restore_draft(&mut self, key: String, reopen: bool, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { engine.restore_draft(&key) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(Some(mail)) if reopen => cx.emit(StateEvent::ReopenCompose(Box::new(mail))),
                Ok(Some(_)) => {}
                Ok(None) => cx.emit(StateEvent::Notice {
                    text: "Too late to undo: the draft is deleted".into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Undo failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Open a draft (Drafts view, "Draft" block) in compose.
    pub fn open_draft(&mut self, draft_id: i64, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { engine.open_draft(draft_id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(Some(mail)) => cx.emit(StateEvent::ReopenCompose(Box::new(mail))),
                Ok(None) => {}
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Cannot open the draft. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Fetch missing bodies of these threads (the next N in the list) in the background.
    pub fn prefetch(&self, thread_ids: Vec<i64>, cx: &App) {
        if thread_ids.is_empty() {
            return;
        }
        let engine = self.engine.clone();
        self.db
            .read(cx, move |conn| {
                let mut st = conn.prepare_cached(
                    "SELECT id FROM messages WHERE thread_id = ?1 AND body_state != 1",
                )?;
                let mut ids = Vec::new();
                for t in thread_ids {
                    for id in st.query_map([t], |r| r.get(0))? {
                        ids.push(id?);
                    }
                }
                engine.prefetch_bodies(&ids);
                Ok(())
            })
            .detach();
    }

    pub fn overlay_open(&self) -> bool {
        !self.overlays.is_empty()
    }

    pub fn top_overlay(&self) -> Option<&Overlay> {
        self.overlays.last()
    }

    /// Check for mail now (F5, Ctrl+K, Sync details).
    pub fn sync_now(&self, cx: &App) {
        let engine = self.engine.clone();
        cx.background_spawn(async move { engine.sync_now() }).detach();
    }

    pub fn push_overlay(&mut self, overlay: Overlay, cx: &mut Context<Self>) {
        self.overlays.push(overlay);
        cx.emit(StateEvent::OverlaysChanged);
    }

    pub fn close_overlay(&mut self, overlay: &Overlay, cx: &mut Context<Self>) {
        let before = self.overlays.len();
        self.overlays.retain(|o| o != overlay);
        if self.overlays.len() != before {
            cx.emit(StateEvent::OverlaysChanged);
        }
    }

    pub fn set_theme(&mut self, theme: ThemePref, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = theme;
        crate::theme::apply(&self.settings, window, cx);
        self.save_settings(cx);
    }

    /// Switch layout (and the palette, with "Preset colours") live.
    pub fn set_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.preset != preset {
            self.settings.preset = preset;
            crate::theme::apply(&self.settings, window, cx);
            self.save_settings(cx);
        }
    }

    /// Text size in percent, from `TEXT_SIZES`.
    pub fn set_text_size(&mut self, percent: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.text_size != percent {
            self.settings.text_size = percent;
            crate::theme::apply(&self.settings, window, cx);
            self.save_settings(cx);
            window.refresh();
        }
    }

    /// Replace the settings (the Appearance overlay: unsaved while it
    /// previews, saved on Done). The caller has applied the theme already.
    pub fn set_settings(&mut self, settings: Settings, save: bool, cx: &mut Context<Self>) {
        self.settings = settings;
        if save {
            self.save_settings(cx);
        } else {
            cx.emit(StateEvent::SettingsChanged);
        }
    }

    /// "Spell check language…": the open compose uses it, and it is the
    /// default from now on.
    pub fn set_spell_language(&mut self, tag: String, cx: &mut Context<Self>) {
        self.settings.spell_language = Some(tag.clone());
        self.spell_language = Some(tag.clone());
        self.save_settings(cx);
        cx.emit(StateEvent::SpellLanguage(tag));
    }

    pub fn set_notifications(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.notifications = on;
        self.write_settings(cx);
    }

    pub fn set_prefetch(&mut self, n: u32, cx: &mut Context<Self>) {
        self.settings.prefetch = n;
        self.save_settings(cx);
    }

    /// Collapse or expand a Tide sidebar section. Only the shell redraws.
    pub fn toggle_section(&mut self, section: Section, cx: &mut Context<Self>) {
        let collapsed = match section {
            Section::Accounts => &mut self.settings.accounts_collapsed,
            Section::Projects => &mut self.settings.projects_collapsed,
            Section::Labels => &mut self.settings.labels_collapsed,
        };
        *collapsed = !*collapsed;
        self.write_settings(cx);
        cx.emit(StateEvent::SidebarChanged);
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        self.write_settings(cx);
        cx.emit(StateEvent::SettingsChanged);
    }

    /// Write `settings.json` in the background, after the write before it, so
    /// that fast changes cannot leave an older version; no event.
    fn write_settings(&mut self, cx: &mut Context<Self>) {
        let (settings, path) = (self.settings.clone(), self.settings_path.clone());
        let before = std::mem::replace(&mut self.settings_write, Task::ready(()));
        self.settings_write = cx.background_spawn(async move {
            before.await;
            if let Err(e) = settings.save(&path) {
                eprintln!("tidemail: saving settings failed: {e}");
            }
        });
    }

    pub fn on_data_changed(
        &mut self,
        thread_ids: Vec<i64>,
        label_keys: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        cx.emit(StateEvent::DataChanged {
            thread_ids,
            label_keys,
        });
        // Bursts during backfill: reload accounts, labels and unread counts once per burst.
        if self.labels_reload.is_none() {
            let db = self.db.clone();
            self.labels_reload = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let loaded = cx
                    .background_spawn(async move {
                        db.with(|c| {
                            Ok((
                                read::list_accounts(c)?,
                                read::list_labels(c, None)?,
                                read::unread_counts(c)?,
                            ))
                        })
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.labels_reload = None;
                    if let Ok((accounts, labels, unread)) = loaded {
                        this.accounts = accounts;
                        this.labels = labels;
                        this.unread = unread;
                        cx.emit(StateEvent::AccountsChanged);
                        this.follow_label_list(cx);
                    }
                });
            }));
        }
    }

    /// Browser sign-in for a new Gmail account; its backfill starts after.
    pub fn add_account(&mut self, cx: &mut Context<Self>) {
        cx.emit(StateEvent::Notice {
            text: "Sign in to Google in your browser…".into(),
        });
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.add_account().await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(account) => {
                    cx.emit(StateEvent::Notice {
                        text: format!(
                            "Added {}. Tidemail downloads the last 6 months of mail. \
                             This can take a while for a big mailbox. It runs while \
                             Tidemail is open or in the tray, and needs internet. For \
                             older mail, open Accounts and sync (Ctrl+K).",
                            account.email
                        )
                        .into(),
                    });
                    this.reload_accounts(cx);
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Sign-in failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Delete the stored sign-in token, revoke it and stop sync. `keep_mail`: the
    /// account stays, read-only, with its mail and drafts; else the account,
    /// its local mail and its downloaded attachments go too.
    pub fn sign_out(&mut self, account_id: i64, keep_mail: bool, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.sign_out(account_id, keep_mail).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(revoked) => {
                    let mut text = if keep_mail {
                        "Signed out. The mail stays on this PC".to_owned()
                    } else {
                        "Signed out. The mail is deleted from this PC".to_owned()
                    };
                    if !revoked {
                        text += ". Google may still list Tidemail: remove it at \
                                 myaccount.google.com/connections";
                    }
                    cx.emit(StateEvent::Notice { text: text.into() });
                    this.reload_accounts(cx);
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Sign-out failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Reload accounts, labels and unread counts now (no sync event follows).
    fn reload_accounts(&mut self, cx: &mut Context<Self>) {
        self.on_data_changed(Vec::new(), Vec::new(), cx);
    }

    pub fn on_status(&mut self, status: SyncStatus, cx: &mut Context<Self>) {
        self.status_peaks.update(&status);
        self.status = status;
        cx.emit(StateEvent::StatusChanged);
    }
}

/// Short: the toast sits over a list that can be 280 px wide.
fn group_text(pattern: &str, group: Option<InboxGroup>, moved: usize) -> SharedString {
    let to = group.map_or("automatic", InboxGroup::name);
    let moved = match moved {
        0 => String::new(),
        1 => " · 1 thread".into(),
        n => format!(" · {n} threads"),
    };
    format!("{pattern} → {to}{moved}").into()
}

/// An `AppState` on a new, empty database in its own temp folder, with no
/// Gmail provider. For headless UI tests.
#[cfg(test)]
pub fn for_test() -> (AppState, std::path::PathBuf) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tidemail-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let db = dir.join("mail.db");
    let pre = data::preload(db.clone()).expect("test database");
    let (tx, _rx) = crate::events::channel();
    let engine = Engine::start_with(db.clone(), Arc::new(tx), None, Default::default());
    let state = AppState::new(
        pre.db,
        Arc::new(engine),
        pre.accounts,
        pre.labels,
        pre.unread,
        crate::settings::path_for(&db),
        None,
    );
    (state, dir)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::{AppContext, TestAppContext};

    use super::*;

    #[test]
    fn compose_account_skips_signed_out_accounts() {
        let (mut state, _dir) = for_test();
        let account = |id, signed_out| Account {
            id,
            email: format!("{id}@example.com"),
            display_name: None,
            color: "#888888".into(),
            signature: String::new(),
            signed_out,
        };
        state.accounts = vec![account(1, true), account(2, false)];
        assert_eq!(state.compose_account(), Some(2));
        state.nav.view.account_id = Some(1);
        assert_eq!(state.compose_account(), Some(2));
        state.accounts = vec![account(1, true)];
        assert_eq!(state.compose_account(), None);
    }

    #[test]
    fn refused_token_needs_sign_in() {
        let (mut state, _dir) = for_test();
        let account = |id, signed_out| Account {
            id,
            email: format!("{id}@example.com"),
            display_name: None,
            color: "#888888".into(),
            signature: String::new(),
            signed_out,
        };
        let sync = |account_id, state| tidemail_db::types::AccountSync {
            account_id,
            state,
            ..Default::default()
        };
        let (out, refused, fine) = (account(1, true), account(2, false), account(3, false));
        state.status.accounts = vec![
            sync(2, AccountSyncState::AuthError),
            sync(3, AccountSyncState::Idle),
        ];
        assert!(state.needs_sign_in(&out));
        assert!(state.needs_sign_in(&refused));
        assert!(!state.needs_sign_in(&fine));
    }

    /// Fast steps (Ctrl+= three times): the file ends with the last one.
    #[gpui_kit::test(iterations = 20)]
    fn settings_are_saved_in_order(cx: &mut TestAppContext) {
        let (state, _dir) = for_test();
        let path = state.settings_path.clone();
        let state = cx.new(|_| state);
        for n in [110, 125, 150] {
            state.update(cx, |s, cx| {
                s.settings.text_size = n;
                s.save_settings(cx);
            });
        }
        cx.run_until_parked();
        assert_eq!(Settings::load(&path).text_size, 150);
    }

    #[test]
    fn first_sync_is_done_per_account() {
        let (mut state, _dir) = for_test();
        let sync = |account_id, last_sync_at, backfill: Option<bool>| tidemail_db::types::AccountSync {
            account_id,
            last_sync_at,
            backfill: backfill.map(|older| tidemail_db::types::Backfill { percent: 1, older }),
            ..Default::default()
        };
        state.status.accounts = vec![
            sync(1, Some(1), None),
            sync(2, Some(1), Some(true)),
            sync(3, Some(1), Some(false)),
        ];
        assert!(state.first_sync_done(Some(1)));
        // Older mail on request: the first download was done before.
        assert!(state.first_sync_done(Some(2)));
        assert!(!state.first_sync_done(Some(3)));
        assert!(!state.first_sync_done(None));
    }

    #[gpui_kit::test]
    fn archive_all_offers_old_and_all_unstarred_threads(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (state, _dir) = for_test();
        let now = tidemail_db::now_ms();
        let day = 86_400_000;
        state
            .db
            .with(|c| {
                c.execute(
                    "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'a@x.io', '#1', 0)",
                    [],
                )?;
                for (id, age, starred) in [(1, 1, false), (2, 29, false), (3, 31, false), (4, 90, true)] {
                    c.execute(
                        "INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, \
                         participants, message_count, unread_count, has_attachment, is_starred) \
                         VALUES (?1, 1, ?1, ?2, '', '', '', 1, 0, 0, ?3)",
                        (id, now - age * day, starred),
                    )?;
                    c.execute(
                        "INSERT INTO thread_labels (label_key, last_date, thread_id, account_id) \
                         VALUES ('INBOX/main', ?2, ?1, 1)",
                        (id, now - age * day),
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let state = cx.new(|_| state);
        let ask = |cx: &mut TestAppContext| {
            state.update(cx, |s, cx| s.confirm_archive_all(cx));
            cx.run_until_parked();
            state.read_with(cx, |s, _| s.top_overlay().cloned())
        };
        state.update(cx, |s, _| s.searching = true);
        assert_eq!(ask(cx), None);
        state.update(cx, |s, _| s.searching = false);
        let title = "Archive in Main?".to_string();
        let want = Overlay::ArchiveConfirm { title, starred: true, old: vec![3], all: vec![1, 2, 3] };
        assert_eq!(ask(cx), Some(want.clone()));
        // Nothing in this group: no question.
        state.update(cx, |s, cx| {
            s.close_overlay(&want, cx);
            s.go_group(InboxGroup::Bulk, cx)
        });
        assert_eq!(ask(cx), None);
    }

    #[gpui_kit::test]
    fn collapse_saves_without_settings_changed(cx: &mut TestAppContext) {
        let (state, dir) = for_test();
        let path = crate::settings::path_for(&dir.join("mail.db"));
        let state = cx.new(|_| state);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        let _sub = cx.update(|cx| {
            cx.subscribe(&state, move |_, e: &StateEvent, _| {
                log.borrow_mut().push(matches!(e, StateEvent::SettingsChanged))
            })
        });
        state.update(cx, |s, cx| s.toggle_section(Section::Labels, cx));
        cx.run_until_parked();
        assert_eq!(*seen.borrow(), [false]);
        let saved = crate::settings::Settings::load(&path);
        assert!(saved.labels_collapsed);
        assert!(!saved.accounts_collapsed);
        state.update(cx, |s, cx| s.toggle_section(Section::Labels, cx));
        cx.run_until_parked();
        assert!(!crate::settings::Settings::load(&path).labels_collapsed);
    }
}
