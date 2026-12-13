//! Navigation model, drawn by `sidebar` and `tabs`.

use gpui_kit::{Hsla, SharedString};
use tidemail_db::types::View;

use crate::{
    format,
    state::{AppState, Nav},
};

/// An icon, and the one with water in it for the selected mailbox.
type IconPair = [&'static str; 2];

/// Unified mailboxes, and each account's sub-mailboxes (first one is the inbox).
pub const MAILBOXES: [(&str, &str, IconPair); 4] = [
    ("INBOX", "Inbox", ["icons/tide-inbox.svg", "icons/tide-inbox-on.svg"]),
    ("STARRED", "Starred", ["icons/tide-star.svg", "icons/tide-star-on.svg"]),
    ("SENT", "Sent", ["icons/tide-sent.svg", "icons/tide-sent-on.svg"]),
    ("DRAFT", "Drafts", ["icons/tide-drafts.svg", "icons/tide-drafts-on.svg"]),
];

/// Only these show an unread count (as Gmail does).
fn counts_unread(label_key: &str) -> bool {
    label_key == "INBOX" || label_key.starts_with("u:")
}

pub struct Item {
    pub nav: Nav,
    pub icon: Option<&'static str>,
    pub color: Option<Hsla>,
    pub unread: i64,
    pub active: bool,
}

pub struct AccountItem {
    pub item: Item,
    /// Kept on this PC, read-only, until the user signs in again.
    pub signed_out: bool,
    /// Signed out, or Google refused its token: show "Sign in".
    pub needs_sign_in: bool,
    /// Starred, Sent, Drafts of this account; filled for `AppState::open_account`.
    pub sub: Vec<Item>,
}

pub struct Items {
    pub mailboxes: Vec<Item>,
    pub accounts: Vec<AccountItem>,
    pub labels: Vec<Item>,
}

pub fn nav(label_key: &str, account_id: Option<i64>, title: impl Into<SharedString>) -> Nav {
    Nav {
        view: View {
            label_key: label_key.into(),
            account_id,
        },
        title: title.into(),
    }
}

/// The current view limited to one account, or unified again if it already is.
/// The account dots in the tabs use it.
pub fn toggle_account(s: &AppState, account_id: i64) -> Nav {
    let cur = &s.nav.view;
    let account_id = (cur.account_id != Some(account_id)).then_some(account_id);
    // A user label belongs to one account: switching account goes to its inbox.
    let key = if cur.label_key.starts_with("u:") && account_id.is_some() {
        "INBOX"
    } else {
        &cur.label_key
    };
    let title = MAILBOXES
        .iter()
        .find(|(k, ..)| *k == key)
        .map_or_else(|| s.nav.title.clone(), |(_, t, _)| (*t).into());
    nav(key, account_id, title)
}

pub fn items(s: &AppState) -> Items {
    let current = &s.nav.view;
    let item = |nav: Nav, icon: Option<IconPair>, color| {
        let unread = if counts_unread(&nav.view.label_key) {
            s.unread(&nav.view)
        } else {
            0
        };
        let active = nav.view == *current;
        Item {
            active,
            nav,
            icon: icon.map(|[off, on]| if active { on } else { off }),
            color,
            unread,
        }
    };
    let mailboxes = MAILBOXES
        .iter()
        .map(|(k, t, i)| item(nav(k, None, *t), Some(*i), None))
        .collect();
    let accounts = s
        .accounts
        .iter()
        .map(|a| {
            let name = a.display_name.clone().unwrap_or_else(|| a.email.clone());
            let color = format::parse_color(&a.color);
            let color = Some(if a.signed_out { color.opacity(0.4) } else { color });
            let sub = if s.open_account == Some(a.id) {
                MAILBOXES[1..]
                    .iter()
                    .map(|(k, t, i)| item(nav(k, Some(a.id), *t), Some(*i), None))
                    .collect()
            } else {
                Vec::new()
            };
            AccountItem {
                item: item(nav("INBOX", Some(a.id), name), None, color),
                signed_out: a.signed_out,
                needs_sign_in: s.needs_sign_in(a),
                sub,
            }
        })
        .collect();
    let labels = s
        .labels
        .iter()
        .filter(|l| !l.is_system)
        .map(|l| {
            let color = s
                .account(l.account_id)
                .map(|a| format::parse_color(&a.color));
            item(
                nav(&l.label_key, Some(l.account_id), l.name.clone()),
                None,
                color,
            )
        })
        .collect();
    Items {
        mailboxes,
        accounts,
        labels,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, TestAppContext};
    use tidemail_db::types::Account;

    // No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
    use super::{items, nav};
    use crate::state;

    #[gpui_kit::test]
    fn a_label_does_not_change_the_account_rows(cx: &mut TestAppContext) {
        let (mut state, _dir) = state::for_test();
        state.accounts = vec![Account {
            id: 1,
            email: "a@x.io".into(),
            display_name: None,
            color: "#888888".into(),
            signature: String::new(),
            signed_out: false,
        }];
        let state = cx.new(|_| state);
        let mut rows = |key: &str, account| {
            state.update(cx, |s, cx| {
                s.navigate(nav(key, account, "x"), cx);
                items(s).accounts[0].sub.len()
            })
        };
        assert_eq!(rows("u:1:L", Some(1)), 0);
        assert_eq!(rows("INBOX", Some(1)), 3);
        assert_eq!(rows("u:1:L", Some(1)), 3);
        assert_eq!(rows("INBOX", None), 0);
    }
}
