//! The Ctrl+K palette, "Go to label", and the questions with a few choices.

use gpui_kit::*;

use super::{
    labels::label_commands,
    picker::{Item, Run},
    projects::project_commands,
};
use crate::{
    actions::{self, *},
    features::shell::nav,
    format,
    preset::Preset,
    settings::{ThemePref, PREFETCH_CHOICES},
    state::{AppState, Nav, Overlay},
};

/// The action a `SHORTCUTS` entry runs, by its key text.
fn shortcut_action(keys: &str) -> Option<Box<dyn Action>> {
    Some(match keys {
        "j" => Box::new(SelectNext),
        "k" => Box::new(SelectPrev),
        "Enter" => Box::new(OpenThread),
        "e" => Box::new(Archive),
        "#" => Box::new(Trash),
        "s" => Box::new(ToggleStar),
        "u" => Box::new(ToggleRead),
        "Shift+U" => Box::new(MarkAllRead),
        "Shift+E" => Box::new(ArchiveAll),
        "l" => Box::new(PickLabel),
        "v" => Box::new(PickMove),
        "p" => Box::new(PickProject),
        "/" => Box::new(FocusSearch),
        "Ctrl+K" => Box::new(CommandPalette),
        "t" => Box::new(PickGroup),
        "g i" => Box::new(GoInbox),
        "g a" => Box::new(GoArchive),
        "1" => Box::new(GoMain),
        "2" => Box::new(GoUpdates),
        "3" => Box::new(GoBulk),
        "g p" => Box::new(GoProject),
        "g l" => Box::new(GoLabel),
        "c" => Box::new(ComposeNew),
        "r" => Box::new(Reply),
        "a" => Box::new(ReplyAll),
        "f" => Box::new(Forward),
        "Ctrl+Shift+D" => Box::new(DiscardDraft),
        "F7" => Box::new(NextMisspelling),
        "Ctrl+Shift+A" => Box::new(AttachFile),
        "Ctrl+B" => Box::new(FormatBold),
        "Ctrl+I" => Box::new(FormatItalic),
        "Esc" => Box::new(CloseReader),
        "Ctrl+Z" => Box::new(Undo),
        "F5" => Box::new(SyncNow),
        "Ctrl+=" => Box::new(TextLarger),
        "Ctrl+-" => Box::new(TextSmaller),
        "Ctrl+0" => Box::new(TextReset),
        _ => return None,
    })
}

pub(super) fn palette_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let settings = &state.read(cx).settings;
    let in_archive = state.read(cx).in_archive();
    let mut items: Vec<Item> = actions::SHORTCUTS
        .iter()
        .filter_map(|&(keys, text)| {
            let action = shortcut_action(keys)?;
            let text = if keys == "e" && in_archive { "Move to Inbox" } else { text };
            Some(
                Item::new(text, move |window, cx| {
                    window.dispatch_action(action.boxed_clone(), cx)
                })
                .keys(keys.split(['+', ' ']).collect()),
            )
        })
        .collect();
    for (text, run) in nav_commands(state, cx) {
        items.push(Item { run, ..Item::new(text, |_, _| {}) });
    }
    if let Some(thread_id) = state.read(cx).selected {
        let state = state.clone();
        items.push(Item::new("Project rules for this sender…", move |_, cx| {
            state.update(cx, |s, cx| s.pick_rule(thread_id, cx))
        }));
    }
    // Ended projects leave the sidebar and pickers; Ctrl+K opens them again.
    let st = state.read(cx);
    for p in st.projects().into_iter().filter(|p| p.ended) {
        let state = state.clone();
        let target = nav::nav(&p.key, None, p.name.clone());
        let active = st.nav.view.label_key == p.key;
        items.push(
            Item::new(format!("Project: {}", p.name), move |_, cx| {
                let target = target.clone();
                state.update(cx, |s, cx| s.navigate(target, cx))
            })
            .detail("Ended")
            .checked(active),
        );
    }
    for (pref, name) in [
        (ThemePref::System, "System"),
        (ThemePref::Light, "Light"),
        (ThemePref::Dark, "Dark"),
    ] {
        let state = state.clone();
        items.push(
            Item::new(format!("Theme: {name}"), move |window, cx| {
                state.update(cx, |s, cx| s.set_theme(pref, window, cx))
            })
            .checked(settings.theme == pref),
        );
    }
    for (label, fonts) in [
        ("Theme…", false),
        ("Accent colour…", false),
        ("Fonts…", true),
    ] {
        let state = state.clone();
        items.push(Item::new(label, move |_, cx| {
            state.update(cx, |s, cx| s.push_overlay(Overlay::Appearance { fonts }, cx))
        }));
    }
    {
        let state = state.clone();
        let accounts = state.clone();
        items.push(Item::new("Accounts and sync…", move |_, cx| {
            accounts.update(cx, |s, cx| s.push_overlay(Overlay::Accounts, cx))
        }));
        let details = state.clone();
        items.push(Item::new("Sync details…", move |_, cx| {
            details.update(cx, |s, cx| s.push_overlay(Overlay::SyncDetails, cx))
        }));
        let signatures = state.clone();
        items.push(Item::new("Signatures…", move |_, cx| {
            signatures.update(cx, |s, cx| s.push_overlay(Overlay::Accounts, cx))
        }));
        let spell = state.clone();
        items.push(Item::new("Spell check language…", move |_, cx| {
            spell.update(cx, |s, cx| s.push_overlay(Overlay::SpellLanguagePicker, cx))
        }));
        items.push(Item::new("Add account…", move |_, cx| {
            state.update(cx, |s, cx| s.add_account(cx))
        }));
    }
    let st = state.read(cx);
    for a in &st.accounts {
        let (id, email) = (a.id, a.email.clone());
        let dot = Some(format::parse_color(&a.color));
        // A refused token offers both: sign in again, or sign out.
        if st.needs_sign_in(a) {
            let state = state.clone();
            items.push(
                Item::new(format!("Sign in: {}", a.email), move |_, cx| {
                    state.update(cx, |s, cx| s.add_account(cx))
                })
                .dot(dot),
            );
        }
        if !a.signed_out {
            let state = state.clone();
            items.push(
                Item::new(format!("Sign out: {}", a.email), move |_, cx| {
                    let email = email.clone();
                    state.update(cx, |s, cx| s.confirm_sign_out(id, email, cx))
                })
                .dot(dot),
            );
        }
    }
    {
        let (state, on) = (state.clone(), settings.notifications);
        items.push(
            Item::new("New mail notifications", move |_, cx| {
                state.update(cx, |s, cx| s.set_notifications(!on, cx))
            })
            .checked(on),
        );
    }
    for n in PREFETCH_CHOICES {
        let state = state.clone();
        items.push(
            Item::new(format!("Prefetch: {n}"), move |_, cx| {
                state.update(cx, |s, cx| s.set_prefetch(n, cx))
            })
            .checked(settings.prefetch == n),
        );
    }
    for (preset, name) in [
        (Preset::Tide, "Tide"),
        (Preset::Command, "Command"),
    ] {
        let state = state.clone();
        items.push(
            Item::new(format!("Layout: {name}"), move |window, cx| {
                state.update(cx, |s, cx| s.set_preset(preset, window, cx))
            })
            .checked(settings.preset == preset),
        );
    }
    items
}

/// Cancel first (the picker selects item 0, so a double Enter keeps the
/// account), then keep the mail, then delete it with what that deletes.
pub(super) fn sign_out_items(
    state: &Entity<AppState>,
    account_id: i64,
    drafts: i64,
    unsent: i64,
    files: i64,
) -> Vec<Item> {
    let (keep, delete) = (state.clone(), state.clone());
    vec![
        Item::new("Cancel", |_, _| {}),
        Item::new("Sign out, keep the mail on this PC", move |_, cx| {
            keep.update(cx, |s, cx| s.sign_out(account_id, true, cx))
        }),
        Item::new(delete_label(drafts, unsent, files), move |_, cx| {
            delete.update(cx, |s, cx| s.sign_out(account_id, false, cx))
        }),
    ]
}

/// "Archive all": the old threads first, then all. A choice with none is left out.
pub(super) fn archive_items(state: &Entity<AppState>, old: &[i64], all: &[i64]) -> Vec<Item> {
    [("Older than 30 days", old), ("All", all)]
        .into_iter()
        .filter(|(_, ids)| !ids.is_empty())
        .map(|(name, ids)| {
            let (state, ids, n) = (state.clone(), ids.to_vec(), threads(ids.len()));
            Item::new(format!("{name} · {n}"), move |_, cx| {
                let text = format!("Archived {n}").into();
                state.update(cx, |s, cx| s.archive_all(ids.clone(), text, cx))
            })
        })
        .collect()
}

/// "1 thread", "4,980 threads".
pub(crate) fn threads(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    format!("{out} thread{}", if n == 1 { "" } else { "s" })
}

/// "Sign out and delete the mail on this PC", with the drafts, unsent
/// messages and downloaded attachments that go with it.
fn delete_label(drafts: i64, unsent: i64, files: i64) -> String {
    let plural = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let losses: Vec<String> = [
        (drafts, "draft", "drafts"),
        (unsent, "unsent message", "unsent messages"),
        (files, "downloaded attachment", "downloaded attachments"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| plural(n, one, many))
    .collect();
    match losses.as_slice() {
        [] => "Sign out and delete the mail on this PC".to_string(),
        [one] => format!("Sign out and delete the mail on this PC, with {one}"),
        [rest @ .., last] => format!(
            "Sign out and delete the mail on this PC, with {} and {last}",
            rest.join(", ")
        ),
    }
}

/// Installed spell check languages; the open compose's one is checked.
pub(super) fn spell_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let current = state.read(cx).spell_language.clone();
    let installed = crate::spell::installed();
    if installed.is_empty() {
        return vec![Item::new("No spell check languages installed in Windows", |_, _| {})];
    }
    installed
        .iter()
        .map(|tag| {
            let (state, t) = (state.clone(), tag.clone());
            Item::new(crate::spell::display_name(tag), move |_, cx| {
                let t = t.clone();
                state.update(cx, |s, cx| s.set_spell_language(t, cx))
            })
            .detail(tag.clone())
            .checked(current.as_deref() == Some(tag.as_str()))
        })
        .collect()
}

/// Commands for the open user label or project (Ctrl+K and sidebar menu).
pub fn nav_commands(state: &Entity<AppState>, cx: &App) -> Vec<(String, Run)> {
    let mut out = project_commands(state, cx);
    if out.is_empty() {
        out = label_commands(state, cx);
    }
    out
}

/// Every mailbox and label, unified entries first as in the navigation.
pub(super) fn go_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let s = state.read(cx);
    let all = nav::items(s);
    let go = |nav: Nav, label: String, active: bool, dot: Option<Hsla>| {
        let state = state.clone();
        Item::new(label, move |_, cx| {
            state.update(cx, |s, cx| s.navigate(nav.clone(), cx))
        })
        .checked(active)
        .dot(dot)
    };
    let mut items: Vec<Item> = all
        .mailboxes
        .into_iter()
        .map(|i| go(i.nav.clone(), i.nav.title.to_string(), i.active, None))
        .collect();
    for (key, title) in [("TRASH", "Trash"), ("SPAM", "Spam")] {
        if s.labels.iter().any(|l| l.label_key == key) {
            let nav = nav::nav(key, None, title);
            let active = s.nav == nav;
            items.push(go(nav, title.into(), active, None));
        }
    }
    for a in all.accounts {
        items.push(go(
            a.item.nav.clone(),
            format!("Inbox: {}", a.item.nav.title),
            a.item.active,
            a.item.color,
        ));
    }
    for l in all.labels {
        let account = l
            .nav
            .view
            .account_id
            .and_then(|id| s.account(id))
            .map(|a| a.email.clone());
        let item = go(l.nav.clone(), l.nav.title.to_string(), l.active, l.color);
        items.push(match account {
            Some(email) => item.detail(email),
            None => item,
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::{delete_label, shortcut_action, threads};
    use crate::actions::SHORTCUTS;

    #[test]
    fn delete_label_names_only_what_is_lost() {
        assert_eq!(delete_label(0, 0, 0), "Sign out and delete the mail on this PC");
        assert_eq!(
            delete_label(1, 0, 0),
            "Sign out and delete the mail on this PC, with 1 draft"
        );
        assert_eq!(
            delete_label(2, 1, 3),
            "Sign out and delete the mail on this PC, with 2 drafts, 1 unsent message and 3 downloaded attachments"
        );
    }

    #[test]
    fn thread_counts_have_separators() {
        let text = [1, 999, 1000, 12_345, 1_234_567].map(threads);
        let want = ["1 thread", "999 threads", "1,000 threads", "12,345 threads", "1,234,567 threads"];
        assert_eq!(text, want);
    }

    #[test]
    fn every_shortcut_has_an_action() {
        for (keys, _) in SHORTCUTS {
            assert!(shortcut_action(keys).is_some(), "no action for {keys}");
        }
    }
}
