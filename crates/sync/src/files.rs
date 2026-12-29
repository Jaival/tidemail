//! Files attached in compose (ADR 0004, slice 7). Each file is copied to
//! `<data>\outbox\<draft key>\<n>\<name>` when it is attached (or, for a
//! forward and a Gmail draft, when its bytes arrive), so the draft and the
//! queued send never depend on the original staying where it was. The
//! draft row lists them in `draft_attachments`; the send builder reads the
//! copies. Folders of drafts that are gone are deleted by `sweep`, and so are
//! the downloaded attachments of deleted accounts.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use tidemail_db::rusqlite::{params, Connection};
use tidemail_db::types::OutgoingAttachment;
use tidemail_gmail::compose::{mime_for, AttachmentPart};

use crate::{Error, Result};

/// Gmail's limit for what you attach (the message itself may be ~35 MB).
pub const MAX_TOTAL: i64 = 25 * 1024 * 1024;

const OUTBOX: &str = "outbox";

fn too_big() -> Error {
    Error::Invalid("Attachments are over 25 MB (Gmail's limit)".into())
}

pub(crate) fn check_total(list: &[OutgoingAttachment]) -> Result<()> {
    match list.iter().map(|a| a.size).sum::<i64>() > MAX_TOTAL {
        true => Err(too_big()),
        false => Ok(()),
    }
}

/// The folder of draft `key`. Keys are made by `new_draft_key` (hex and
/// `-`); anything else would leave the outbox folder.
fn draft_dir(base: &Path, key: &str) -> Result<PathBuf> {
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(Error::Invalid(format!("bad draft key {key:?}")));
    }
    Ok(base.join(OUTBOX).join(key))
}

/// A new empty folder `<draft>\<n>` for one file (two files may share a name).
fn new_slot(base: &Path, key: &str) -> Result<PathBuf> {
    let dir = draft_dir(base, key)?;
    std::fs::create_dir_all(&dir)?;
    for n in 0u32.. {
        let slot = dir.join(n.to_string());
        match std::fs::create_dir(&slot) {
            Ok(()) => return Ok(slot),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!("u32 slots")
}

/// Copy the file at `src` into draft `key`.
pub(crate) fn copy_in(base: &Path, key: &str, src: &Path) -> Result<OutgoingAttachment> {
    let meta = std::fs::metadata(src)?;
    if !meta.is_file() {
        return Err(Error::Invalid(format!("{} is not a file", src.display())));
    }
    if meta.len() as i64 > MAX_TOTAL {
        return Err(too_big());
    }
    let filename = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let path = new_slot(base, key)?.join(tidemail_render::safe_filename(&filename));
    let size = std::fs::copy(src, &path)? as i64;
    Ok(OutgoingAttachment {
        mime_type: mime_for(&filename).into(),
        filename,
        size,
        path: path.to_string_lossy().into_owned(),
    })
}

/// Write `data` as a file of draft `key` (forwarded or imported files).
pub(crate) fn write_in(
    base: &Path,
    key: &str,
    filename: &str,
    mime_type: &str,
    data: &[u8],
) -> Result<OutgoingAttachment> {
    let path = new_slot(base, key)?.join(tidemail_render::safe_filename(filename));
    std::fs::write(&path, data)?;
    Ok(OutgoingAttachment {
        filename: filename.into(),
        mime_type: match mime_type {
            "" => mime_for(filename).into(),
            m => m.into(),
        },
        size: data.len() as i64,
        path: path.to_string_lossy().into_owned(),
    })
}

/// Bytes of each file, for the send builder. A copy that is gone is
/// `Error::Invalid` (the draft stays local, a send is refused).
pub(crate) fn read_all(list: &[OutgoingAttachment]) -> Result<Vec<Vec<u8>>> {
    check_total(list)?;
    list.iter()
        .map(|a| {
            std::fs::read(&a.path)
                .map_err(|e| Error::Invalid(format!("{} cannot be read: {e}", a.filename)))
        })
        .collect()
}

pub(crate) fn parts<'a>(list: &'a [OutgoingAttachment], data: &'a [Vec<u8>]) -> Vec<AttachmentPart<'a>> {
    list.iter()
        .zip(data)
        .map(|(a, d)| AttachmentPart {
            filename: &a.filename,
            mime_type: &a.mime_type,
            data: d,
        })
        .collect()
}

/// Replace the file rows of a draft.
pub(crate) fn store(conn: &Connection, draft_id: i64, list: &[OutgoingAttachment]) -> Result<()> {
    conn.prepare_cached("DELETE FROM draft_attachments WHERE draft_id = ?1")?
        .execute([draft_id])?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO draft_attachments (draft_id, position, filename, mime_type, size, path) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for (i, a) in list.iter().enumerate() {
        insert.execute(params![draft_id, i as i64, a.filename, a.mime_type, a.size, a.path])?;
    }
    Ok(())
}

pub(crate) fn load(conn: &Connection, draft_id: i64) -> Result<Vec<OutgoingAttachment>> {
    Ok(conn
        .prepare_cached(
            "SELECT filename, mime_type, size, path FROM draft_attachments \
             WHERE draft_id = ?1 ORDER BY position",
        )?
        .query_map([draft_id], |r| {
            Ok(OutgoingAttachment {
                filename: r.get(0)?,
                mime_type: r.get(1)?,
                size: r.get(2)?,
                path: r.get(3)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?)
}

/// Delete the folders of drafts and accounts that no longer exist. A file
/// that is open stays until the next sweep. `fresh`: keys that got files this
/// session but have no row yet (compose saves 500 ms later).
pub(crate) fn sweep(base: &Path, conn: &Connection, fresh: &HashSet<String>) -> Result<()> {
    let mut draft = conn.prepare_cached("SELECT 1 FROM drafts WHERE key = ?1")?;
    sweep_dir(&base.join(OUTBOX), |key| Ok(fresh.contains(key) || draft.exists([key])?))?;
    let mut account = conn.prepare_cached("SELECT 1 FROM accounts WHERE id = ?1")?;
    sweep_dir(&tidemail_render::attachments_dir(base), |id| Ok(account.exists([id])?))
}

fn sweep_dir(dir: &Path, mut keep: impl FnMut(&str) -> Result<bool>) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if keep(&entry.file_name().to_string_lossy())? {
            continue;
        }
        if let Err(e) = std::fs::remove_dir_all(entry.path()) {
            eprintln!("tidemail-sync: {} not deleted: {e}", entry.path().display());
        }
    }
    Ok(())
}
