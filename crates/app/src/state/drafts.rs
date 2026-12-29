//! Compose: reply, send, and the local drafts.

use gpui_kit::{AppContext, Context};
use tidemail_db::types::{OutgoingMail, ReplyKind};
use tidemail_sync::Engine;

use super::{AppState, StateEvent};
use crate::{features::status::Key, format};

impl AppState {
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

    /// Take a queued message back (Undo send, or Edit after a failure) and
    /// open it in compose.
    pub fn take_back_send(&mut self, outbox_id: i64, cx: &mut Context<Self>) {
        self.activity.drop_job(Key::Send(outbox_id));
        let engine = self.engine.clone();
        let task = cx.background_spawn(async move { engine.cancel_send(outbox_id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(result, Ok(Some(_))) {
                    this.activity.keep_job(Key::Send(outbox_id));
                }
                match result {
                    Ok(Some(mail)) => cx.emit(StateEvent::ReopenCompose(Box::new(mail))),
                    Ok(None) => cx.emit(StateEvent::Notice {
                        text: "Too late to undo: the message is on its way".into(),
                    }),
                    Err(e) => cx.emit(StateEvent::ActionFailed {
                        text: format!("Cannot take the message back. {}", format::user_error(&e))
                            .into(),
                    }),
                }
            });
        })
        .detach();
    }

    /// Run a write of the engine on the background executor; errors become a
    /// toast.
    pub(super) fn engine_write(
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

    /// Save compose's fields as its draft (`mail.draft_key`, `draft_rev`).
    pub fn save_draft(&mut self, mail: OutgoingMail, cx: &mut Context<Self>) {
        self.engine_write("Saving the draft", cx, move |e| e.save_draft(&mail));
    }

    /// Delete a draft at once (compose emptied and closed).
    pub fn delete_draft(&mut self, key: String, cx: &mut Context<Self>) {
        self.engine_write("Deleting the draft", cx, move |e| e.delete_draft(&key));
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
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::Account;

    use crate::state::for_test;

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
}
