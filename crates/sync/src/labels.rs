//! Label and project changes made in Tidemail: create, rename, hide/end,
//! delete, and turning a label into a project. Label edits are online only
//! (Gmail first, then local DB); projects also handle offline-created `local-`
//! labels waiting in the action queue.

use std::collections::BTreeSet;
use std::sync::Arc;

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{is_local_label, project_key, project_label_name, project_name};
use tidemail_db::write;

use crate::api::{GmailApi, RemoteLabel};
use crate::{actions, store, Error, Inner, Result};

/// The label of a project in one account. Without its Gmail id, which can
/// change while Gmail answers for another account: see [`label_ids`].
pub(crate) struct ProjectRow {
    row_id: i64,
    account_id: i64,
    /// Gmail does not have it yet, it waits in the action queue.
    local: bool,
    name: String,
}

/// What a change to a project touched, over all its accounts.
#[derive(Default)]
pub(crate) struct Changed {
    threads: BTreeSet<i64>,
    keys: BTreeSet<String>,
}

impl Changed {
    fn add(&mut self, threads: Vec<i64>, keys: Vec<String>) {
        self.threads.extend(threads);
        self.keys.extend(keys);
    }
}

impl Inner {
    /// API handle; a signed-out account (mail kept, read-only) is refused.
    fn labels_api(&self, conn: &Connection, account_id: i64) -> Result<Arc<dyn GmailApi>> {
        Inner::check_signed_in(conn, account_id)?;
        Ok(self.api_for(conn, account_id)?)
    }

    /// Store a label as Gmail has it after a change.
    fn store_label(&self, account_id: i64, label: &RemoteLabel) -> Result<store::PutLabel> {
        let mut conn = self.fg();
        let tx = conn.transaction()?;
        let put = store::put_label(&tx, account_id, label)?;
        tx.commit()?;
        Ok(put)
    }

    /// Remove a deleted label here. Returns the threads that had it and the
    /// keys that changed.
    fn forget_label(&self, account_id: i64, label_key: &str) -> Result<(Vec<i64>, Vec<String>)> {
        let mut conn = self.fg();
        let tx = conn.transaction()?;
        // Sync may have removed it meanwhile (a deleted label is not listed).
        let (threads, mut keys) = match user_label(&tx, account_id, label_key) {
            Ok((row, gmail_id)) => {
                if is_local_label(&gmail_id) {
                    actions::strip_queued_label(&tx, account_id, &gmail_id)?;
                }
                store::remove_label(&tx, row)?
            }
            Err(Error::NotFound(_)) => (Vec::new(), Vec::new()),
            Err(e) => return Err(e),
        };
        tx.commit()?;
        keys.push(label_key.to_owned());
        Ok((threads, keys))
    }

    /// Create a user label; returns its key.
    pub(crate) async fn create_label(&self, account_id: i64, name: &str) -> Result<String> {
        let name = valid_name(name)?;
        let api = {
            let conn = self.fg();
            refuse_taken(&conn, account_id, name, None)?;
            self.labels_api(&conn, account_id)?
        };
        let label = api.labels_create(name).await?;
        let put = self.store_label(account_id, &label)?;
        self.notifier.data_changed(put.threads, put.keys);
        Ok(put.key)
    }

    /// Rename a user label. A name another label has is refused.
    pub(crate) async fn rename_label(
        &self,
        account_id: i64,
        label_key: &str,
        name: &str,
    ) -> Result<()> {
        let name = valid_name(name)?;
        let (api, gmail_id) = {
            let conn = self.fg();
            let (row, gmail_id) = user_label(&conn, account_id, label_key)?;
            refuse_taken(&conn, account_id, name, Some(row))?;
            (self.labels_api(&conn, account_id)?, gmail_id)
        };
        let label = api.labels_patch(&gmail_id, Some(name), None).await?;
        let put = self.store_label(account_id, &label)?;
        self.notifier.data_changed(put.threads, put.keys);
        Ok(())
    }

    /// Turn a regular user label into a project by renaming it to
    /// `Projects/<name>` (and unhiding it if hidden), so its mail and Gmail
    /// filters stay. Returns the new project key (`p:<lowercase name>`).
    pub(crate) async fn make_label_project(
        &self,
        account_id: i64,
        label_key: &str,
    ) -> Result<String> {
        let (api, gmail_id, target_name, new_key, hidden) = {
            let conn = self.fg();
            let (row, gmail_id, name, hidden): (i64, String, String, bool) = conn
                .prepare_cached(
                    "SELECT id, gmail_id, name, hidden FROM labels \
                     WHERE account_id = ?1 AND label_key = ?2 AND is_system = 0",
                )?
                .query_row(params![account_id, label_key], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()?
                .ok_or_else(|| Error::NotFound(format!("label {label_key}")))?;
            if project_name(&name).is_some() {
                return Err(Error::Invalid(format!("\"{name}\" is already a project.")));
            }
            let clean = valid_project_name(&name)?;
            let target_name = project_label_name(clean);
            refuse_taken(&conn, account_id, &target_name, Some(row))?;
            let api = self.labels_api(&conn, account_id)?;
            (api, gmail_id, target_name, project_key(clean), hidden)
        };
        let unhide = hidden.then_some(false);
        let label = api.labels_patch(&gmail_id, Some(&target_name), unhide).await?;
        let put = self.store_label(account_id, &label)?;
        self.notifier.data_changed(put.threads, put.keys);
        Ok(new_key)
    }

    /// Hide a user label from the label list (here and in Gmail), or show it.
    pub(crate) async fn set_label_hidden(
        &self,
        account_id: i64,
        label_key: &str,
        hidden: bool,
    ) -> Result<()> {
        let (api, (_, gmail_id)) = {
            let conn = self.fg();
            let label = user_label(&conn, account_id, label_key)?;
            (self.labels_api(&conn, account_id)?, label)
        };
        let label = api.labels_patch(&gmail_id, None, Some(hidden)).await?;
        let put = self.store_label(account_id, &label)?;
        self.notifier.data_changed(put.threads, put.keys);
        Ok(())
    }

    /// Delete a user label in Gmail and here. Its mail stays; its threads
    /// lose only this label.
    pub(crate) async fn delete_label(&self, account_id: i64, label_key: &str) -> Result<()> {
        let (api, gmail_id) = {
            let conn = self.fg();
            let (_, gmail_id) = user_label(&conn, account_id, label_key)?;
            (self.labels_api(&conn, account_id)?, gmail_id)
        };
        api.labels_delete(&gmail_id).await?;
        let (threads, keys) = self.forget_label(account_id, label_key)?;
        self.notifier.data_changed(threads, keys);
        Ok(())
    }

    /// The labels of project `key` in every account, the ones Gmail has first:
    /// only their change can fail. Refused when an account is signed out.
    pub(crate) fn project_labels(&self, conn: &Connection, key: &str) -> Result<Vec<ProjectRow>> {
        let mut rows = project_rows(conn, key)?;
        if rows.is_empty() {
            return Err(Error::NotFound(format!("project {key}")));
        }
        for r in rows.iter().filter(|r| !r.local) {
            self.labels_api(conn, r.account_id)?;
        }
        rows.sort_by_key(|r| r.local);
        Ok(rows)
    }

    /// Rename (`name`), or end and reopen (`hidden`), one label of a project:
    /// in Gmail first, then here. Only here while Gmail does not have it.
    pub(crate) async fn patch_project_label(
        &self,
        r: &ProjectRow,
        name: Option<&str>,
        hidden: Option<bool>,
        changed: &mut Changed,
    ) -> Result<()> {
        let (api, gmail_id) = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            let (gmail_id, key) = label_ids(&tx, r)?;
            if is_local_label(&gmail_id) {
                tx.prepare_cached(
                    "UPDATE labels SET name = coalesce(?2, name), hidden = coalesce(?3, hidden) \
                     WHERE id = ?1",
                )?
                .execute(params![r.row_id, name, hidden])?;
                let threads = store::label_threads(&tx, r.row_id)?;
                for t in &threads {
                    write::recompute_thread(&tx, *t)?;
                }
                tx.commit()?;
                changed.add(threads, vec![key]);
                return Ok(());
            }
            (self.labels_api(&tx, r.account_id)?, gmail_id)
        };
        let label = api.labels_patch(&gmail_id, name, hidden).await?;
        let put = self.store_label(r.account_id, &label)?;
        changed.add(put.threads, put.keys);
        Ok(())
    }

    fn project_changed(&self, changed: Changed) {
        self.notifier
            .data_changed(changed.threads.into_iter().collect(), changed.keys.into_iter().collect());
    }

    /// Rename a project (`Projects/<old>` -> `Projects/<name>`) in every
    /// account that has it, or in none. Refuses a name another project or
    /// label has. Returns the new project key (`p:<lowercase name>`).
    pub(crate) async fn rename_project(&self, old_key: &str, name: &str) -> Result<String> {
        let clean = valid_project_name(name)?;
        let new_key = project_key(clean);
        let new_name = project_label_name(clean);
        let labels = {
            let conn = self.fg();
            let labels = self.project_labels(&conn, old_key)?;
            if new_key != old_key && !project_rows(&conn, &new_key)?.is_empty() {
                return Err(Error::Invalid(format!("A project named \"{clean}\" exists.")));
            }
            for r in &labels {
                refuse_taken(&conn, r.account_id, &new_name, Some(r.row_id))?;
            }
            labels
        };
        let mut changed = Changed::default();
        changed.add(vec![], vec![old_key.to_owned(), new_key.clone()]);
        let mut result = Ok(());
        for (i, label) in labels.iter().enumerate() {
            result = self.patch_project_label(label, Some(&new_name), None, &mut changed).await;
            if result.is_err() {
                // Back to the old name: half renamed, it would be two projects,
                // and a new try would be refused because the new name exists.
                // Also the one that failed: Gmail may have renamed it and only
                // the answer was lost.
                for label in &labels[..=i] {
                    let old_name = Some(label.name.as_str());
                    if let Err(e) = self.patch_project_label(label, old_name, None, &mut changed).await {
                        eprintln!("tidemail-sync: project rename not taken back: {e}");
                    }
                }
                break;
            }
        }
        self.project_changed(changed);
        result?;
        tidemail_db::rules::rename_project(&self.fg(), old_key, clean)?;
        Ok(new_key)
    }

    /// End a project (`labelListVisibility = labelHide`) or reopen it across
    /// every account that has it. Its threads keep the label.
    pub(crate) async fn set_project_ended(&self, key: &str, ended: bool) -> Result<()> {
        let labels = self.project_labels(&self.fg(), key)?;
        let mut changed = Changed::default();
        changed.add(vec![], vec![key.to_owned()]);
        let mut result = Ok(());
        for label in &labels {
            result = self.patch_project_label(label, None, Some(ended), &mut changed).await;
            if result.is_err() {
                break;
            }
        }
        self.project_changed(changed);
        result
    }

    /// Delete a project's `Projects/<name>` label in every account that has it.
    /// Mail stays; its threads lose only this project.
    pub(crate) async fn delete_project(&self, key: &str) -> Result<()> {
        let labels = self.project_labels(&self.fg(), key)?;
        let mut changed = Changed::default();
        changed.add(vec![], vec![key.to_owned()]);
        let mut result = Ok(());
        for label in &labels {
            result = self.delete_project_label(label, &mut changed).await;
            if result.is_err() {
                break;
            }
        }
        self.project_changed(changed);
        result?;
        Ok(tidemail_db::rules::delete_project(&self.fg(), key)?)
    }

    async fn delete_project_label(&self, r: &ProjectRow, changed: &mut Changed) -> Result<()> {
        let (api, gmail_id, key) = {
            let conn = self.fg();
            let (gmail_id, key) = label_ids(&conn, r)?;
            let api = match is_local_label(&gmail_id) {
                true => None,
                false => Some(self.labels_api(&conn, r.account_id)?),
            };
            (api, gmail_id, key)
        };
        if let Some(api) = api {
            api.labels_delete(&gmail_id).await?;
        }
        let (threads, keys) = self.forget_label(r.account_id, &key)?;
        changed.add(threads, keys);
        Ok(())
    }
}

/// All `labels` rows across all accounts belonging to project `key` (`p:<lower>`).
fn project_rows(conn: &Connection, key: &str) -> Result<Vec<ProjectRow>> {
    let mut rows: Vec<ProjectRow> = conn
        .prepare_cached(
            "SELECT id, account_id, gmail_id, name FROM labels \
             WHERE is_system = 0 AND name LIKE 'Projects/%' ORDER BY account_id, id",
        )?
        .query_map([], |r| {
            Ok(ProjectRow {
                row_id: r.get(0)?,
                account_id: r.get(1)?,
                local: is_local_label(&r.get::<_, String>(2)?),
                name: r.get(3)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    rows.retain(|r| project_name(&r.name).is_some_and(|p| project_key(p) == key));
    Ok(rows)
}

/// Gmail id and key that a project's label has now. A `local-` label gets its
/// real ones when the action queue creates it in Gmail.
fn label_ids(conn: &Connection, r: &ProjectRow) -> Result<(String, String)> {
    conn.prepare_cached("SELECT gmail_id, label_key FROM labels WHERE id = ?1")?
        .query_row([r.row_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("label {}", r.name)))
}

/// Trimmed, not empty.
fn valid_name(name: &str) -> Result<&str> {
    match name.trim() {
        "" => Err(Error::Invalid("Type a name for the label.".into())),
        n => Ok(n),
    }
}

/// Trimmed, not empty, no leading/trailing or empty path segments.
pub(crate) fn valid_project_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('/') || name.ends_with('/') || name.contains("//") {
        return Err(Error::Invalid("Type a valid name for the project.".into()));
    }
    Ok(name)
}

/// Row id and Gmail id of a user label of this account.
fn user_label(conn: &Connection, account_id: i64, label_key: &str) -> Result<(i64, String)> {
    conn.prepare_cached(
        "SELECT id, gmail_id FROM labels WHERE account_id = ?1 AND label_key = ?2 AND is_system = 0",
    )?
    .query_row(params![account_id, label_key], |r| Ok((r.get(0)?, r.get(1)?)))
    .optional()?
    .ok_or_else(|| Error::NotFound(format!("label {label_key}")))
}

/// Refuse a name another label of the account has (case does not count, as
/// in Gmail). `except`: the label being renamed.
fn refuse_taken(conn: &Connection, account_id: i64, name: &str, except: Option<i64>) -> Result<()> {
    let names: Vec<(i64, String)> = conn
        .prepare_cached("SELECT id, name FROM labels WHERE account_id = ?1")?
        .query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let lower = name.to_lowercase();
    if names.iter().any(|(id, n)| Some(*id) != except && n.to_lowercase() == lower) {
        return Err(Error::Invalid(format!("A label named \"{name}\" exists.")));
    }
    Ok(())
}
