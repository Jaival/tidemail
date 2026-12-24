//! Items and commands for projects, their rules and inbox groups.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::*;
use tidemail_db::types::{own_domain, project_key, ActionKind, InboxGroup, ThreadSender};

use super::{
    picker::{Item, Run, Typed},
    threads,
};
use crate::{
    features::shell::nav,
    state::{rule_who, AppState, Overlay, RuleInfo},
};

/// Rename, end or reopen, delete: for the open project (Ctrl+K) and the
/// sidebar's right-click menu.
pub fn project_commands(state: &Entity<AppState>, cx: &App) -> Vec<(String, Run)> {
    let Some(p) = state.read(cx).open_project() else {
        return Vec::new();
    };
    let mut out: Vec<(String, Run)> = Vec::new();
    let (st, k, name) = (state.clone(), p.key.clone(), p.name.clone());
    out.push((
        format!("Rename project {name}…"),
        Rc::new(move |_, cx| {
            let overlay = Overlay::ProjectRename {
                project_key: k.clone(),
                name: name.clone(),
            };
            st.update(cx, |s, cx| s.push_overlay(overlay, cx))
        }),
    ));
    let (st, k, name, ended) = (state.clone(), p.key.clone(), p.name.clone(), p.ended);
    out.push((
        if ended {
            format!("Reopen project {name}")
        } else {
            format!("End project {name}")
        },
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.set_project_ended(k, name, !ended, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), p.key.clone(), p.name.clone());
    out.push((
        format!("Delete project {name}…"),
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.confirm_delete_project(k, name, cx))
        }),
    ));
    out
}

/// Active projects (plus any project currently on the thread, so it can be
/// removed) for the `p` picker.
/// `suggested` (a project key, `rules::suggestion`) comes first, so `p`
/// `Enter` accepts it.
pub(super) fn project_items(
    state: &Entity<AppState>,
    thread_id: i64,
    account_id: i64,
    on: &HashSet<String>,
    suggested: Option<&str>,
    cx: &App,
) -> Vec<Item> {
    let s = state.read(cx);
    let mut projects = s.projects();
    if let Some(i) = projects.iter().position(|p| Some(p.key.as_str()) == suggested) {
        let p = projects.remove(i);
        projects.insert(0, p);
    }
    projects
        .into_iter()
        .filter(|p| !p.ended || on.contains(&p.key))
        .map(|p| {
            let has = on.contains(&p.key);
            let state = state.clone();
            let name = p.name.clone();
            let remove_key = s
                .labels
                .iter()
                .find(|l| {
                    l.account_id == account_id
                        && l.project_key().as_deref() == Some(p.key.as_str())
                })
                .map(|l| l.label_key.clone());
            let item = Item::new(p.name.clone(), move |_, cx| {
                let name = name.clone();
                let remove_key = remove_key.clone();
                state.update(cx, |s, cx| {
                    if has {
                        match remove_key {
                            Some(label_key) => s.apply(
                                ActionKind::RemoveLabel { label_key },
                                vec![thread_id],
                                Some(format!("Removed from project {name}").into()),
                                cx,
                            ),
                            None => s.set_project(thread_id, None, cx),
                        }
                    } else {
                        s.set_project(thread_id, Some(name), cx)
                    }
                })
            })
            .checked(has);
            if p.ended {
                item.detail("Ended")
            } else if Some(p.key.as_str()) == suggested {
                item.detail("Suggested")
            } else {
                item
            }
        })
        .collect()
}

/// `Create project "<name>"` when no project has the typed name, or
/// `Reopen project "<name>"` when an ended project already has it.
pub(super) fn create_project_item(state: &Entity<AppState>, thread_id: i64, cx: &App) -> Typed {
    let projects = state.read(cx).projects();
    let state = state.clone();
    Rc::new(move |typed: &str| {
        if typed.is_empty()
            || typed.starts_with('/')
            || typed.ends_with('/')
            || typed.contains("//")
        {
            return None;
        }
        let key = project_key(typed);
        if let Some(existing) = projects.iter().find(|p| p.key == key) {
            if !existing.ended {
                return None;
            }
            let (state, key, name) = (state.clone(), existing.key.clone(), existing.name.clone());
            return Some(
                Item::new(format!("Reopen project \"{}\"", existing.name), move |_, cx| {
                    let (key, name) = (key.clone(), name.clone());
                    state.update(cx, |s, cx| s.set_project_ended(key, name, false, cx))
                })
                .detail("Ended project"),
            );
        }
        let (state, name) = (state.clone(), typed.to_owned());
        Some(Item::new(format!("Create project \"{typed}\""), move |_, cx| {
            let name = name.clone();
            state.update(cx, |s, cx| s.set_project(thread_id, Some(name), cx))
        }))
    })
}

/// Active projects for "Go to project" (`g p`) and Command's Projects tab.
pub(super) fn go_project_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let s = state.read(cx);
    let active: Vec<_> = nav::items(s)
        .projects
        .into_iter()
        .filter(|i| !i.hidden)
        .collect();
    if active.is_empty() {
        return vec![Item::new("No active projects yet — press p on a thread to create one", |_, _| {})];
    }
    active
        .into_iter()
        .map(|p| {
            let state = state.clone();
            let nav = p.nav.clone();
            let item = Item::new(p.nav.title.clone(), move |_, cx| {
                let nav = nav.clone();
                state.update(cx, |s, cx| s.navigate(nav, cx))
            })
            .checked(p.active);
            if p.unread > 0 {
                item.detail(format!("{} unread", p.unread))
            } else {
                item
            }
        })
        .collect()
}

/// `Rename to "<name>"` for a project; marks a name another project already has.
pub(super) fn rename_project_item(state: &Entity<AppState>, old_key: &str, cx: &App) -> Typed {
    let taken: Vec<String> = state
        .read(cx)
        .projects()
        .into_iter()
        .filter(|p| p.key != old_key)
        .map(|p| p.key)
        .collect();
    let (state, key) = (state.clone(), old_key.to_owned());
    Rc::new(move |typed: &str| {
        if typed.is_empty()
            || typed.starts_with('/')
            || typed.ends_with('/')
            || typed.contains("//")
        {
            return None;
        }
        let (state, key, name) = (state.clone(), key.clone(), typed.to_owned());
        let item = Item::new(format!("Rename to \"{typed}\""), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.rename_project(key, name, cx))
        });
        Some(if taken.contains(&project_key(typed)) {
            item.detail("A project has this name")
        } else {
            item
        })
    })
}

/// Cancel first (a double Enter keeps the project), then delete.
pub(super) fn delete_project_items(
    state: &Entity<AppState>,
    project_key: &str,
    name: &str,
    n: usize,
) -> Vec<Item> {
    let (state, key, name) = (state.clone(), project_key.to_owned(), name.to_owned());
    vec![
        Item::new("Cancel", |_, _| {}),
        Item::new(format!("Delete project {name} · {}", threads(n)), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.delete_project(key, name, cx))
        }),
    ]
}

/// The inbox groups for a sender, then for everyone at their domain. A choice
/// in force is checked and can be cleared.
pub(super) fn group_items(state: &Entity<AppState>, sender: &ThreadSender) -> Vec<Item> {
    let mut patterns = vec![(sender.email.as_str(), sender.email.clone(), sender.sender_choice)];
    if let Some(domain) = own_domain(&sender.email) {
        patterns.push((domain, rule_who(domain), sender.domain_choice));
    }
    let mut items = Vec::new();
    for (pattern, who, choice) in patterns {
        let groups = InboxGroup::ALL.map(|g| (g.name(), Some(g)));
        let clear = choice.map(|_| ("Automatic", None));
        for (name, group) in groups.into_iter().chain(clear) {
            let (state, pattern) = (state.clone(), pattern.to_owned());
            items.push(
                Item::new(name, move |_, cx| {
                    state.update(cx, |s, cx| s.set_group(pattern.clone(), group, true, cx))
                })
                .detail(who.clone())
                .checked(group.is_some() && group == choice),
            );
        }
    }
    items
}

/// "Always add mail from …" to the thread's project, for the sender and the
/// domain, and "Stop adding …" for the rules in force.
pub(super) fn rule_items(state: &Entity<AppState>, info: &RuleInfo) -> Vec<Item> {
    let mut patterns = vec![(info.email.clone(), info.sender_rule.clone())];
    if let Some(d) = &info.domain {
        patterns.push((d.clone(), info.domain_rule.clone()));
    }
    let mut items = Vec::new();
    for (pattern, rule) in patterns {
        let who = rule_who(&pattern);
        let same = |p: &String| rule.as_ref().is_some_and(|r| project_key(r) == project_key(p));
        if let Some(project) = info.project.clone().filter(|p| !same(p)) {
            let (state, pattern) = (state.clone(), pattern.clone());
            items.push(Item::new(format!("Always add mail from {who} to {project}"), move |_, cx| {
                let (pattern, project) = (pattern.clone(), project.clone());
                state.update(cx, |s, cx| s.offer_rule(pattern, project, cx))
            }));
        }
        if let Some(r) = rule {
            let state = state.clone();
            items.push(
                Item::new(format!("Stop adding mail from {who} to {r}"), move |_, cx| {
                    let pattern = pattern.clone();
                    state.update(cx, |s, cx| s.stop_rule(pattern, cx))
                })
                .checked(true),
            );
        }
    }
    if items.is_empty() {
        items.push(Item::new("Put this thread in a project first (p)", |_, _| {}));
    }
    items
}

/// Save the rule and add the counted threads, or cancel.
pub(super) fn rule_confirm_items(
    state: &Entity<AppState>,
    pattern: &str,
    project: &str,
    thread_ids: &[i64],
) -> Vec<Item> {
    let text = format!(
        "Always add mail from {} to {project} · adds {}",
        rule_who(pattern),
        threads(thread_ids.len())
    );
    let (state, pattern, project, ids) =
        (state.clone(), pattern.to_owned(), project.to_owned(), thread_ids.to_vec());
    vec![
        Item::new(text, move |_, cx| {
            let (pattern, project, ids) = (pattern.clone(), project.clone(), ids.clone());
            state.update(cx, |s, cx| s.save_rule(pattern, project, ids, cx))
        }),
        Item::new("Cancel", |_, _| {}),
    ]
}

#[cfg(test)]
mod tests {
    use super::{
        super::{commands::palette_items, label},
        create_project_item, go_project_items, project_commands, project_items,
        rename_project_item, rule_confirm_items, rule_items, HashSet, RuleInfo,
    };
    use crate::{features::shell::nav, state};
    use gpui_kit::{AppContext, TestAppContext};

    /// Project pickers, commands, and Ctrl+K reopening of ended projects.
    #[gpui_kit::test]
    fn project_pickers_and_commands(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![
            label("L1", "Projects/House", false),
            label("L2", "Projects/Tax", true),
            label("L3", "Work", false),
        ];
        let state = cx.new(|_| s);
        cx.update(|cx| {
            // `g p` lists only active projects; Ctrl+K lists ended projects so they can be reopened.
            let go: Vec<_> = go_project_items(&state, cx).into_iter().map(|i| i.label).collect();
            assert_eq!(go, [gpui_kit::SharedString::from("House")]);
            let ended_in_palette: Vec<_> = palette_items(&state, cx)
                .into_iter()
                .filter(|i| i.detail.as_deref() == Some("Ended"))
                .map(|i| i.label)
                .collect();
            assert_eq!(ended_in_palette, [gpui_kit::SharedString::from("Project: Tax")]);

            // Typed project names in `p`: new offered, active skipped, ended offers reopen.
            let create = create_project_item(&state, 7, cx);
            assert!(create("").is_none());
            assert!(create("house").is_none());
            assert!(create("/bad").is_none());
            assert_eq!(create("Trip").unwrap().label.as_ref(), "Create project \"Trip\"");
            let ended = create("tax").unwrap();
            assert_eq!(ended.label.as_ref(), "Reopen project \"Tax\"");
            assert_eq!(ended.detail.as_deref(), Some("Ended project"));

            // Rename marks taken names across active and ended projects, allows case change.
            let rename = rename_project_item(&state, "p:house", cx);
            assert!(rename("HOUSE").unwrap().detail.is_none());
            assert_eq!(rename("tax").unwrap().detail.as_deref(), Some("A project has this name"));
        });

        let p_texts = |cx: &mut TestAppContext| {
            cx.update(|cx| project_commands(&state, cx).into_iter().map(|(t, _)| t).collect::<Vec<_>>())
        };
        assert!(p_texts(cx).is_empty());
        state.update(cx, |s, cx| s.navigate(nav::nav("p:house", None, "House"), cx));
        assert_eq!(
            p_texts(cx),
            ["Rename project House…", "End project House", "Delete project House…"]
        );
        state.update(cx, |s, cx| s.navigate(nav::nav("p:tax", None, "Tax"), cx));
        assert_eq!(p_texts(cx)[1], "Reopen project Tax");
    }

    /// Rules offer the thread's project for the sender and the domain, stop
    /// the rules in force, and the `p` picker lists the suggestion first.
    #[gpui_kit::test]
    fn rule_items_and_suggested_project(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![
            label("L1", "Projects/House", false),
            label("L4", "Projects/Trip", false),
        ];
        let state = cx.new(|_| s);
        cx.update(|cx| {
            let texts = |info: &RuleInfo| -> Vec<String> {
                rule_items(&state, info).into_iter().map(|i| i.label.to_string()).collect()
            };
            let info = RuleInfo {
                email: "ann@y.io".into(),
                domain: Some("@y.io".into()),
                project: Some("House".into()),
                sender_rule: Some("house".into()),
                domain_rule: Some("Trip".into()),
            };
            assert_eq!(
                texts(&info),
                [
                    "Stop adding mail from ann@y.io to house",
                    "Always add mail from everyone at y.io to House",
                    "Stop adding mail from everyone at y.io to Trip",
                ]
            );
            let none = RuleInfo { project: None, sender_rule: None, domain_rule: None, ..info };
            assert_eq!(texts(&none), ["Put this thread in a project first (p)"]);

            let confirm = rule_confirm_items(&state, "@y.io", "House", &[1, 2]);
            assert_eq!(
                confirm[0].label.as_ref(),
                "Always add mail from everyone at y.io to House · adds 2 threads"
            );

            let on = HashSet::new();
            let picked = project_items(&state, 7, 1, &on, Some("p:trip"), cx);
            assert_eq!(picked[0].label.as_ref(), "Trip");
            assert_eq!(picked[0].detail.as_deref(), Some("Suggested"));
            assert_eq!(project_items(&state, 7, 1, &on, None, cx)[0].label.as_ref(), "House");
        });
    }
}
