//! Label changes made in Tidemail: create, rename, hide, delete. Online only:
//! Gmail first, then the local row from Gmail's answer.

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};

use crate::api::GmailApi;
use crate::{store, Error, Inner, Result};

impl Inner {
    /// API handle; a signed-out account (mail kept, read-only) is refused.
    fn labels_api(&self, conn: &Connection, account_id: i64) -> Result<std::sync::Arc<dyn GmailApi>> {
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
        let key = store::put_label(&self.fg(), account_id, &label)?;
        self.notifier.data_changed(Vec::new(), vec![key.clone()]);
        Ok(key)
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
        let key = store::put_label(&self.fg(), account_id, &label)?;
        self.notifier.data_changed(Vec::new(), vec![key]);
        Ok(())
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
        let key = store::put_label(&self.fg(), account_id, &label)?;
        self.notifier.data_changed(Vec::new(), vec![key]);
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
        let threads = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            // Sync may have removed it meanwhile (a deleted label is not listed).
            let threads = match user_label(&tx, account_id, label_key) {
                Ok((row, _)) => store::remove_label(&tx, row)?,
                Err(Error::NotFound(_)) => Vec::new(),
                Err(e) => return Err(e),
            };
            tx.commit()?;
            threads
        };
        self.notifier.data_changed(threads, vec![label_key.to_owned()]);
        Ok(())
    }
}

/// Trimmed, not empty.
fn valid_name(name: &str) -> Result<&str> {
    match name.trim() {
        "" => Err(Error::Invalid("Type a name for the label.".into())),
        n => Ok(n),
    }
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
