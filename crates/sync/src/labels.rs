//! Label and project changes made in Tidemail: create, rename, hide/end,
//! delete, and turning a label into a project. Label edits are online only
//! (Gmail first, then local DB); projects also handle offline-created `local-`
//! labels waiting in the action queue.

use std::collections::BTreeSet;
use std::sync::Arc;

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{is_local_label, project_key, project_label_name, project_name};
use tidemail_db::write;

use crate::api::GmailApi;
use crate::{actions, store, Error, Inner, Result};

struct ProjectRow {
    row_id: i64,
    account_id: i64,
    gmail_id: String,
    label_key: String,
}

impl Inner {
    /// API handle; a signed-out account (mail kept, read-only) is refused.
    fn labels_api(&self, conn: &Connection, account_id: i64) -> Result<Arc<dyn GmailApi>> {
        Inner::check_signed_in(conn, account_id)?;
        Ok(self.api_for(conn, account_id)?)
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
        let put = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            let put = store::put_label(&tx, account_id, &label)?;
            tx.commit()?;
            put
        };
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
        let put = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            let put = store::put_label(&tx, account_id, &label)?;
            tx.commit()?;
            put
        };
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
        let put = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            let put = store::put_label(&tx, account_id, &label)?;
            tx.commit()?;
            put
        };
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
        let put = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            let put = store::put_label(&tx, account_id, &label)?;
            tx.commit()?;
            put
        };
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
        let (threads, mut keys) = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            // Sync may have removed it meanwhile (a deleted label is not listed).
            let res = match user_label(&tx, account_id, label_key) {
                Ok((row, _)) => store::remove_label(&tx, row)?,
                Err(Error::NotFound(_)) => (Vec::new(), Vec::new()),
                Err(e) => return Err(e),
            };
            tx.commit()?;
            res
        };
        keys.push(label_key.to_owned());
        self.notifier.data_changed(threads, keys);
        Ok(())
    }

    /// Rename a project (`Projects/<old>` -> `Projects/<name>`) across every
    /// account that has it. Refuses a name another project or label has.
    /// Returns the new project key (`p:<lowercase name>`).
    pub(crate) async fn rename_project(&self, old_key: &str, name: &str) -> Result<String> {
        let clean = valid_project_name(name)?;
        let new_key = project_key(clean);
        let new_label_name = project_label_name(clean);
        let plan: Vec<(ProjectRow, Option<Arc<dyn GmailApi>>)> = {
            let conn = self.fg();
            let rows = project_rows(&conn, old_key)?;
            if rows.is_empty() {
                return Err(Error::NotFound(format!("project {old_key}")));
            }
            if new_key != old_key && !project_rows(&conn, &new_key)?.is_empty() {
                return Err(Error::Invalid(format!("A project named \"{clean}\" exists.")));
            }
            let mut plan = Vec::with_capacity(rows.len());
            for r in rows {
                refuse_taken(&conn, r.account_id, &new_label_name, Some(r.row_id))?;
                let api = if is_local_label(&r.gmail_id) {
                    None
                } else {
                    Some(self.labels_api(&conn, r.account_id)?)
                };
                plan.push((r, api));
            }
            plan
        };
        let mut threads = BTreeSet::new();
        let mut keys = BTreeSet::from([old_key.to_owned(), new_key.clone()]);
        let mut err = None;
        for (r, api) in plan {
            match api {
                Some(api) => match api.labels_patch(&r.gmail_id, Some(&new_label_name), None).await {
                    Ok(label) => {
                        let mut conn = self.fg();
                        let tx = conn.transaction()?;
                        let put = store::put_label(&tx, r.account_id, &label)?;
                        tx.commit()?;
                        threads.extend(put.threads);
                        keys.extend(put.keys);
                    }
                    Err(e) => {
                        err = Some(Error::Api(e));
                        break;
                    }
                },
                None => {
                    let mut conn = self.fg();
                    let tx = conn.transaction()?;
                    tx.prepare_cached("UPDATE labels SET name = ?2 WHERE id = ?1")?
                        .execute(params![r.row_id, new_label_name])?;
                    let ts = store::label_threads(&tx, r.row_id)?;
                    for t in &ts {
                        write::recompute_thread(&tx, *t)?;
                    }
                    tx.commit()?;
                    threads.extend(ts);
                    keys.insert(r.label_key);
                }
            }
        }
        self.notifier
            .data_changed(threads.into_iter().collect(), keys.into_iter().collect());
        match err {
            Some(e) => Err(e),
            None => {
                tidemail_db::rules::rename_project(&self.fg(), old_key, clean)?;
                Ok(new_key)
            }
        }
    }

    /// End a project (`labelListVisibility = labelHide`) or reopen it across
    /// every account that has it. Its threads keep the label.
    pub(crate) async fn set_project_ended(&self, key: &str, ended: bool) -> Result<()> {
        let plan: Vec<(ProjectRow, Option<Arc<dyn GmailApi>>)> = {
            let conn = self.fg();
            let rows = project_rows(&conn, key)?;
            if rows.is_empty() {
                return Err(Error::NotFound(format!("project {key}")));
            }
            let mut plan = Vec::with_capacity(rows.len());
            for r in rows {
                let api = if is_local_label(&r.gmail_id) {
                    None
                } else {
                    Some(self.labels_api(&conn, r.account_id)?)
                };
                plan.push((r, api));
            }
            plan
        };
        let mut threads = BTreeSet::new();
        let mut keys = BTreeSet::from([key.to_owned()]);
        let mut err = None;
        for (r, api) in plan {
            match api {
                Some(api) => match api.labels_patch(&r.gmail_id, None, Some(ended)).await {
                    Ok(label) => {
                        let mut conn = self.fg();
                        let tx = conn.transaction()?;
                        let put = store::put_label(&tx, r.account_id, &label)?;
                        tx.commit()?;
                        threads.extend(put.threads);
                        keys.extend(put.keys);
                    }
                    Err(e) => {
                        err = Some(Error::Api(e));
                        break;
                    }
                },
                None => {
                    let mut conn = self.fg();
                    let tx = conn.transaction()?;
                    tx.prepare_cached("UPDATE labels SET hidden = ?2 WHERE id = ?1")?
                        .execute(params![r.row_id, ended])?;
                    let ts = store::label_threads(&tx, r.row_id)?;
                    for t in &ts {
                        write::recompute_thread(&tx, *t)?;
                    }
                    tx.commit()?;
                    threads.extend(ts);
                    keys.insert(r.label_key);
                }
            }
        }
        self.notifier
            .data_changed(threads.into_iter().collect(), keys.into_iter().collect());
        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Delete a project's `Projects/<name>` label in every account that has it.
    /// Mail stays; its threads lose only this project.
    pub(crate) async fn delete_project(&self, key: &str) -> Result<()> {
        let plan: Vec<(ProjectRow, Option<Arc<dyn GmailApi>>)> = {
            let conn = self.fg();
            let rows = project_rows(&conn, key)?;
            if rows.is_empty() {
                return Err(Error::NotFound(format!("project {key}")));
            }
            let mut plan = Vec::with_capacity(rows.len());
            for r in rows {
                let api = if is_local_label(&r.gmail_id) {
                    None
                } else {
                    Some(self.labels_api(&conn, r.account_id)?)
                };
                plan.push((r, api));
            }
            plan
        };
        let mut threads = BTreeSet::new();
        let mut keys = BTreeSet::from([key.to_owned()]);
        let mut err = None;
        for (r, api) in plan {
            if let Some(api) = api {
                if let Err(e) = api.labels_delete(&r.gmail_id).await {
                    err = Some(Error::Api(e));
                    break;
                }
            }
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            if is_local_label(&r.gmail_id) {
                actions::strip_queued_label(&tx, r.account_id, &r.gmail_id)?;
            }
            let (ts, extra) = match user_label(&tx, r.account_id, &r.label_key) {
                Ok((row, _)) => store::remove_label(&tx, row)?,
                Err(Error::NotFound(_)) => (Vec::new(), Vec::new()),
                Err(e) => return Err(e),
            };
            tx.commit()?;
            threads.extend(ts);
            keys.insert(r.label_key);
            keys.extend(extra);
        }
        self.notifier
            .data_changed(threads.into_iter().collect(), keys.into_iter().collect());
        match err {
            Some(e) => Err(e),
            None => Ok(tidemail_db::rules::delete_project(&self.fg(), key)?),
        }
    }
}

/// All `labels` rows across all accounts belonging to project `key` (`p:<lower>`).
fn project_rows(conn: &Connection, key: &str) -> Result<Vec<ProjectRow>> {
    let rows: Vec<(i64, i64, String, String, String)> = conn
        .prepare_cached(
            "SELECT id, account_id, gmail_id, label_key, name FROM labels \
             WHERE is_system = 0 AND name LIKE 'Projects/%' ORDER BY account_id, id",
        )?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .filter(|(_, _, _, _, name)| project_name(name).is_some_and(|p| project_key(p) == key))
        .map(|(row_id, account_id, gmail_id, label_key, _)| ProjectRow {
            row_id,
            account_id,
            gmail_id,
            label_key,
        })
        .collect())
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
