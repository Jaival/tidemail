//! Labels: create, rename, hide, delete.

use gpui_kit::Context;
use tidemail_db::types::ActionKind;

use super::{AppState, Overlay, StateEvent};
use crate::format;

impl AppState {
    /// Create a label in the thread's account (in Gmail too), then put the
    /// thread in it.
    pub fn create_label(&mut self, thread_id: i64, account_id: i64, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.create_label(account_id, name.clone()).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(label_key) => {
                    let text = format!("Added label {}", name.trim()).into();
                    this.apply(ActionKind::AddLabel { label_key }, vec![thread_id], Some(text), cx)
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Create label failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }

    pub fn rename_label(&mut self, account_id: i64, label_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let done = format!("Renamed label to {}", name.trim());
        let change = async move { engine.rename_label(account_id, label_key, name).await };
        self.change_label(change, done, "Rename label", cx);
    }

    /// Hide a label from the sidebar (and Gmail's label list), or show it.
    pub fn set_label_hidden(&mut self, account_id: i64, label_key: String, name: String, hidden: bool, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let done = if hidden {
            format!("Hid label {name}. Go to label (g l) still opens it")
        } else {
            format!("Label {name} is in the sidebar again")
        };
        let change = async move { engine.set_label_hidden(account_id, label_key, hidden).await };
        self.change_label(change, done, if hidden { "Hide label" } else { "Show label" }, cx);
    }

    /// Count the threads of a label, then ask.
    pub fn confirm_delete_label(&mut self, account_id: i64, label_key: String, name: String, cx: &mut Context<Self>) {
        let key = label_key.clone();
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
                    this.push_overlay(Overlay::LabelDeleteConfirm { account_id, label_key, name, threads }, cx)
                }
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("Delete label failed. {e}").into(),
                }),
            });
        })
        .detach();
    }

    /// Delete a label the user confirmed, in Gmail too. No mail is deleted.
    pub fn delete_label(&mut self, account_id: i64, label_key: String, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let change = async move { engine.delete_label(account_id, label_key).await };
        self.change_label(change, format!("Deleted label {name}. The mail stays"), "Delete label", cx);
    }

    /// Run a label change; a notice when it is done, the error when not.
    /// The engine's `data_changed` reloads the labels.
    pub(super) fn change_label(
        &mut self,
        change: impl std::future::Future<Output = tidemail_sync::Result<()>> + 'static,
        done: String,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = change.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(()) => cx.emit(StateEvent::Notice { text: done.into() }),
                Err(e) => cx.emit(StateEvent::ActionFailed {
                    text: format!("{what} failed. {}", format::user_error(&e)).into(),
                }),
            });
        })
        .detach();
    }
}
