//! Items and commands for labels.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::*;
use tidemail_db::types::ActionKind;

use super::{
    picker::{Item, Run, Typed},
    threads,
};
use crate::{
    format,
    state::{AppState, Overlay},
};

/// User labels of the thread's account; those in `on` are on the thread now.
pub(super) fn label_items(
    state: &Entity<AppState>,
    thread_id: i64,
    account_id: i64,
    on: &HashSet<String>,
    cx: &App,
) -> Vec<Item> {
    let s = state.read(cx);
    s.labels
        .iter()
        .filter(|l| !l.is_system && l.account_id == account_id && l.project_name().is_none())
        .map(|l| {
            let has = on.contains(&l.label_key);
            let (kind, text) = if has {
                (
                    ActionKind::RemoveLabel {
                        label_key: l.label_key.clone(),
                    },
                    format!("Removed label {}", l.name),
                )
            } else {
                (
                    ActionKind::AddLabel {
                        label_key: l.label_key.clone(),
                    },
                    format!("Added label {}", l.name),
                )
            };
            let state = state.clone();
            Item::new(l.name.clone(), move |_, cx| {
                state.update(cx, |s, cx| {
                    s.apply(kind.clone(), vec![thread_id], Some(text.clone().into()), cx)
                })
            })
            .checked(has)
            .dot(l.color.as_deref().map(format::parse_color))
        })
        .collect()
}

/// `Create label "<name>"` when no label of the account has the typed name;
/// it creates the label and puts the thread in it.
pub(super) fn create_label_item(state: &Entity<AppState>, thread_id: i64, account_id: i64, cx: &App) -> Typed {
    let names = account_label_names(state, account_id, None, cx);
    let state = state.clone();
    Rc::new(move |typed: &str| {
        if typed.is_empty() || names.contains(&typed.to_lowercase()) {
            return None;
        }
        let (state, name) = (state.clone(), typed.to_owned());
        Some(Item::new(format!("Create label \"{typed}\""), move |_, cx| {
            let name = name.clone();
            state.update(cx, |s, cx| s.create_label(thread_id, account_id, name, cx))
        }))
    })
}

/// Lower-case names of the account's labels, but `except`'s.
fn account_label_names(state: &Entity<AppState>, account_id: i64, except: Option<&str>, cx: &App) -> Vec<String> {
    state
        .read(cx)
        .labels
        .iter()
        .filter(|l| l.account_id == account_id && Some(l.label_key.as_str()) != except)
        .map(|l| l.name.to_lowercase())
        .collect()
}

/// `Rename to "<name>"`; a name another label has is marked (the engine
/// refuses it).
pub(super) fn rename_item(state: &Entity<AppState>, account_id: i64, label_key: &str, cx: &App) -> Typed {
    let names = account_label_names(state, account_id, Some(label_key), cx);
    let (state, key) = (state.clone(), label_key.to_owned());
    Rc::new(move |typed: &str| {
        if typed.is_empty() {
            return None;
        }
        let (state, key, name) = (state.clone(), key.clone(), typed.to_owned());
        let item = Item::new(format!("Rename to \"{typed}\""), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.rename_label(account_id, key, name, cx))
        });
        Some(if names.contains(&typed.to_lowercase()) {
            item.detail("A label has this name")
        } else {
            item
        })
    })
}

/// Cancel first (a double Enter keeps the label), then delete.
pub(super) fn delete_label_items(state: &Entity<AppState>, account_id: i64, label_key: &str, name: &str, n: usize) -> Vec<Item> {
    let (state, key, name) = (state.clone(), label_key.to_owned(), name.to_owned());
    vec![
        Item::new("Cancel", |_, _| {}),
        Item::new(format!("Delete label {name} · {}", threads(n)), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.delete_label(account_id, key, name, cx))
        }),
    ]
}

/// Rename, hide or show, convert to project, delete: for the open regular
/// user label (Ctrl+K) and the sidebar's right-click menu.
pub fn label_commands(state: &Entity<AppState>, cx: &App) -> Vec<(String, Run)> {
    let s = state.read(cx);
    let key = &s.nav.view.label_key;
    let Some(l) = s
        .labels
        .iter()
        .find(|l| &l.label_key == key && !l.is_system && l.project_name().is_none())
    else {
        return Vec::new();
    };
    let (account_id, hidden) = (l.account_id, l.hidden);
    let mut out: Vec<(String, Run)> = Vec::new();
    let (st, k) = (state.clone(), l.label_key.clone());
    let name = l.name.clone();
    out.push((
        format!("Rename label {name}…"),
        Rc::new(move |_, cx| {
            let overlay = Overlay::LabelRename { account_id, label_key: k.clone(), name: name.clone() };
            st.update(cx, |s, cx| s.push_overlay(overlay, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), l.label_key.clone(), l.name.clone());
    out.push((
        if hidden {
            format!("Show label {name} in the sidebar")
        } else {
            format!("Hide label {name} from the sidebar")
        },
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.set_label_hidden(account_id, k, name, !hidden, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), l.label_key.clone(), l.name.clone());
    out.push((
        format!("Make {name} a project"),
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.make_label_project(account_id, k, name, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), l.label_key.clone(), l.name.clone());
    out.push((
        format!("Delete label {name}…"),
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.confirm_delete_label(account_id, k, name, cx))
        }),
    ));
    out
}

pub(super) fn move_items(state: &Entity<AppState>, thread_id: i64, account_id: i64, cx: &App) -> Vec<Item> {
    let s = state.read(cx);
    s.labels
        .iter()
        .filter(|l| !l.is_system && l.account_id == account_id && l.project_name().is_none())
        .map(|l| {
            let (key, text) = (l.label_key.clone(), format!("Moved to {}", l.name));
            let state = state.clone();
            Item::new(l.name.clone(), move |_, cx| {
                state.update(cx, |s, cx| {
                    let kind = ActionKind::Move {
                        label_key: key.clone(),
                    };
                    s.apply(kind, vec![thread_id], Some(text.clone().into()), cx)
                })
            })
            .dot(l.color.as_deref().map(format::parse_color))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{super::label, create_label_item, label_commands, rename_item};
    use crate::{features::shell::nav, state};
    use gpui_kit::{AppContext, TestAppContext};

    /// The label picker offers to create only a name the account does not
    /// have (case does not count); rename marks a name another label has.
    #[gpui_kit::test]
    fn typed_label_names(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![label("L1", "Work", false), label("L2", "Travel", false)];
        let state = cx.new(|_| s);
        cx.update(|cx| {
            let create = create_label_item(&state, 7, 1, cx);
            assert!(create("").is_none());
            assert!(create("work").is_none());
            assert_eq!(create("Jobs").unwrap().label.as_ref(), "Create label \"Jobs\"");

            let rename = rename_item(&state, 1, "u:1:L1", cx);
            assert!(rename("").is_none());
            assert!(rename("WORK").unwrap().detail.is_none(), "its own name, other case");
            let taken = rename("travel").unwrap();
            assert_eq!(taken.detail.as_deref(), Some("A label has this name"));
        });
    }

    /// Rename, hide or show, delete: only in a user label's view.
    #[gpui_kit::test]
    fn label_commands_follow_the_open_label(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![label("L1", "Work", false), label("L2", "Old", true)];
        let state = cx.new(|_| s);
        let texts = |cx: &mut TestAppContext| {
            cx.update(|cx| label_commands(&state, cx).into_iter().map(|(t, _)| t).collect::<Vec<_>>())
        };
        assert!(texts(cx).is_empty());
        state.update(cx, |s, cx| s.navigate(nav::nav("u:1:L1", Some(1), "Work"), cx));
        assert_eq!(
            texts(cx),
            [
                "Rename label Work…",
                "Hide label Work from the sidebar",
                "Make Work a project",
                "Delete label Work…",
            ]
        );
        state.update(cx, |s, cx| s.navigate(nav::nav("u:1:L2", Some(1), "Old"), cx));
        assert_eq!(texts(cx)[1], "Show label Old in the sidebar");
    }
}
