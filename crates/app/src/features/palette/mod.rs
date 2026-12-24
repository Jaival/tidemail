//! Ctrl+K palette, label / move / go pickers and toasts. Keys live in
//! `crate::actions`; overlays use `AppState::push_overlay`. The four pickers
//! share one list widget ([`Picker`]): filter input, up/down/enter, mouse.

mod commands;
mod filter;
mod labels;
mod picker;
mod projects;
pub mod toast;

use std::collections::HashSet;

use gpui_kit::*;
use tidemail_db::types::project_key;

use crate::state::{rule_who, AppState, Overlay};

use commands::{archive_items, go_items, palette_items, sign_out_items, spell_items};
use labels::{create_label_item, delete_label_items, label_items, move_items, rename_item};
use projects::{
    create_project_item, delete_project_items, go_project_items, group_items, project_items,
    rename_project_item, rule_confirm_items, rule_items,
};

pub use commands::nav_commands;
pub(crate) use commands::threads;
pub use picker::Picker;

/// Build the picker for an overlay; `None` for overlays that are not pickers.
pub fn open(
    overlay: &Overlay,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<Picker>> {
    let mut note = None;
    let mut typed = None;
    let (placeholder, items): (SharedString, _) = match overlay {
        Overlay::Palette => ("Type a command…".into(), palette_items(state, cx)),
        Overlay::LabelPicker {
            thread_id,
            account_id,
        } => {
            typed = Some(create_label_item(state, *thread_id, *account_id, cx));
            (
                "Label this thread…".into(),
                label_items(state, *thread_id, *account_id, &HashSet::new(), cx),
            )
        }
        Overlay::MovePicker {
            thread_id,
            account_id,
        } => ("Move to…".into(), move_items(state, *thread_id, *account_id, cx)),
        Overlay::ProjectPicker {
            thread_id,
            account_id,
        } => {
            typed = Some(create_project_item(state, *thread_id, cx));
            let suggested = state.read(cx).suggested.clone();
            let suggested = suggested.filter(|(t, _)| t == thread_id).map(|(_, k)| k);
            (
                "Project for this thread…".into(),
                project_items(state, *thread_id, *account_id, &HashSet::new(), suggested.as_deref(), cx),
            )
        }
        Overlay::GroupPicker(sender) => {
            ("Inbox group for mail from…".into(), group_items(state, sender))
        }
        Overlay::RulePicker(info) => {
            note = Some("A rule puts new mail in the project. A thread already in a project stays.");
            ("Project rules for mail from…".into(), rule_items(state, info))
        }
        Overlay::RuleConfirm { pattern, project, threads: ids } => {
            note = Some("Stored threads in no project join it now. New mail follows.");
            (
                format!("Always add mail from {} to {project}?", rule_who(pattern)).into(),
                rule_confirm_items(state, pattern, project, ids),
            )
        }
        Overlay::GoProjectPicker => ("Go to project…".into(), go_project_items(state, cx)),
        Overlay::GoPicker => ("Go to label…".into(), go_items(state, cx)),
        Overlay::SpellLanguagePicker => ("Spell check language…".into(), spell_items(state, cx)),
        Overlay::SignOutConfirm { account_id, drafts, unsent, files, .. } => {
            note = Some("This ends Tidemail's access at Google, on your other PCs too.");
            ("Sign out?".into(), sign_out_items(state, *account_id, *drafts, *unsent, *files))
        }
        Overlay::ArchiveConfirm { title, starred, old, all } => {
            note = Some(if *starred {
                "They leave the inbox here and in Gmail. Nothing is deleted. Starred threads stay."
            } else {
                "They leave the inbox here and in Gmail. Nothing is deleted."
            });
            (title.clone().into(), archive_items(state, old, all))
        }
        Overlay::LabelRename { account_id, label_key, name } => {
            note = Some("Gmail gets the new name too.");
            typed = Some(rename_item(state, *account_id, label_key, cx));
            (format!("New name for {name}…").into(), Vec::new())
        }
        Overlay::LabelDeleteConfirm { account_id, label_key, name, threads } => {
            note = Some("Gmail deletes the label too. The mail stays: the threads lose only this label.");
            (
                format!("Delete label {name}?").into(),
                delete_label_items(state, *account_id, label_key, name, *threads),
            )
        }
        Overlay::ProjectRename { project_key, name } => {
            note = Some("Gmail gets the new name too.");
            typed = Some(rename_project_item(state, project_key, cx));
            (format!("New name for project {name}…").into(), Vec::new())
        }
        Overlay::ProjectDeleteConfirm { project_key, name, threads } => {
            note = Some("Gmail deletes the label too. The mail stays: the threads lose only this project.");
            (
                format!("Delete project {name}?").into(),
                delete_project_items(state, project_key, name, *threads),
            )
        }
        Overlay::Toast
        | Overlay::Appearance { .. }
        | Overlay::Accounts
        | Overlay::SyncDetails => return None,
    };
    let picker = cx.new(|cx| {
        let mut picker =
            Picker::new(overlay.clone(), placeholder, note, items, state.clone(), window, cx);
        if typed.is_some() {
            picker.typed = typed;
            picker.refilter(cx);
        }
        picker
    });

    match *overlay {
        Overlay::LabelPicker {
            thread_id,
            account_id,
        }
        | Overlay::ProjectPicker {
            thread_id,
            account_id,
        } => {
            let is_project = matches!(overlay, Overlay::ProjectPicker { .. });
            // Which labels/projects are on the thread now: marks them, makes a
            // pick remove. Projects: the suggestion goes first.
            let task = state.read(cx).db.read(cx, move |conn| {
                let mut st =
                    conn.prepare_cached("SELECT label_key FROM thread_labels WHERE thread_id = ?1")?;
                let mut keys = HashSet::new();
                for key in st.query_map([thread_id], |r| r.get::<_, String>(0))? {
                    keys.insert(key?);
                }
                let suggested = match is_project {
                    true => tidemail_db::rules::suggestion(conn, thread_id)?
                        .map(|s| project_key(&s.project)),
                    false => None,
                };
                Ok((keys, suggested))
            });
            let (state, picker) = (state.clone(), picker.clone());
            cx.spawn(async move |cx| match task.await {
                Ok((on, suggested)) => {
                    picker.update(cx, |p, cx| {
                        let items = if is_project {
                            project_items(&state, thread_id, account_id, &on, suggested.as_deref(), cx)
                        } else {
                            label_items(&state, thread_id, account_id, &on, cx)
                        };
                        p.set_items(items, cx)
                    });
                }
                Err(e) => eprintln!("tidemail: reading thread labels failed: {e}"),
            })
            .detach();
        }
        _ => {}
    }
    Some(picker)
}

/// A label of account 1, for the tests of the items.
#[cfg(test)]
fn label(key: &str, name: &str, hidden: bool) -> tidemail_db::types::Label {
    tidemail_db::types::Label {
        id: 0,
        account_id: 1,
        gmail_id: key.into(),
        label_key: format!("u:1:{key}"),
        name: name.into(),
        is_system: false,
        color: None,
        hidden,
    }
}
