//! In-memory fake Gmail for tests.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use tokio::time::Instant;

use crate::api::*;

#[derive(Clone)]
pub struct FakeMsg {
    pub id: String,
    pub thread_id: String,
    pub labels: BTreeSet<String>,
    pub date: i64,
    pub from: String,
    pub to: String,
    pub cc: String,
    pub reply_to: String,
    pub subject: String,
    pub html: Option<String>,
    pub text: Option<String>,
    pub attachments: Vec<RemoteAttachment>,
}

pub enum Event {
    Added(String),
    Deleted(String),
    Labels(String),
}

pub struct FakeState {
    pub msgs: Vec<FakeMsg>,
    pub history: Vec<(u64, Event)>,
    pub hid: u64,
    pub floor: u64,
    pub page_size: usize,
    pub offline: bool,
    /// Go offline after this many more `get_messages` calls.
    pub offline_after_gets: Option<usize>,
    pub fail_modify: Option<ApiError>,
    pub modify_calls: Vec<(Instant, String, Vec<String>, Vec<String>)>,
    pub other_calls: Vec<String>,
    pub max_batch: usize,
    pub attachment_fetches: usize,
    /// Raw messages accepted by `messages_send`.
    pub sent: Vec<Vec<u8>>,
    /// `thread_id` argument of each `messages_send`.
    pub sent_threads: Vec<Option<String>>,
    /// Gmail starts a new thread for the next send (e.g. changed subject).
    pub send_new_thread: bool,
    pub fail_send: Option<ApiError>,
    /// The next `messages_send` reaches Gmail but answers with this error
    /// (e.g. a timeout after Gmail stored the message).
    pub send_then_fail: Option<ApiError>,
    /// `list_message_ids` calls with an `rfc822msgid:` query.
    pub id_searches: usize,
    /// Gmail drafts: `(draft id, message id)`; the message is in `msgs`
    /// with `DRAFT`.
    pub drafts: Vec<(String, String)>,
    /// Raw message of each draft as last saved through the API.
    pub draft_raws: std::collections::HashMap<String, Vec<u8>>,
    /// `"create d1"`, `"update d1"`, `"send d1"`, `"delete d1"`.
    pub draft_calls: Vec<String>,
    pub next_draft: u32,
    /// `sign_out` fails (Credential Manager refused).
    pub fail_sign_out: bool,
    pub sign_outs: usize,
}

pub struct FakeGmail(pub Mutex<FakeState>);

pub fn label_set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

impl FakeGmail {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(FakeState {
            msgs: vec![],
            history: vec![],
            hid: 100,
            floor: 0,
            page_size: 40,
            offline: false,
            offline_after_gets: None,
            fail_modify: None,
            modify_calls: vec![],
            other_calls: vec![],
            max_batch: 0,
            attachment_fetches: 0,
            sent: vec![],
            sent_threads: vec![],
            send_new_thread: false,
            fail_send: None,
            send_then_fail: None,
            id_searches: 0,
            drafts: vec![],
            draft_raws: Default::default(),
            draft_calls: vec![],
            next_draft: 0,
            fail_sign_out: false,
            sign_outs: 0,
        })))
    }

    pub fn st(&self) -> MutexGuard<'_, FakeState> {
        self.0.lock().unwrap()
    }

    pub fn add(&self, m: FakeMsg) {
        let mut s = self.st();
        s.hid += 1;
        let hid = s.hid;
        s.history.push((hid, Event::Added(m.id.clone())));
        s.msgs.push(m);
    }

    /// Remote-side thread label change (as if done in another client).
    pub fn modify_thread(&self, thread: &str, add: &[&str], remove: &[&str]) {
        let mut s = self.st();
        s.hid += 1;
        let hid = s.hid;
        let mut ids = vec![];
        for m in s.msgs.iter_mut().filter(|m| m.thread_id == thread) {
            for a in add {
                m.labels.insert((*a).to_owned());
            }
            for r in remove {
                m.labels.remove(*r);
            }
            ids.push(m.id.clone());
        }
        for id in ids {
            s.history.push((hid, Event::Labels(id)));
        }
    }

    pub fn delete(&self, id: &str) {
        let mut s = self.st();
        s.hid += 1;
        let hid = s.hid;
        s.msgs.retain(|m| m.id != id);
        s.history.push((hid, Event::Deleted(id.to_owned())));
    }

    /// A draft made or edited in another client: `m` (with `DRAFT`)
    /// becomes the draft's message, the old one is deleted.
    pub fn put_draft(&self, draft_id: &str, mut m: FakeMsg) {
        m.labels.insert("DRAFT".into());
        let old = {
            let mut s = self.st();
            match s.drafts.iter_mut().find(|(d, _)| d == draft_id) {
                Some((_, msg)) => Some(std::mem::replace(msg, m.id.clone())),
                None => {
                    s.drafts.push((draft_id.to_owned(), m.id.clone()));
                    None
                }
            }
        };
        if let Some(old) = old {
            self.delete(&old);
        }
        self.add(m);
    }

    /// A draft deleted (or sent) in another client.
    pub fn drop_draft(&self, draft_id: &str) {
        let msg = {
            let mut s = self.st();
            let i = s.drafts.iter().position(|(d, _)| d == draft_id).expect("draft");
            s.drafts.remove(i).1
        };
        self.delete(&msg);
    }

    fn draft_msg(id: &str, thread_id: &str) -> FakeMsg {
        FakeMsg {
            id: id.to_owned(),
            thread_id: thread_id.to_owned(),
            labels: label_set(&["DRAFT"]),
            date: tidemail_db::now_ms(),
            from: "me@example.com".into(),
            to: String::new(),
            cc: String::new(),
            reply_to: String::new(),
            subject: "draft".into(),
            html: None,
            text: Some("draft".into()),
            attachments: vec![],
        }
    }

    pub fn expire_history(&self) {
        let mut s = self.st();
        s.floor = s.hid + 1;
    }

    pub fn labels_of(&self, thread: &str) -> BTreeSet<String> {
        self.st()
            .msgs
            .iter()
            .filter(|m| m.thread_id == thread)
            .flat_map(|m| m.labels.iter().cloned())
            .collect()
    }

    fn check_online(s: &FakeState) -> ApiResult<()> {
        if s.offline {
            Err(ApiError::Offline("fake offline".into()))
        } else {
            Ok(())
        }
    }
}

fn remote(m: &FakeMsg, format: Format) -> RemoteMessage {
    RemoteMessage {
        id: m.id.clone(),
        thread_id: m.thread_id.clone(),
        label_ids: m.labels.iter().cloned().collect(),
        snippet: m
            .text
            .clone()
            .unwrap_or_default()
            .chars()
            .take(40)
            .collect(),
        internal_date_ms: m.date,
        from: m.from.clone(),
        to: m.to.clone(),
        cc: m.cc.clone(),
        bcc: String::new(),
        subject: m.subject.clone(),
        reply_to: m.reply_to.clone(),
        message_id: format!("<{}@fake>", m.id),
        references: String::new(),
        in_reply_to: String::new(),
        has_attachment: false,
        body: (format == Format::Full).then(|| RemoteBody {
            html: m.html.clone(),
            text: m.text.clone(),
            attachments: m.attachments.clone(),
        }),
    }
}

#[async_trait]
impl GmailApi for FakeGmail {
    async fn get_profile(&self) -> ApiResult<Profile> {
        let s = self.st();
        Self::check_online(&s)?;
        Ok(Profile {
            email: "me@example.com".into(),
            history_id: s.hid.to_string(),
            messages_total: Some(s.msgs.len() as i64),
        })
    }

    async fn list_message_ids(
        &self,
        label: Option<&str>,
        query: Option<&str>,
        page_token: Option<&str>,
    ) -> ApiResult<IdPage> {
        let mut s = self.st();
        Self::check_online(&s)?;
        // A retried send looks for its Message-ID (`messages_send` only).
        if let Some(id) = query.and_then(|q| q.strip_prefix("rfc822msgid:")) {
            s.id_searches += 1;
            let id = id.split_whitespace().next().unwrap_or_default();
            let ids = s
                .sent
                .iter()
                .position(|raw| String::from_utf8_lossy(raw).contains(&format!("<{id}>")))
                .and_then(|i| s.msgs.iter().find(|m| m.id == format!("sent{}", i + 1)))
                .map(|m| MessageRef { id: m.id.clone(), thread_id: m.thread_id.clone() })
                .into_iter()
                .collect();
            return Ok(IdPage { ids, ..IdPage::default() });
        }
        // Otherwise only the query the sync sends: `after:<epoch seconds>`.
        let after_ms = query.map(|q| {
            let secs: i64 = q.strip_prefix("after:").and_then(|n| n.parse().ok()).expect("after:<secs>");
            secs * 1000
        });
        let mut v: Vec<&FakeMsg> = s
            .msgs
            .iter()
            .filter(|m| label.is_none_or(|l| m.labels.contains(l)))
            .filter(|m| after_ms.is_none_or(|a| m.date > a))
            .collect();
        v.sort_by(|a, b| b.date.cmp(&a.date).then(b.id.cmp(&a.id)));
        let start: usize = page_token.map_or(0, |t| t.parse().unwrap());
        let end = (start + s.page_size).min(v.len());
        Ok(IdPage {
            ids: v[start..end]
                .iter()
                .map(|m| MessageRef {
                    id: m.id.clone(),
                    thread_id: m.thread_id.clone(),
                })
                .collect(),
            next_page_token: (end < v.len()).then(|| end.to_string()),
        })
    }

    async fn get_messages(&self, ids: &[String], format: Format) -> ApiResult<Vec<RemoteMessage>> {
        let mut s = self.st();
        Self::check_online(&s)?;
        assert!(ids.len() <= 50, "batch too large: {}", ids.len());
        s.max_batch = s.max_batch.max(ids.len());
        if let Some(n) = s.offline_after_gets {
            if n == 0 {
                s.offline = true;
                s.offline_after_gets = None;
                return Err(ApiError::Offline("dropped".into()));
            }
            s.offline_after_gets = Some(n - 1);
        }
        Ok(ids
            .iter()
            .filter_map(|id| s.msgs.iter().find(|m| &m.id == id))
            .map(|m| remote(m, format))
            .collect())
    }

    async fn get_attachment(&self, _message_id: &str, attachment_id: &str) -> ApiResult<Vec<u8>> {
        let mut s = self.st();
        Self::check_online(&s)?;
        s.attachment_fetches += 1;
        Ok(format!("bytes-of-{attachment_id}").into_bytes())
    }

    async fn list_history(&self, start: &str, _page_token: Option<&str>) -> ApiResult<HistoryPage> {
        let s = self.st();
        Self::check_online(&s)?;
        let start: u64 = start.parse().unwrap();
        if start < s.floor {
            return Err(ApiError::HistoryExpired);
        }
        let mut p = HistoryPage {
            history_id: s.hid.to_string(),
            ..Default::default()
        };
        for (h, e) in s.history.iter().filter(|(h, _)| *h > start) {
            let _ = h;
            match e {
                Event::Added(id) => p.added.push(id.clone()),
                Event::Deleted(id) => p.deleted.push(id.clone()),
                Event::Labels(id) => p.label_changed.push(id.clone()),
            }
        }
        Ok(p)
    }

    async fn list_labels(&self) -> ApiResult<Vec<RemoteLabel>> {
        let s = self.st();
        Self::check_online(&s)?;
        let sys = |id: &str| RemoteLabel {
            id: id.into(),
            name: id.into(),
            is_system: true,
            color: None,
        };
        Ok(vec![
            sys("INBOX"),
            sys("SENT"),
            sys("UNREAD"),
            sys("STARRED"),
            sys("TRASH"),
            sys("SPAM"),
            RemoteLabel {
                id: "Label_1".into(),
                name: "Work".into(),
                is_system: false,
                color: None,
            },
        ])
    }

    async fn threads_modify(
        &self,
        thread_id: &str,
        add: &[String],
        remove: &[String],
    ) -> ApiResult<()> {
        {
            let mut s = self.st();
            Self::check_online(&s)?;
            s.modify_calls.push((
                Instant::now(),
                thread_id.to_owned(),
                add.to_vec(),
                remove.to_vec(),
            ));
            if let Some(e) = s.fail_modify.clone() {
                return Err(e);
            }
        }
        let a: Vec<&str> = add.iter().map(String::as_str).collect();
        let r: Vec<&str> = remove.iter().map(String::as_str).collect();
        self.modify_thread(thread_id, &a, &r);
        Ok(())
    }

    async fn threads_trash(&self, thread_id: &str) -> ApiResult<()> {
        Self::check_online(&self.st())?;
        self.st().other_calls.push(format!("trash {thread_id}"));
        self.modify_thread(thread_id, &["TRASH"], &["INBOX"]);
        Ok(())
    }

    async fn threads_untrash(&self, thread_id: &str) -> ApiResult<()> {
        Self::check_online(&self.st())?;
        self.st().other_calls.push(format!("untrash {thread_id}"));
        self.modify_thread(thread_id, &[], &["TRASH"]);
        Ok(())
    }

    async fn messages_send(&self, raw: &[u8], thread_id: Option<&str>) -> ApiResult<MessageRef> {
        let n = {
            let mut s = self.st();
            Self::check_online(&s)?;
            if let Some(e) = s.fail_send.clone() {
                return Err(e);
            }
            s.sent.push(raw.to_vec());
            s.sent_threads.push(thread_id.map(str::to_owned));
            (s.sent.len(), std::mem::take(&mut s.send_new_thread))
        };
        let (n, new_thread) = n;
        let r = MessageRef {
            id: format!("sent{n}"),
            thread_id: match thread_id {
                Some(t) if !new_thread => t.to_owned(),
                _ => format!("st{n}"),
            },
        };
        self.add(FakeMsg {
            id: r.id.clone(),
            thread_id: r.thread_id.clone(),
            labels: label_set(&["SENT"]),
            date: tidemail_db::now_ms(),
            from: "me@example.com".into(),
            to: String::new(),
            cc: String::new(),
            reply_to: String::new(),
            subject: "sent".into(),
            html: None,
            text: Some("sent".into()),
            attachments: vec![],
        });
        match self.st().send_then_fail.take() {
            Some(e) => Err(e),
            None => Ok(r),
        }
    }

    async fn drafts_list(&self) -> ApiResult<Vec<RemoteDraft>> {
        let s = self.st();
        Self::check_online(&s)?;
        Ok(s.drafts
            .iter()
            .map(|(d, m)| RemoteDraft {
                id: d.clone(),
                message: MessageRef {
                    id: m.clone(),
                    thread_id: s.msgs.iter().find(|x| &x.id == m).map(|x| x.thread_id.clone()).unwrap_or_default(),
                },
            })
            .collect())
    }

    async fn drafts_create(&self, raw: &[u8], thread_id: Option<&str>) -> ApiResult<RemoteDraft> {
        let n = {
            let mut s = self.st();
            Self::check_online(&s)?;
            s.next_draft += 1;
            s.next_draft
        };
        let id = format!("d{n}");
        self.draft_call(format!("create {id}"))?;
        let msg = format!("dm{n}-1");
        let thread = thread_id.map_or_else(|| format!("dt{n}"), str::to_owned);
        self.st().draft_raws.insert(id.clone(), raw.to_vec());
        self.put_draft(&id, Self::draft_msg(&msg, &thread));
        Ok(RemoteDraft {
            id,
            message: MessageRef { id: msg, thread_id: thread },
        })
    }

    async fn drafts_update(&self, id: &str, raw: &[u8], thread_id: Option<&str>) -> ApiResult<RemoteDraft> {
        self.draft_call(format!("update {id}"))?;
        let (msg, old_thread) = {
            let mut s = self.st();
            let Some(old) = s.drafts.iter().find(|(d, _)| d == id).map(|(_, m)| m.clone()) else {
                return Err(ApiError::NotFound);
            };
            s.draft_raws.insert(id.to_owned(), raw.to_vec());
            let thread = s.msgs.iter().find(|m| m.id == old).map(|m| m.thread_id.clone()).unwrap_or_default();
            (format!("{old}u"), thread)
        };
        let thread = thread_id.map_or(old_thread, str::to_owned);
        self.put_draft(id, Self::draft_msg(&msg, &thread));
        Ok(RemoteDraft {
            id: id.to_owned(),
            message: MessageRef { id: msg, thread_id: thread },
        })
    }

    async fn drafts_send(&self, id: &str, raw: &[u8], thread_id: Option<&str>) -> ApiResult<MessageRef> {
        self.draft_call(format!("send {id}"))?;
        let msg = {
            let mut s = self.st();
            if let Some(e) = s.fail_send.clone() {
                return Err(e);
            }
            let Some(i) = s.drafts.iter().position(|(d, _)| d == id) else {
                return Err(ApiError::NotFound);
            };
            s.sent.push(raw.to_vec());
            s.sent_threads.push(thread_id.map(str::to_owned));
            s.drafts.remove(i).1
        };
        // The draft's message becomes the sent one (same id).
        let mut s = self.st();
        s.hid += 1;
        let hid = s.hid;
        let m = s.msgs.iter_mut().find(|m| m.id == msg).expect("draft message");
        m.labels = label_set(&["SENT"]);
        let r = MessageRef { id: m.id.clone(), thread_id: m.thread_id.clone() };
        s.history.push((hid, Event::Labels(msg)));
        Ok(r)
    }

    async fn drafts_delete(&self, id: &str) -> ApiResult<()> {
        self.draft_call(format!("delete {id}"))?;
        let exists = self.st().drafts.iter().any(|(d, _)| d == id);
        if exists {
            self.drop_draft(id);
        }
        Ok(())
    }
}

impl FakeGmail {
    fn draft_call(&self, call: String) -> ApiResult<()> {
        let mut s = self.st();
        Self::check_online(&s)?;
        s.draft_calls.push(call);
        Ok(())
    }
}

pub struct FakeProvider {
    pub api: Arc<FakeGmail>,
    pub email: String,
}

#[async_trait]
impl GmailProvider for FakeProvider {
    async fn sign_in(&self) -> ApiResult<SignedInAccount> {
        Ok(SignedInAccount {
            email: self.email.clone(),
            display_name: Some("Fake Me".into()),
        })
    }
    fn api(&self, _email: &str) -> ApiResult<Arc<dyn GmailApi>> {
        Ok(self.api.clone())
    }
    fn sign_out(&self, _email: &str) -> ApiResult<()> {
        let mut st = self.api.st();
        if st.fail_sign_out {
            return Err(ApiError::Other("credential store refused".into()));
        }
        st.sign_outs += 1;
        Ok(())
    }
}
