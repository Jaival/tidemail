//! The seam between the sync engine and Gmail.
//!
//! The engine only talks to these traits. The app crate provides an adapter
//! from `tidemail_gmail` (REST client, OAuth) to them. Tests use `fake.rs`.
//!
//! Contract for implementers:
//! - Retry 429 / 403 `rateLimitExceeded` inside the adapter (quota is 250
//!   units/user/s) and only return `ApiError::RateLimited` when giving up.
//! - Return `ApiError::Offline` for transport errors and when Google gives no
//!   access token for now (nothing was sent then), `ApiError::Auth` for
//!   401 / revoked tokens, `ApiError::HistoryExpired` for 404 on `history.list`,
//!   `ApiError::NotFound` for 404 on `drafts.update` / `drafts.send` and on
//!   the `threads.*` calls.
//! - `drafts_send` returns `ApiError::MaybeSent` when the outcome is unknown: a
//!   transport error after the connection was made, a 5xx, or a success answer
//!   that cannot be read.
//! - `get_messages` takes at most 50 ids (one batch request). Ids that Gmail
//!   reports as 404 are left out of the result; any other per-id failure fails
//!   the whole call.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use async_trait::async_trait;
pub use tidemail_gmail::Upload;

#[derive(Debug, Clone, thiserror::Error)]
pub enum ApiError {
    #[error("offline: {0}")]
    Offline(String),
    /// No clear answer after the request reached the network (timeout, reset,
    /// 5xx): a send may have been accepted. Only `drafts_send` returns it.
    #[error("no clear answer to the send: {0}")]
    MaybeSent(String),
    #[error("authorization failed: {0}")]
    Auth(String),
    /// Sign-in finished without the Gmail permission.
    #[error("no Gmail permission: {0}")]
    NoAccess(String),
    #[error("history expired")]
    HistoryExpired,
    #[error("rate limited")]
    RateLimited,
    /// 404 on a draft (deleted or sent elsewhere) or a thread (deleted).
    #[error("not found")]
    NotFound,
    /// Gmail is not set up (`config.toml` missing or invalid).
    #[error("setup: {0}")]
    Setup(String),
    #[error("{0}")]
    Other(String),
}

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug, Clone)]
pub struct Profile {
    pub email: String,
    /// Current mailbox history id; start point for `list_history`.
    pub history_id: String,
    /// Messages in the mailbox (spam and trash included), if Gmail says.
    pub messages_total: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct MessageRef {
    pub id: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct IdPage {
    /// Newest first.
    pub ids: Vec<MessageRef>,
    pub next_page_token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Headers, labels, snippet, date.
    Metadata,
    /// Metadata plus body parts and attachment descriptors.
    Full,
}

#[derive(Debug, Clone, Default)]
pub struct RemoteAttachment {
    pub part_id: String,
    /// `None` when the part data is inline in the message (small parts).
    pub attachment_id: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub size: u32,
    /// Without angle brackets.
    pub content_id: Option<String>,
    /// Shown in the HTML, not in the attachment list.
    pub is_inline: bool,
    /// Part bytes when Gmail returned them inline.
    pub data: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Default)]
pub struct RemoteBody {
    /// Raw HTML (not sanitized).
    pub html: Option<String>,
    pub text: Option<String>,
    pub attachments: Vec<RemoteAttachment>,
}

#[derive(Debug, Clone, Default)]
pub struct RemoteMessage {
    pub id: String,
    pub thread_id: String,
    /// Gmail label ids, including `UNREAD` and `STARRED`.
    pub label_ids: Vec<String>,
    pub snippet: String,
    pub internal_date_ms: i64,
    /// Raw header values (`"Name" <a@b.c>`).
    pub from: String,
    pub to: String,
    pub cc: String,
    /// Only drafts carry it (`Format::Full`).
    pub bcc: String,
    pub subject: String,
    /// Raw `Reply-To`, `Message-ID`, `References`, `In-Reply-To` (empty when
    /// absent). Replies use them.
    pub reply_to: String,
    pub message_id: String,
    pub references: String,
    pub in_reply_to: String,
    /// Best effort in `Metadata` format (the engine corrects it from `Full`).
    pub has_attachment: bool,
    /// `Some` only for `Format::Full`.
    pub body: Option<RemoteBody>,
}

/// Label ids put on or taken off one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelDelta {
    pub message_id: String,
    pub label_ids: Vec<String>,
    /// Added, else removed.
    pub added: bool,
}

#[derive(Debug, Clone, Default)]
pub struct HistoryPage {
    /// Ids from `messagesAdded`.
    pub added: Vec<String>,
    /// Ids from `messagesDeleted`.
    pub deleted: Vec<String>,
    /// From `labelsAdded` / `labelsRemoved`, oldest first.
    pub label_changed: Vec<LabelDelta>,
    pub next_page_token: Option<String>,
    /// Mailbox history id as of this response.
    pub history_id: String,
}

/// A Gmail draft: its id and its current message.
#[derive(Debug, Clone)]
pub struct RemoteDraft {
    pub id: String,
    pub message: MessageRef,
}

#[derive(Debug, Clone)]
pub struct RemoteLabel {
    pub id: String,
    pub name: String,
    pub is_system: bool,
    pub color: Option<String>,
    /// Hidden from Gmail's label list (`labelHide`).
    pub hidden: bool,
}

#[async_trait]
pub trait GmailApi: Send + Sync {
    async fn get_profile(&self) -> ApiResult<Profile>;
    /// `messages.list`; `label` is a label id filter, `query` a Gmail search
    /// (the sync only sends `after:<epoch seconds>`).
    async fn list_message_ids(
        &self,
        label: Option<&str>,
        query: Option<&str>,
        page_token: Option<&str>,
    ) -> ApiResult<IdPage>;
    async fn get_messages(&self, ids: &[String], format: Format) -> ApiResult<Vec<RemoteMessage>>;
    /// `received` counts the bytes that have arrived, for progress.
    async fn get_attachment(
        &self,
        message_id: &str,
        attachment_id: &str,
        received: &AtomicU64,
    ) -> ApiResult<Vec<u8>>;
    async fn list_history(
        &self,
        start_history_id: &str,
        page_token: Option<&str>,
    ) -> ApiResult<HistoryPage>;
    async fn list_labels(&self) -> ApiResult<Vec<RemoteLabel>>;
    async fn labels_create(&self, name: &str) -> ApiResult<RemoteLabel>;
    /// Only the fields that are `Some` change.
    async fn labels_patch(
        &self,
        id: &str,
        name: Option<&str>,
        hidden: Option<bool>,
    ) -> ApiResult<RemoteLabel>;
    /// The label leaves every message; no mail is deleted. A label that is
    /// already gone counts as deleted.
    async fn labels_delete(&self, id: &str) -> ApiResult<()>;
    async fn threads_modify(
        &self,
        thread_id: &str,
        add_labels: &[String],
        remove_labels: &[String],
    ) -> ApiResult<()>;
    /// The same label change on at most 1,000 messages, in one request. The
    /// docs do not say what Gmail does with ids that do not exist.
    async fn messages_modify(
        &self,
        ids: &[String],
        add_labels: &[String],
        remove_labels: &[String],
    ) -> ApiResult<()>;
    async fn threads_trash(&self, thread_id: &str) -> ApiResult<()>;
    async fn threads_untrash(&self, thread_id: &str) -> ApiResult<()>;
    /// `drafts.list`, every page.
    async fn drafts_list(&self) -> ApiResult<Vec<RemoteDraft>>;
    async fn drafts_create(
        &self,
        raw: &[u8],
        thread_id: Option<&str>,
        upload: &Upload,
    ) -> ApiResult<RemoteDraft>;
    /// `ApiError::NotFound` when the draft is gone.
    async fn drafts_update(
        &self,
        id: &str,
        raw: &[u8],
        thread_id: Option<&str>,
    ) -> ApiResult<RemoteDraft>;
    /// Sends the draft with this content and returns the sent message's ids
    /// (not the draft message's). Gmail removes the draft;
    /// `ApiError::NotFound` when it is gone.
    async fn drafts_send(
        &self,
        id: &str,
        raw: &[u8],
        thread_id: Option<&str>,
        upload: &Upload,
    ) -> ApiResult<MessageRef>;
    /// A draft that is already gone counts as deleted.
    async fn drafts_delete(&self, id: &str) -> ApiResult<()>;
}

#[derive(Debug, Clone)]
pub struct SignedInAccount {
    pub email: String,
    pub display_name: Option<String>,
}

/// Ends Tidemail's access at Google; `false` when Google did not confirm it.
pub type Revoke = Pin<Box<dyn Future<Output = bool> + Send>>;

/// Sign-in and per-account API access, injected into the engine.
#[async_trait]
pub trait GmailProvider: Send + Sync + 'static {
    /// Browser sign-in; stores the refresh token.
    async fn sign_in(&self) -> ApiResult<SignedInAccount>;
    /// API handle for an already signed-in account.
    fn api(&self, email: &str) -> ApiResult<Arc<dyn GmailApi>>;
    /// Forget the stored token now. The returned future then revokes it.
    fn sign_out(&self, email: &str) -> ApiResult<Revoke>;
}
