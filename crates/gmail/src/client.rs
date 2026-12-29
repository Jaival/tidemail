//! Gmail REST client: quota, token refresh and rate-limit backoff in one send loop.

use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use bytes::Bytes;
use serde::de::DeserializeOwned;

use crate::{
    cost, AttachmentBody, Draft, DraftList, Error, HistoryList, Label, LabelList, Message, MessageList, Profile, Quota,
    Thread, TokenSource, Upload,
};

/// HTTP client for Gmail and token calls. Without timeouts a stalled
/// connection blocks the caller (one outbox task) until restart. The read
/// timeout is per read, so big attachment downloads still finish.
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .expect("HTTP client") // same failure `Client::new()` panics on
}

pub(crate) const GOOGLE_API_BASE: &str = "https://gmail.googleapis.com";
/// Headers asked for in `format=metadata`. More headers cost no quota. Reply /
/// threading use the last four.
pub(crate) const METADATA_HEADERS: [&str; 9] = [
    "From",
    "To",
    "Cc",
    "Subject",
    "Date",
    "Reply-To",
    "Message-ID",
    "References",
    "In-Reply-To",
];

/// Raw messages above this go through the upload URI.
pub const UPLOAD_OVER: usize = 4 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageFormat {
    /// Labels, snippet and the headers in `METADATA_HEADERS`.
    Metadata,
    /// Full MIME tree with bodies.
    Full,
}

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Rate-limit retries before `Error::RateLimited`.
    pub max_retries: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 6,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(32),
        }
    }
}

impl RetryPolicy {
    /// Exponential backoff with jitter (50-100 % of the step); `Retry-After` is a floor.
    /// `retry` starts at 1.
    pub fn delay(&self, retry: u32, retry_after: Option<Duration>) -> Duration {
        let step = self
            .base_delay
            .saturating_mul(1 << retry.saturating_sub(1).min(16))
            .min(self.max_delay);
        let jittered = step.mul_f64(rand::random_range(0.5..1.0));
        jittered.max(retry_after.unwrap_or_default())
    }
}

pub(crate) fn is_rate_limit(status: u16, reason: &str) -> bool {
    status == 429
        || (status == 403 && matches!(reason, "rateLimitExceeded" | "userRateLimitExceeded"))
}

/// `(reason, message)` from a Google error body.
fn parse_error_body(body: &str) -> (String, String) {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let e = &v["error"];
    let reason = e["errors"][0]["reason"]
        .as_str()
        .or_else(|| e["status"].as_str())
        .unwrap_or("");
    let message = e["message"]
        .as_str()
        .map_or_else(|| body.to_string(), String::from);
    (reason.to_string(), message)
}

pub(crate) fn api_error(status: u16, body: &str) -> Error {
    let (reason, message) = parse_error_body(body);
    Error::Api {
        status,
        reason,
        message,
    }
}

/// One account's Gmail API access. Create one per account: the quota bucket is per client.
pub struct GmailClient {
    pub(crate) http: reqwest::Client,
    pub(crate) base: String,
    tokens: Arc<TokenSource>,
    pub(crate) quota: Quota,
    retry: RetryPolicy,
    upload_over: usize,
}

impl GmailClient {
    pub fn new(tokens: Arc<TokenSource>) -> Self {
        Self {
            http: http_client(),
            base: GOOGLE_API_BASE.to_string(),
            tokens,
            quota: Quota::default(),
            retry: RetryPolicy::default(),
            upload_over: UPLOAD_OVER,
        }
    }

    /// Host root, no trailing slash (for tests).
    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Size above which raw messages use the upload URI (for tests).
    pub fn with_upload_over(mut self, bytes: usize) -> Self {
        self.upload_over = bytes;
        self
    }

    pub fn with_quota(mut self, quota: Quota) -> Self {
        self.quota = quota;
        self
    }

    /// Send with quota accounting. Retries rate limits with backoff and one 401 with a fresh
    /// token. Any other non-2xx status becomes `Error::Api`.
    pub(crate) async fn send(
        &self,
        units: u32,
        build: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, Error> {
        let mut retries = 0;
        let mut refreshed = false;
        loop {
            self.quota.acquire(units).await;
            let token = self.tokens.access_token().await?;
            let resp = build(&self.http).bearer_auth(token).send().await?;
            let status = resp.status().as_u16();
            if resp.status().is_success() {
                return Ok(resp);
            }
            if status == 401 {
                if refreshed {
                    return Err(Error::AuthExpired);
                }
                refreshed = true;
                self.tokens.invalidate().await;
                continue;
            }
            let retry_after = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            let body = resp.text().await?;
            let err = api_error(status, &body);
            if let Error::Api { reason, .. } = &err {
                if is_rate_limit(status, reason) {
                    retries += 1;
                    self.quota.slow_down().await;
                    if std::env::var_os("TIDEMAIL_SYNC_LOG").is_some() {
                        eprintln!("tidemail-gmail: {status} {reason}, retry {retries}");
                    }
                    if retries > self.retry.max_retries {
                        return Err(Error::RateLimited);
                    }
                    tokio::time::sleep(self.retry.delay(retries, retry_after)).await;
                    continue;
                }
            }
            return Err(err);
        }
    }

    async fn get<T: DeserializeOwned>(
        &self,
        units: u32,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, Error> {
        let url = format!("{}/gmail/v1/users/me/{path}", self.base);
        let resp = self.send(units, |h| h.get(&url).query(query)).await?;
        resp.json().await.map_err(|e| Error::Parse(e.to_string()))
    }

    async fn post<T: DeserializeOwned>(
        &self,
        units: u32,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T, Error> {
        let url = format!("{}/gmail/v1/users/me/{path}", self.base);
        let resp = self.send(units, |h| h.post(&url).json(body)).await?;
        resp.json().await.map_err(|e| Error::Parse(e.to_string()))
    }

    pub async fn profile(&self) -> Result<Profile, Error> {
        self.get(cost::GET_PROFILE, "profile", &[]).await
    }

    pub async fn list_messages(
        &self,
        q: Option<&str>,
        label_ids: &[&str],
        page_token: Option<&str>,
        max_results: Option<u32>,
    ) -> Result<MessageList, Error> {
        // Spam and trash are synced like any other label.
        let mut query = vec![("includeSpamTrash", "true".to_string())];
        query.extend(q.map(|q| ("q", q.to_string())));
        query.extend(label_ids.iter().map(|l| ("labelIds", (*l).to_string())));
        query.extend(page_token.map(|t| ("pageToken", t.to_string())));
        query.extend(max_results.map(|n| ("maxResults", n.to_string())));
        self.get(cost::MESSAGES_LIST, "messages", &query).await
    }

    pub async fn get_message(&self, id: &str, format: MessageFormat) -> Result<Message, Error> {
        let (_, query) = message_get_query(format);
        self.get(message_get_cost(format), &format!("messages/{id}"), &query)
            .await
    }

    /// `received` counts the bytes of the file that have arrived (about: the
    /// answer is base64 in JSON). Gmail may send no `Content-Length`, so the
    /// caller compares it with the size it knows.
    pub async fn get_attachment(
        &self,
        message_id: &str,
        attachment_id: &str,
        received: &AtomicU64,
    ) -> Result<AttachmentBody, Error> {
        let url = format!(
            "{}/gmail/v1/users/me/messages/{message_id}/attachments/{attachment_id}",
            self.base
        );
        let mut resp = self.send(cost::ATTACHMENTS_GET, |h| h.get(&url)).await?;
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            body.extend_from_slice(&chunk);
            received.store(body.len() as u64 * 3 / 4, Ordering::Relaxed);
        }
        serde_json::from_slice(&body).map_err(|e| Error::Parse(e.to_string()))
    }

    /// `Error::HistoryExpired` when Google answers 404 (start id too old).
    pub async fn list_history(
        &self,
        start_history_id: &str,
        page_token: Option<&str>,
    ) -> Result<HistoryList, Error> {
        let mut query = vec![
            ("startHistoryId", start_history_id.to_string()),
            // The most Gmail allows; the default is 100.
            ("maxResults", "500".to_string()),
        ];
        query.extend(page_token.map(|t| ("pageToken", t.to_string())));
        match self.get(cost::HISTORY_LIST, "history", &query).await {
            Err(Error::Api { status: 404, .. }) => Err(Error::HistoryExpired),
            other => other,
        }
    }

    pub async fn list_labels(&self) -> Result<LabelList, Error> {
        self.get(cost::LABELS_LIST, "labels", &[]).await
    }

    /// `labels.create`, shown in Gmail's label and message lists.
    pub async fn create_label(&self, name: &str) -> Result<Label, Error> {
        let body = serde_json::json!({
            "name": name,
            "labelListVisibility": "labelShow",
            "messageListVisibility": "show",
        });
        self.post(cost::LABELS_CREATE, "labels", &body).await
    }

    /// `labels.patch`: only the fields that are `Some` change. `hidden`
    /// sets `labelListVisibility` (`labelHide` or `labelShow`).
    pub async fn patch_label(
        &self,
        id: &str,
        name: Option<&str>,
        hidden: Option<bool>,
    ) -> Result<Label, Error> {
        let mut body = serde_json::json!({});
        if let Some(n) = name {
            body["name"] = n.into();
        }
        if let Some(h) = hidden {
            body["labelListVisibility"] = if h { "labelHide" } else { "labelShow" }.into();
        }
        let url = format!("{}/gmail/v1/users/me/labels/{id}", self.base);
        let resp = self.send(cost::LABELS_PATCH, |h| h.patch(&url).json(&body)).await?;
        resp.json().await.map_err(|e| Error::Parse(e.to_string()))
    }

    /// `labels.delete`: the label leaves every message; no mail is deleted.
    pub async fn delete_label(&self, id: &str) -> Result<(), Error> {
        let url = format!("{}/gmail/v1/users/me/labels/{id}", self.base);
        self.send(cost::LABELS_DELETE, |h| h.delete(&url)).await?;
        Ok(())
    }

    pub async fn modify_thread(
        &self,
        thread_id: &str,
        add_label_ids: &[&str],
        remove_label_ids: &[&str],
    ) -> Result<Thread, Error> {
        let body = serde_json::json!({
            "addLabelIds": add_label_ids,
            "removeLabelIds": remove_label_ids,
        });
        self.post(
            cost::THREADS_MODIFY,
            &format!("threads/{thread_id}/modify"),
            &body,
        )
        .await
    }

    /// `messages.batchModify`: the same label change on up to 1,000 messages.
    pub async fn batch_modify(
        &self,
        ids: &[String],
        add_label_ids: &[String],
        remove_label_ids: &[String],
    ) -> Result<(), Error> {
        let url = format!("{}/gmail/v1/users/me/messages/batchModify", self.base);
        let body = serde_json::json!({
            "ids": ids,
            "addLabelIds": add_label_ids,
            "removeLabelIds": remove_label_ids,
        });
        // The answer is empty.
        self.send(cost::MESSAGES_BATCH_MODIFY, |h| h.post(&url).json(&body)).await?;
        Ok(())
    }

    pub async fn trash_thread(&self, thread_id: &str) -> Result<Thread, Error> {
        self.post(
            cost::THREADS_TRASH,
            &format!("threads/{thread_id}/trash"),
            &serde_json::Value::Null,
        )
        .await
    }

    /// `messages.send` with a raw RFC 822 message. Not retried after a
    /// server error (it may have been sent); 401 and rate limits are retried
    /// because Gmail rejected those requests.
    pub async fn send_message(&self, raw: &[u8], thread_id: Option<&str>) -> Result<Message, Error> {
        self.write_message(cost::MESSAGES_SEND, reqwest::Method::POST, "messages/send", None, raw, thread_id, &Upload::default())
            .await
    }

    pub async fn list_drafts(&self, page_token: Option<&str>) -> Result<DraftList, Error> {
        let query: Vec<_> = page_token.map(|t| ("pageToken", t.to_string())).into_iter().collect();
        self.get(cost::DRAFTS_LIST, "drafts", &query).await
    }

    /// `drafts.create` with a raw RFC 822 message.
    pub async fn create_draft(
        &self,
        raw: &[u8],
        thread_id: Option<&str>,
        upload: &Upload,
    ) -> Result<Draft, Error> {
        self.write_message(cost::DRAFTS_CREATE, reqwest::Method::POST, "drafts", Some(None), raw, thread_id, upload)
            .await
    }

    /// `drafts.update`: replaces the draft's message (Gmail gives it a new id).
    pub async fn update_draft(
        &self,
        id: &str,
        raw: &[u8],
        thread_id: Option<&str>,
    ) -> Result<Draft, Error> {
        let path = format!("drafts/{id}");
        self.write_message(cost::DRAFTS_UPDATE, reqwest::Method::PUT, &path, Some(Some(id)), raw, thread_id, &Upload::default())
            .await
    }

    /// `drafts.send` with the final content. Like `send_message`, not
    /// retried after a server error.
    pub async fn send_draft(
        &self,
        id: &str,
        raw: &[u8],
        thread_id: Option<&str>,
        upload: &Upload,
    ) -> Result<Message, Error> {
        self.write_message(cost::DRAFTS_SEND, reqwest::Method::POST, "drafts/send", Some(Some(id)), raw, thread_id, upload)
            .await
    }

    /// Send a raw message to `path`. `draft`: `None` for a `Message` body,
    /// `Some(id)` for a `Draft` body (`id` set for update / send). Messages
    /// over `upload_over` bytes go through the upload URI as
    /// `multipart/related` (JSON metadata, then the raw `message/rfc822`):
    /// the JSON `raw` path stops near 5 MB (docs/research/gmail-upload-size-limits.md).
    #[allow(clippy::too_many_arguments)]
    async fn write_message<T: DeserializeOwned>(
        &self,
        units: u32,
        method: reqwest::Method,
        path: &str,
        draft: Option<Option<&str>>,
        raw: &[u8],
        thread_id: Option<&str>,
        progress: &Upload,
    ) -> Result<T, Error> {
        use base64::{engine::general_purpose::URL_SAFE, Engine};
        let upload = raw.len() > self.upload_over;
        let mut message = serde_json::json!({});
        if !upload {
            message["raw"] = URL_SAFE.encode(raw).into();
        }
        if let Some(t) = thread_id {
            message["threadId"] = t.into();
        }
        // Fixed key order (`serde_json/preserve_order` may be on in the workspace).
        let meta = match draft {
            None => message,
            Some(None) => serde_json::json!({ "message": message }),
            Some(Some(id)) => serde_json::json!({ "id": id, "message": message }),
        };
        let resp = if upload {
            let url = format!("{}/upload/gmail/v1/users/me/{path}", self.base);
            // `=_` never occurs in JSON here or in our own MIME lines.
            let boundary = "=_tidemail_upload";
            let mut body = format!(
                "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n\
                 --{boundary}\r\nContent-Type: message/rfc822\r\n\r\n"
            )
            .into_bytes();
            body.extend_from_slice(raw);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            let body = Bytes::from(body);
            let kind = format!("multipart/related; boundary=\"{boundary}\"");
            self.send(units, |h| {
                h.request(method.clone(), &url)
                    .query(&[("uploadType", "multipart")])
                    .header(reqwest::header::CONTENT_TYPE, &kind)
                    .body(progress.body(body.clone()))
            })
            .await?
        } else {
            let url = format!("{}/gmail/v1/users/me/{path}", self.base);
            let body = Bytes::from(meta.to_string());
            self.send(units, |h| {
                h.request(method.clone(), &url)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(progress.body(body.clone()))
            })
            .await?
        };
        resp.json().await.map_err(|e| Error::Parse(e.to_string()))
    }

    pub async fn delete_draft(&self, id: &str) -> Result<(), Error> {
        let url = format!("{}/gmail/v1/users/me/drafts/{id}", self.base);
        self.send(cost::DRAFTS_DELETE, |h| h.delete(&url)).await?;
        Ok(())
    }

    pub async fn untrash_thread(&self, thread_id: &str) -> Result<Thread, Error> {
        self.post(
            cost::THREADS_UNTRASH,
            &format!("threads/{thread_id}/untrash"),
            &serde_json::Value::Null,
        )
        .await
    }
}

/// Quota units of one `messages.get`; shared with the batch builder.
pub(crate) fn message_get_cost(format: MessageFormat) -> u32 {
    match format {
        MessageFormat::Metadata => cost::MESSAGES_GET,
        MessageFormat::Full => cost::MESSAGES_GET_FULL,
    }
}

/// `(format name, query pairs)` for `messages.get`; shared with the batch builder.
pub(crate) fn message_get_query(
    format: MessageFormat,
) -> (&'static str, Vec<(&'static str, String)>) {
    match format {
        MessageFormat::Full => ("full", vec![("format", "full".to_string())]),
        MessageFormat::Metadata => {
            let mut q = vec![("format", "metadata".to_string())];
            q.extend(
                METADATA_HEADERS
                    .iter()
                    .map(|h| ("metadataHeaders", (*h).to_string())),
            );
            ("metadata", q)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_is_jittered_within_the_step() {
        let p = RetryPolicy {
            max_retries: 6,
            base_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(60),
        };
        for _ in 0..50 {
            let d1 = p.delay(1, None);
            assert!(d1 >= Duration::from_secs(1) && d1 <= Duration::from_secs(2), "{d1:?}");
            let d6 = p.delay(6, None);
            assert!(d6 >= Duration::from_secs(30) && d6 <= Duration::from_secs(60), "{d6:?}");
        }
        assert!(p.delay(1, Some(Duration::from_secs(90))) >= Duration::from_secs(90));
    }
}
