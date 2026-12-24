//! Projects, the rules that fill them, and the inbox group of a sender.

use gpui_kit::{AppContext, Context, SharedString};
use tidemail_db::{
    read, rules,
    types::{is_project_key, own_domain, project_key, ActionKind, ActionRequest, InboxGroup, View},
    write,
};

use super::{rule_who, AppState, Nav, Overlay, Project, RuleInfo, StateEvent};
use crate::{
    features::palette::{threads, toast::RuleOffer},
    format,
};

impl AppState {
    /// Projects across every account, joined by name (case-insensitive) and
    /// sorted alphabetically. Ended when every account's label is hidden.
    pub fn projects(&self) -> Vec<Project> {
        let mut out: Vec<Project> = Vec::new();
        for l in &self.labels {
            let Some(name) = l.project_name() else {
                continue;
            };
            let key = project_key(name);
            if let Some(existing) = out.iter_mut().find(|p| p.key == key) {
                if existing.ended && !l.hidden {
                    existing.name = name.to_owned();
                }
                existing.ended &= l.hidden;
            } else {
                out.push(Project {
                    key,
                    name: name.to_owned(),
                    ended: l.hidden,
                });
            }
        }
        out.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    /// The project currently open in the thread list, if any.
    pub fn open_project(&self) -> Option<Project> {
        let key = &self.nav.view.label_key;
        if !is_project_key(key) {
            return None;
        }
        self.projects().into_iter().find(|p| p.key == *key)
    }

    /// Open the group picker for the sender of a thread.
    pub fn pick_group(&mut self, thread_id: i64, cx: &mut Context<Self>) {
        let task = self.db.read(cx, move |c| read::thread_sender(c, thread_id));
        cx.spawn(async move |this, cx| {
            let sender = task.await;
            let _ = this.update(cx, |this, cx| match sender {
                Ok(Some(_)) if this.overlay_open() => {}
                Ok(Some(sender)) => this.push_overlay(Overlay::GroupPicker(sender), cx),
                Ok(None) => cx.emit(StateEvent::Notice {
                    text: "No received mail in this thread".into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Reading the sender failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Put the mail of a sender ("ann@x.io") or a domain ("@x.io") in a group;
    /// `None` follows Gmail's category again. `toast`: say so, with undo.
    pub fn set_group(
        &mut self,
        pattern: String,
        group: Option<InboxGroup>,
        toast: bool,
        cx: &mut Context<Self>,
    ) {
        let p = pattern.clone();
        let task = self.db.read(cx, move |c| write::set_sender_group(c, &p, group));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok((before, moved)) => {
                    let text = group_text(&pattern, group, moved.len());
                    let keys = InboxGroup::ALL.map(|g| g.key().to_owned()).to_vec();
                    this.on_data_changed(moved, keys, cx);
                    if toast {
                        cx.emit(StateEvent::GroupSet {
                            text,
                            pattern,
                            before,
                        });
                    }
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Changing the group failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Put a thread in a project (creating `Projects/<name>` in its account if
    /// needed, offline too), or remove it from its project (`None`).
    /// Adding offers "Always for this sender" in the toast, unless the
    /// sender's rule already names this project.
    pub fn set_project(&mut self, thread_id: i64, name: Option<String>, cx: &mut Context<Self>) {
        let Some(project) = name.map(|n| n.trim().to_owned()) else {
            let text = "Removed from project".into();
            self.apply(ActionKind::SetProject { name: None }, vec![thread_id], Some(text), cx);
            return;
        };
        let p = project.clone();
        let sender = self.db.read(cx, move |c| {
            let Some(email) = read::thread_sender(c, thread_id)?.map(|s| s.email) else {
                return Ok(None);
            };
            let same = rules::rule_for(c, &email)?.is_some_and(|r| project_key(&r) == project_key(&p));
            Ok((!same).then_some(email))
        });
        let engine = self.engine.clone();
        let req = ActionRequest {
            thread_ids: vec![thread_id],
            kind: ActionKind::SetProject { name: Some(project.clone()) },
        };
        let applied = cx.background_spawn(async move { engine.apply_action(req) });
        cx.spawn(async move |this, cx| {
            let (result, sender) = (applied.await, sender.await);
            let offer = match sender {
                Ok(email) => email.map(|pattern| RuleOffer { pattern, project: project.clone() }),
                Err(e) => {
                    eprintln!("tidemail: reading the sender failed: {e}");
                    None
                }
            };
            let _ = this.update(cx, |_, cx| match result {
                Ok(ticket) => cx.emit(StateEvent::ActionDone {
                    text: format!("Added to project {project}").into(),
                    action_ids: ticket.action_ids,
                    offer,
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Added to project {project} failed. {}", format::user_error(&e))
                        .into(),
                }),
            });
        })
        .detach();
    }

    /// "Always for this sender" (or domain): count the stored threads in no
    /// project that the rule adds, and ask when there are any.
    pub fn offer_rule(&mut self, pattern: String, project: String, cx: &mut Context<Self>) {
        let p = pattern.clone();
        let task = self.db.read(cx, move |c| rules::stored_threads(c, &p));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(threads) if threads.is_empty() => this.save_rule(pattern, project, threads, cx),
                Ok(_) if this.overlay_open() => {}
                Ok(threads) => {
                    this.push_overlay(Overlay::RuleConfirm { pattern, project, threads }, cx)
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Reading the sender's mail failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Save a confirmed rule and put `threads` (stored mail of the sender) in
    /// the project, with undo for the threads.
    pub fn save_rule(
        &mut self,
        pattern: String,
        project: String,
        thread_ids: Vec<i64>,
        cx: &mut Context<Self>,
    ) {
        let (p, name) = (pattern.clone(), project.clone());
        let task = self.db.read(cx, move |c| rules::set_rule(c, &p, Some(&name)));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let done = format!("New mail from {} goes to {project}", rule_who(&pattern));
                match result {
                    Err(e) => cx.emit(StateEvent::ActionFailed {
                        text: format!("Saving the rule failed: {e}").into(),
                    }),
                    Ok(_) if thread_ids.is_empty() => cx.emit(StateEvent::Notice { text: done.into() }),
                    Ok(_) => {
                        let text = format!("{done}. Added {}", threads(thread_ids.len()));
                        let kind = ActionKind::SetProject { name: Some(project) };
                        this.apply(kind, thread_ids, Some(text.into()), cx)
                    }
                }
            });
        })
        .detach();
    }

    /// Remove the rule for a sender or domain. Threads stay in the project.
    pub fn stop_rule(&mut self, pattern: String, cx: &mut Context<Self>) {
        let p = pattern.clone();
        let task = self.db.read(cx, move |c| rules::set_rule(c, &p, None));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(project) => cx.emit(StateEvent::Notice {
                    text: format!(
                        "New mail from {} no longer goes to {}",
                        rule_who(&pattern),
                        project.unwrap_or_default()
                    )
                    .into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Removing the rule failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// × on a suggestion: no more project suggestions for this sender.
    pub fn suggest_off(&mut self, email: String, cx: &mut Context<Self>) {
        let task = self.db.read(cx, move |c| rules::suggest_off(c, &email));
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(StateEvent::ActionFailed {
                        text: format!("Saving the choice failed: {e}").into(),
                    })
                });
            }
        })
        .detach();
    }

    /// Open the rule picker for the sender of a thread.
    pub fn pick_rule(&mut self, thread_id: i64, cx: &mut Context<Self>) {
        let task = self.db.read(cx, move |c| {
            let Some(email) = read::thread_sender(c, thread_id)?.map(|s| s.email) else {
                return Ok(None);
            };
            let project: Option<String> =
                c.query_row("SELECT project FROM threads WHERE id = ?1", [thread_id], |r| r.get(0))?;
            let active = rules::active_projects(c)?;
            let domain = own_domain(&email).map(str::to_owned);
            let domain_rule = match &domain {
                Some(d) => rules::rule_for(c, d)?,
                None => None,
            };
            Ok(Some(RuleInfo {
                sender_rule: rules::rule_for(c, &email)?,
                project: project.and_then(|p| active.get(&project_key(&p)).cloned()),
                email,
                domain,
                domain_rule,
            }))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(_)) if this.overlay_open() => {}
                Ok(Some(info)) => this.push_overlay(Overlay::RulePicker(info), cx),
                Ok(None) => cx.emit(StateEvent::Notice {
                    text: "No received mail in this thread".into(),
                }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Reading the sender failed: {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Turn a regular label into a project by renaming it to `Projects/<name>`.
    pub fn make_label_project(
        &mut self,
        account_id: i64,
        label_key: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let old_key = label_key.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.make_label_project(account_id, label_key).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(new_key) => {
                    // Drop any stale in-flight reload before switching view.
                    this.labels_reload = None;
                    this.reload_accounts(cx);
                    if this.nav.view.label_key == old_key {
                        this.navigate(
                            Nav {
                                view: View {
                                    label_key: new_key,
                                    account_id: None,
                                },
                                title: name.clone().into(),
                            },
                            cx,
                        );
                    }
                    cx.emit(StateEvent::Notice {
                        text: format!("Made {name} a project").into(),
                    });
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Make project failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// Rename a project across every account that has it.
    pub fn rename_project(&mut self, old_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let trimmed = name.trim().to_owned();
        let prev_key = old_key.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.rename_project(old_key, name).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(new_key) => {
                    // Drop any stale in-flight reload before switching view.
                    this.labels_reload = None;
                    this.reload_accounts(cx);
                    if this.nav.view.label_key == prev_key {
                        let account_id = this.nav.view.account_id;
                        this.navigate(
                            Nav {
                                view: View {
                                    label_key: new_key,
                                    account_id,
                                },
                                title: trimmed.clone().into(),
                            },
                            cx,
                        );
                    }
                    cx.emit(StateEvent::Notice {
                        text: format!("Renamed project to {trimmed}").into(),
                    });
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Rename project failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    /// End a project (hide from navigation and pickers, threads keep label) or reopen it.
    pub fn set_project_ended(
        &mut self,
        project_key: String,
        name: String,
        ended: bool,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let done = if ended {
            format!("Ended project {name}. Ctrl+K opens it again")
        } else {
            format!("Reopened project {name}")
        };
        let change = async move { engine.set_project_ended(project_key, ended).await };
        self.change_label(
            change,
            done,
            if ended { "End project" } else { "Reopen project" },
            cx,
        );
    }

    /// Count the threads of a project across all accounts, then ask.
    pub fn confirm_delete_project(&mut self, project_key: String, name: String, cx: &mut Context<Self>) {
        let key = project_key.clone();
        let task = self.db.read(cx, move |c| {
            c.query_row("SELECT count(*) FROM thread_labels WHERE label_key = ?1", [&key], |r| {
                r.get::<_, i64>(0)
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(_) if this.overlay_open() => {}
                Ok(n) => {
                    let threads = n as usize;
                    this.push_overlay(
                        Overlay::ProjectDeleteConfirm {
                            project_key,
                            name,
                            threads,
                        },
                        cx,
                    )
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Delete project failed. {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Delete a project the user confirmed, across every account. No mail is deleted.
    pub fn delete_project(&mut self, project_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let change = async move { engine.delete_project(project_key).await };
        self.change_label(
            change,
            format!("Deleted project {name}. The mail stays"),
            "Delete project",
            cx,
        );
    }
}

/// Short: the toast sits over a list that can be 280 px wide.
fn group_text(pattern: &str, group: Option<InboxGroup>, moved: usize) -> SharedString {
    let to = group.map_or("automatic", InboxGroup::name);
    let moved = match moved {
        0 => String::new(),
        1 => " · 1 thread".into(),
        n => format!(" · {n} threads"),
    };
    format!("{pattern} → {to}{moved}").into()
}
