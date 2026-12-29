//! Accounts: sign in, sign out, signatures.

use gpui_kit::Context;
use tidemail_db::{
    read,
    types::{Account, AccountSyncState},
};

use super::{AppState, Overlay, StateEvent};
use crate::format;

impl AppState {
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

    /// Set an account's signature (here at once, in the database after).
    pub fn set_signature(&mut self, account_id: i64, signature: String, cx: &mut Context<Self>) {
        match self.accounts.iter_mut().find(|a| a.id == account_id) {
            Some(a) if a.signature != signature => a.signature = signature.clone(),
            _ => return,
        }
        self.engine_write("Saving the signature", cx, move |e| {
            e.set_signature(account_id, &signature)
        });
    }

    /// Browser sign-in: for a new Gmail account, whose backfill starts after,
    /// or for one that signs in again.
    pub fn add_account(&mut self, cx: &mut Context<Self>) {
        cx.emit(StateEvent::Notice {
            text: "Sign in to Google in your browser…".into(),
        });
        let engine = self.engine.clone();
        let before: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
        cx.spawn(async move |this, cx| {
            let result = engine.add_account().await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(account) => {
                    let text = signed_in(&account.email, before.contains(&account.id));
                    cx.emit(StateEvent::Notice { text: text.into() });
                    this.reload_accounts(cx);
                }
                Err(e) if format::is_setup_error(&e) => cx.emit(StateEvent::SetupNeeded {
                    text: format::user_error(&e).into(),
                }),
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
        self.activity.drop_account(account_id);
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
    pub(super) fn reload_accounts(&mut self, cx: &mut Context<Self>) {
        self.on_data_changed(Vec::new(), Vec::new(), cx);
    }
}

/// `again`: Tidemail has the mail of this account.
fn signed_in(email: &str, again: bool) -> String {
    if again {
        return format!("Signed in to {email} again.");
    }
    format!(
        "Added {email}. Tidemail downloads the last 6 months of mail. This can take a \
         while for a big mailbox. It runs while Tidemail is open or in the tray, and needs \
         internet. For older mail, open Accounts and sync (Ctrl+K)."
    )
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::{Account, AccountSyncState};

    use crate::state::for_test;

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

    #[test]
    fn only_a_new_account_is_told_about_the_download() {
        let new = super::signed_in("a@example.com", false);
        assert!(new.contains("downloads the last 6 months"));
        let again = super::signed_in("a@example.com", true);
        assert_eq!(again, "Signed in to a@example.com again.");
    }
}
