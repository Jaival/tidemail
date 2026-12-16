//! Navigation model, drawn by `sidebar` and `tabs`.

use gpui_kit::{Hsla, SharedString};
use tidemail_db::types::{is_project_key, InboxGroup, View, ARCHIVE_KEY};

use crate::{
    format,
    state::{AppState, Nav},
};

/// An icon, and the one with water in it for the selected mailbox.
type IconPair = [&'static str; 2];

/// Unified mailboxes, and each account's sub-mailboxes (first one is the inbox).
pub const MAILBOXES: [(&str, &str, IconPair); 5] = [
    (InboxGroup::Main.key(), "Inbox", ["icons/tide-inbox.svg", "icons/tide-inbox-on.svg"]),
    ("STARRED", "Starred", ["icons/tide-star.svg", "icons/tide-star-on.svg"]),
    ("SENT", "Sent", ["icons/tide-sent.svg", "icons/tide-sent-on.svg"]),
    ("DRAFT", "Drafts", ["icons/tide-drafts.svg", "icons/tide-drafts-on.svg"]),
    (ARCHIVE_KEY, "Archive", ["icons/tide-archive.svg", "icons/tide-archive-on.svg"]),
];

/// Only these show an unread count (as Gmail does). The inbox counts Main.
fn counts_unread(label_key: &str) -> bool {
    label_key == InboxGroup::Main.key()
        || label_key.starts_with("u:")
        || is_project_key(label_key)
}

/// Two label keys of the same mailbox: the inbox has one per group.
pub fn same_mailbox(a: &str, b: &str) -> bool {
    a == b || InboxGroup::from_key(a).is_some() && InboxGroup::from_key(b).is_some()
}

pub struct Item {
    pub nav: Nav,
    pub icon: Option<&'static str>,
    pub color: Option<Hsla>,
    pub unread: i64,
    pub active: bool,
    /// A label hidden in Gmail's label list: not in the sidebar, but "Go to
    /// label" still lists it.
    pub hidden: bool,
}

pub struct AccountItem {
    pub item: Item,
    /// Kept on this PC, read-only, until the user signs in again.
    pub signed_out: bool,
    /// Signed out, or Google refused its token: show "Sign in".
    pub needs_sign_in: bool,
    /// Starred, Sent, Drafts, Archive of this account; filled for `AppState::open_account`.
    pub sub: Vec<Item>,
}

pub struct Items {
    pub mailboxes: Vec<Item>,
    pub accounts: Vec<AccountItem>,
    pub projects: Vec<Item>,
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
        InboxGroup::Main.key()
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
        let active = nav.view.account_id == current.account_id
            && same_mailbox(&nav.view.label_key, &current.label_key);
        Item {
            active,
            nav,
            icon: icon.map(|[off, on]| if active { on } else { off }),
            color,
            unread,
            hidden: false,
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
                item: item(nav(InboxGroup::Main.key(), Some(a.id), name), None, color),
                signed_out: a.signed_out,
                needs_sign_in: s.needs_sign_in(a),
                sub,
            }
        })
        .collect();
    let projects = s
        .projects()
        .into_iter()
        .map(|p| Item {
            hidden: p.ended,
            ..item(
                nav(&p.key, None, p.name),
                Some(["icons/tide-project.svg", "icons/tide-project.svg"]),
                None,
            )
        })
        .collect();
    let labels = s
        .labels
        .iter()
        .filter(|l| !l.is_system && l.project_name().is_none())
        .map(|l| {
            let color = s
                .account(l.account_id)
                .map(|a| format::parse_color(&a.color));
            Item {
                hidden: l.hidden,
                ..item(nav(&l.label_key, Some(l.account_id), l.name.clone()), None, color)
            }
        })
        .collect();
    Items {
        mailboxes,
        accounts,
        projects,
        labels,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, TestAppContext};
    use tidemail_db::types::{Account, InboxGroup};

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
        assert_eq!(rows("INBOX", Some(1)), 4);
        assert_eq!(rows("u:1:L", Some(1)), 4);
        assert_eq!(rows("INBOX", None), 0);
    }

    #[gpui_kit::test]
    fn labels_follow_gmail_hidden_renamed_and_deleted(cx: &mut TestAppContext) {
        let label = |key: &str, name: &str, hidden| tidemail_db::types::Label {
            id: 0,
            account_id: 1,
            gmail_id: key.into(),
            label_key: format!("u:1:{key}"),
            name: name.into(),
            is_system: false,
            color: None,
            hidden,
        };
        let (mut state, _dir) = state::for_test();
        state.labels = vec![label("L1", "Work", false), label("L2", "Old", true)];
        let state = cx.new(|_| state);
        state.update(cx, |s, cx| {
            let names: Vec<_> =
                items(s).labels.iter().map(|i| (i.nav.title.clone(), i.hidden)).collect();
            assert_eq!(names, [("Work".into(), false), ("Old".into(), true)]);

            s.navigate(nav("u:1:L1", Some(1), "Work"), cx);
            s.labels = vec![label("L1", "Jobs", false)];
            s.follow_label_list(cx);
            assert_eq!(s.nav, nav("u:1:L1", Some(1), "Jobs"));

            s.labels.clear();
            s.follow_label_list(cx);
            assert_eq!(s.nav, state::Nav::inbox());
        });
    }

    #[gpui_kit::test]
    fn groups_keep_the_account_and_the_inbox_row_active(cx: &mut TestAppContext) {
        let (state, _dir) = state::for_test();
        let state = cx.new(|_| state);
        state.update(cx, |s, cx| {
            s.navigate(nav("INBOX/main", Some(1), "Ann"), cx);
            s.go_group(InboxGroup::Bulk, cx);
            assert_eq!(s.nav, nav("INBOX/bulk", Some(1), "Ann"));
            // From another mailbox: the unified inbox.
            s.navigate(nav("SENT", Some(1), "Sent"), cx);
            s.go_group(InboxGroup::Updates, cx);
            assert_eq!(s.nav, nav("INBOX/updates", None, "Inbox"));
            let active: Vec<bool> = items(s).mailboxes.iter().map(|i| i.active).collect();
            assert_eq!(active, [true, false, false, false, false]);
        });
    }

    #[gpui_kit::test]
    fn projects_join_accounts_leave_labels_and_follow_conversion(cx: &mut TestAppContext) {
        let label = |acct: i64, gid: &str, name: &str, hidden| tidemail_db::types::Label {
            id: 0,
            account_id: acct,
            gmail_id: gid.into(),
            label_key: format!("u:{acct}:{gid}"),
            name: name.into(),
            is_system: false,
            color: None,
            hidden,
        };
        let (mut state, _dir) = state::for_test();
        state.labels = vec![
            label(1, "L1", "Projects/House", false),
            label(2, "L2", "projects/house", true),
            label(1, "L3", "Projects/Old", true),
            label(1, "L4", "Work", false),
        ];
        state.unread = vec![
            tidemail_db::types::UnreadCount { account_id: 1, label_key: "p:house".into(), count: 2 },
            tidemail_db::types::UnreadCount { account_id: 2, label_key: "p:house".into(), count: 3 },
        ];
        let state = cx.new(|_| state);
        state.update(cx, |s, cx| {
            let all = items(s);
            let projs: Vec<_> = all
                .projects
                .iter()
                .map(|i| (i.nav.title.clone(), i.unread, i.hidden))
                .collect();
            assert_eq!(projs, [("House".into(), 5, false), ("Old".into(), 0, true)]);
            let labels: Vec<_> = all.labels.iter().map(|i| i.nav.title.clone()).collect();
            assert_eq!(labels, [gpui_kit::SharedString::from("Work")]);

            // Open label "Work" becomes a project in Gmail: follows to p:work.
            s.navigate(nav("u:1:L4", Some(1), "Work"), cx);
            s.labels[3].name = "Projects/Work".into();
            s.follow_label_list(cx);
            assert_eq!(s.nav, nav("p:work", None, "Work"));

            // Deleted project returns to inbox.
            s.labels.remove(3);
            s.follow_label_list(cx);
            assert_eq!(s.nav, state::Nav::inbox());
        });
    }
}
