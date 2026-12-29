//! Types shared by the UI, sync engine and search.
//!
//! Ids are SQLite rowids (`i64`). Timestamps are ms.

use std::ops::Range;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub display_name: Option<String>,
    pub color: String,
    /// Added under new messages, replies and forwards (Markdown subset).
    #[serde(default)]
    pub signature: String,
    /// Signed out with "keep mail on this PC": readable, no token, no sync.
    #[serde(default)]
    pub signed_out: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Label {
    pub id: i64,
    pub account_id: i64,
    pub gmail_id: String,
    /// System labels share a key across accounts ("INBOX"); user labels are
    /// `u:<account_id>:<gmail_id>`.
    pub label_key: String,
    pub name: String,
    pub is_system: bool,
    pub color: Option<String>,
    /// Hidden in Gmail's label list: not in the sidebar.
    pub hidden: bool,
}

/// Gmail label name prefix of a project (`Projects/<name>`, ADR 0005).
pub const PROJECT_LABEL_PREFIX: &str = "Projects/";

/// `thread_labels` key prefix of a project (`p:<lowercase name>`), shared across accounts.
pub const PROJECT_KEY_PREFIX: &str = "p:";

/// `labels.gmail_id` prefix of a project label created offline, before Gmail assigns its id.
pub const LOCAL_LABEL_PREFIX: &str = "local-";

/// Project name of a Gmail label name (`"Projects/House"` -> `Some("House")`).
/// Matches the prefix case-insensitively; empty names return `None`.
pub fn project_name(label_name: &str) -> Option<&str> {
    let prefix = label_name.get(..PROJECT_LABEL_PREFIX.len())?;
    if !prefix.eq_ignore_ascii_case(PROJECT_LABEL_PREFIX) {
        return None;
    }
    let rest = label_name[PROJECT_LABEL_PREFIX.len()..].trim();
    (!rest.is_empty()).then_some(rest)
}

/// Gmail label name of a project (`"House"` -> `"Projects/House"`).
pub fn project_label_name(name: &str) -> String {
    format!("{PROJECT_LABEL_PREFIX}{}", name.trim())
}

/// Cross-account `thread_labels` key of a project (`"House"` -> `"p:house"`).
pub fn project_key(name: &str) -> String {
    format!("{PROJECT_KEY_PREFIX}{}", name.trim().to_lowercase())
}

/// Whether `key` is a project view key (`p:<lowercase name>`).
pub fn is_project_key(key: &str) -> bool {
    key.starts_with(PROJECT_KEY_PREFIX)
}

/// Whether `gmail_id` is a local placeholder for an offline-created label.
pub fn is_local_label(gmail_id: &str) -> bool {
    gmail_id.starts_with(LOCAL_LABEL_PREFIX)
}

impl Label {
    /// Project name when this is a user label under `Projects/`.
    pub fn project_name(&self) -> Option<&str> {
        (!self.is_system).then(|| project_name(&self.name)).flatten()
    }

    /// Cross-account `thread_labels` key when this is a project label.
    pub fn project_key(&self) -> Option<String> {
        self.project_name().map(project_key)
    }
}

/// Unread threads of one account under one label (`read::unread_counts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadCount {
    pub account_id: i64,
    pub label_key: String,
    pub count: i64,
}

/// A group of inbox threads (a tab of the inbox), best first (ADR 0005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum InboxGroup {
    Main,
    Updates,
    /// Gmail's Promotions, Social and Forums.
    Bulk,
}

/// Key in `thread_labels` of received mail that is not in the inbox, Trash or
/// Spam. It has no row in `labels`.
pub const ARCHIVE_KEY: &str = "ARCHIVE";

impl InboxGroup {
    pub const ALL: [Self; 3] = [Self::Main, Self::Updates, Self::Bulk];

    /// Key in `thread_labels`, beside `INBOX`. It has no row in `labels`.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Main => "INBOX/main",
            Self::Updates => "INBOX/updates",
            Self::Bulk => "INBOX/bulk",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.key() == key)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Main => "Main",
            Self::Updates => "Updates",
            Self::Bulk => "Bulk",
        }
    }

    pub fn from_db(v: i64) -> Self {
        match v {
            0 => Self::Main,
            1 => Self::Updates,
            _ => Self::Bulk,
        }
    }

    pub fn to_db(self) -> i64 {
        self as i64
    }
}

/// Who a thread's group can be chosen for, and the choices in force
/// (`read::thread_sender`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadSender {
    /// Sender of the newest received message.
    pub email: String,
    pub sender_choice: Option<InboxGroup>,
    pub domain_choice: Option<InboxGroup>,
}

impl ThreadSender {
    /// Pattern of the domain choice ("@x.io").
    pub fn domain(&self) -> &str {
        domain_pattern(&self.email)
    }
}

/// "@x.io" of "ann@x.io"; "" without an "@".
pub fn domain_pattern(email: &str) -> &str {
    email.rfind('@').map_or("", |i| &email[i..])
}

/// Mail providers: a choice for all of one makes no sense.
const PUBLIC_DOMAINS: &[&str] = &[
    "@gmail.com", "@googlemail.com", "@outlook.com", "@hotmail.com", "@live.com", "@yahoo.com",
    "@icloud.com", "@gmx.de", "@gmx.net", "@web.de", "@proton.me", "@protonmail.com",
];

/// The domain pattern ("@x.io") of `email` when a choice for the whole domain
/// makes sense: not empty and not a mail provider.
pub fn own_domain(email: &str) -> Option<&str> {
    let d = domain_pattern(email);
    (d.len() > 1 && !PUBLIC_DOMAINS.contains(&d)).then_some(d)
}

/// "Add to <project>?" for a thread (`rules::suggestion`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSuggestion {
    /// The sender; × stops suggestions for this address.
    pub email: String,
    /// Display name of the active project.
    pub project: String,
}

/// A list: a label, either unified (all accounts) or for one account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub label_key: String,
    pub account_id: Option<i64>,
}

/// Keyset paging cursor: the last row of the previous page.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    pub last_date: i64,
    pub thread_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRow {
    pub id: i64,
    pub account_id: i64,
    pub last_date: i64,
    pub subject: String,
    pub snippet: String,
    pub participants: String,
    pub message_count: u32,
    pub unread_count: u32,
    pub has_attachment: bool,
    pub is_starred: bool,
    /// A local draft answers this thread (list "Draft" marker).
    #[serde(default)]
    pub has_draft: bool,
    /// Project name when the thread is in a project (`Projects/<name>`).
    #[serde(default)]
    pub project: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPage {
    pub items: Vec<ThreadRow>,
    /// `None` when this is the last page.
    pub next: Option<Cursor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BodyState {
    Missing,
    Stored,
    Deferred,
}

impl BodyState {
    pub fn from_db(v: i64) -> Self {
        match v {
            1 => Self::Stored,
            2 => Self::Deferred,
            _ => Self::Missing,
        }
    }
    pub fn to_db(self) -> i64 {
        match self {
            Self::Missing => 0,
            Self::Stored => 1,
            Self::Deferred => 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: i64,
    pub message_id: i64,
    pub filename: String,
    pub mime_type: String,
    pub size: u32,
    pub content_id: Option<String>,
    pub is_inline: bool,
    pub local_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageMeta {
    pub id: i64,
    pub from_name: String,
    pub from_email: String,
    pub to_text: String,
    pub subject: String,
    pub snippet: String,
    pub internal_date: i64,
    pub is_unread: bool,
    pub is_starred: bool,
    pub has_attachment: bool,
    pub body_state: BodyState,
    pub attachments: Vec<Attachment>,
    /// Set while the message waits in the send queue (`outbox`).
    #[serde(default)]
    pub send_state: Option<SendState>,
}

/// A message of ours that Gmail has not confirmed yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SendState {
    /// In the undo window or being sent.
    Sending,
    /// The last attempt found no connection (or no sign-in); retried later.
    Queued,
    /// Gave up; Retry in the status area.
    Failed,
}

/// What compose hands to the send queue. Addresses are as typed
/// (`a@b.c, "Name" <d@e.f>`), checked by `tidemail_gmail::compose`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingMail {
    pub account_id: i64,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    /// Plain text: what you wrote (the quote of a reply is in `reply`).
    pub body: String,
    /// Set for reply, reply all and forward.
    #[serde(default)]
    pub reply: Option<ReplyRef>,
    /// The local draft this message is saved as (`drafts.key`); compose
    /// makes one when it opens. Empty: none yet.
    #[serde(default)]
    pub draft_key: String,
    /// Revision of this copy (compose's clock, ms): a draft row is only
    /// overwritten by a newer one. 0 outside save / send / discard.
    #[serde(default)]
    pub draft_rev: i64,
    /// The draft came from Gmail (edited outside Tidemail); its formatting
    /// was simplified to plain text. Compose shows a note.
    #[serde(default)]
    pub simplified: bool,
    /// Files sent with it, copied to the outbox folder (slice 7).
    #[serde(default)]
    pub attachments: Vec<OutgoingAttachment>,
}

/// A file attached in compose. `path` is Tidemail's own copy
/// (`<data>\outbox\<draft key>\<n>\<name>`), so the original can move.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingAttachment {
    pub filename: String,
    pub mime_type: String,
    pub size: i64,
    pub path: String,
}

/// A local draft, for the Drafts view and the "Draft" block of a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftRow {
    pub id: i64,
    pub account_id: i64,
    /// Thread a reply / forward answers.
    pub thread_id: Option<i64>,
    pub to: String,
    pub subject: String,
    pub snippet: String,
    pub updated_at: i64,
    /// Its send failed (it came back from the outbox).
    pub failed: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplyKind {
    #[default]
    Reply,
    ReplyAll,
    Forward,
}

/// Links a reply or forward to the message it answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyRef {
    pub kind: ReplyKind,
    /// Local thread of the original: the sent copy goes into it, and its
    /// Gmail thread id goes to `messages.send`.
    pub thread_id: i64,
    /// Threading headers (empty when the original's Message-ID is unknown).
    pub in_reply_to: String,
    pub references: String,
    /// Quoted original, sent under the body. Compose shows it collapsed
    /// behind "…"; expanding moves it into the body (then this is empty).
    pub quote: String,
    /// A forward: the message forwarded (compose copies its files in when
    /// the form opens).
    #[serde(default)]
    pub source_message: Option<i64>,
}

/// Raw headers of a stored message that `messages` does not keep
/// (`message_headers`, migration 0009). Empty strings when absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageHeaders {
    pub to: String,
    pub cc: String,
    pub reply_to: String,
    pub message_id: String,
    pub references: String,
    pub in_reply_to: String,
}

/// The message a reply or forward starts from: the last message of a thread.
#[derive(Debug, Clone, Default)]
pub struct ReplySource {
    pub account_id: i64,
    /// The account's own address (left out of reply all).
    pub account_email: String,
    pub thread_id: i64,
    /// The message answered (its attachments go with a forward).
    pub message_id: i64,
    pub from_name: String,
    pub from_email: String,
    pub date_ms: i64,
    pub subject: String,
    /// Plain text of the body ('' when it could not be fetched).
    pub body: String,
    pub headers: MessageHeaders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendTicket {
    /// `outbox` row; undo / retry use it.
    pub outbox_id: i64,
    /// Local thread of the sent copy.
    pub thread_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedSend {
    pub id: i64,
    pub subject: String,
    pub error: String,
    /// Gmail may have it: it can be tried again, but not edited.
    pub maybe_sent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDetail {
    pub thread: ThreadRow,
    /// Oldest first.
    pub messages: Vec<MessageMeta>,
    pub label_keys: Vec<String>,
    /// Local drafts answering this thread, oldest first.
    #[serde(default)]
    pub drafts: Vec<DraftRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    pub message_id: i64,
    /// Sanitized at ingest. Never sanitized again at read time.
    pub html: Option<String>,
    pub text: String,
    pub sanitizer_version: u32,
    /// Sender is allowed to load remote images (`sender_prefs`).
    pub load_images: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum ActionKind {
    Archive,
    Unarchive,
    Trash,
    Untrash,
    Star,
    Unstar,
    MarkRead,
    MarkUnread,
    AddLabel {
        label_key: String,
    },
    RemoveLabel {
        label_key: String,
    },
    /// Add `label_key`, remove INBOX, in one `threads.modify`.
    Move {
        label_key: String,
    },
    /// Put the thread in project `name` (replacing any other project label,
    /// creating `Projects/<name>` in the thread's account if needed, offline
    /// too), or remove it from its project (`name: None`).
    SetProject {
        name: Option<String>,
    },
}

/// Applies to whole threads.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRequest {
    pub thread_ids: Vec<i64>,
    pub kind: ActionKind,
}

/// `action_queue` row ids created by one request. Pass to `undo_action`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionTicket {
    pub action_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub thread: ThreadRow,
    /// Best-matching message in the thread.
    pub message_id: i64,
    pub snippet: Snippet,
}

/// The part of a message that matches a search: one line of plain text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub text: String,
    /// Byte ranges of the matches in `text`.
    pub marks: Vec<Range<usize>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountSyncState {
    #[default]
    Idle,
    Syncing,
    Offline,
    AuthError,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSync {
    pub account_id: i64,
    pub state: AccountSyncState,
    pub last_sync_at: Option<i64>,
    /// Oldest mail the backfill lists (epoch ms); `None` = all mail.
    pub sync_from: Option<i64>,
    /// While a backfill runs.
    pub backfill: Option<Backfill>,
    /// Messages whose body still has to download (not the deferred old ones).
    pub bodies_left: u32,
    /// Next poll, or the next try after an error (epoch ms).
    pub next_check_at: Option<i64>,
    /// First sync error since the last good poll (epoch ms).
    pub failing_since: Option<i64>,
    /// Last sync error since the start of the app.
    pub last_error: Option<SyncError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncError {
    pub text: String,
    /// Epoch ms.
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Backfill {
    /// 0..=99.
    pub percent: u8,
    /// Mail older than the default window was asked for in settings (not the
    /// first sync).
    pub older: bool,
}

/// One request of the user (or of a rule) that Gmail does not have yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningAction {
    /// Epoch ms. No two requests share it.
    pub created_at: i64,
    pub kind: ActionKind,
    /// `None`: threads of more than one account.
    pub account_id: Option<i64>,
    /// Threads that are left to do.
    pub threads: u32,
    /// Of the first of them.
    pub subject: String,
    /// End of the undo window, or the next try (epoch ms).
    pub due: i64,
    /// A try failed (offline, or an error that can pass).
    pub retrying: bool,
    /// For `undo_action`, while Gmail has none of the threads.
    pub undo_ids: Vec<i64>,
}

/// A message on its way to Gmail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningSend {
    /// `outbox` row id.
    pub id: i64,
    pub account_id: i64,
    pub subject: String,
    /// Names, else addresses.
    pub to: String,
    /// End of the undo window, or the next try (epoch ms).
    pub due: i64,
    /// A try failed (offline, or an error that can pass).
    pub retrying: bool,
    /// `cancel_send` can take it back.
    pub can_undo: bool,
    /// 0..=99 while it uploads.
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedAction {
    pub id: i64,
    /// Of its request: the failed threads of one request share it.
    pub created_at: i64,
    pub account_id: i64,
    pub thread_id: i64,
    pub subject: String,
    pub kind: ActionKind,
    pub error: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub accounts: Vec<AccountSync>,
    /// No signed-in account has a connection (epoch ms).
    pub offline_since: Option<i64>,
    /// Oldest first.
    pub actions: Vec<RunningAction>,
    pub failed_actions: Vec<FailedAction>,
    /// Next one first.
    pub sends: Vec<RunningSend>,
    pub failed_sends: Vec<FailedSend>,
}
