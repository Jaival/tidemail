//! Events from background threads (sync engine, tray, second launch) to the UI thread.

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use tidemail_db::types::SyncStatus;

#[derive(Debug)]
pub enum AppEvent {
    DataChanged {
        thread_ids: Vec<i64>,
        label_keys: Vec<String>,
    },
    StatusChanged(SyncStatus),
    /// A queued message was sent (`true`) or failed for good.
    SendFinished(bool),
    /// Unread mail just arrived in an inbox (one poll of one account).
    NewMail(Vec<tidemail_sync::NewMail>),
    /// A click on a new-mail notification: show the window and this thread.
    OpenThread(i64),
    ShowWindow,
    Quit,
}

#[derive(Clone)]
pub struct EventTx(UnboundedSender<AppEvent>);

impl EventTx {
    pub fn send(&self, event: AppEvent) {
        // Fails only after the UI has shut down.
        let _ = self.0.unbounded_send(event);
    }
}

pub fn channel() -> (EventTx, UnboundedReceiver<AppEvent>) {
    let (tx, rx) = unbounded();
    (EventTx(tx), rx)
}

impl tidemail_sync::Notifier for EventTx {
    fn data_changed(&self, thread_ids: Vec<i64>, label_keys: Vec<String>) {
        self.send(AppEvent::DataChanged {
            thread_ids,
            label_keys,
        });
    }
    fn status_changed(&self, status: SyncStatus) {
        self.send(AppEvent::StatusChanged(status));
    }
    fn send_finished(&self, outcome: tidemail_sync::SendOutcome) {
        self.send(AppEvent::SendFinished(
            outcome == tidemail_sync::SendOutcome::Sent,
        ));
    }
    fn new_mail(&self, mail: Vec<tidemail_sync::NewMail>) {
        self.send(AppEvent::NewMail(mail));
    }
}
