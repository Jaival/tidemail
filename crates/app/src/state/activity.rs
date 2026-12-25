//! Activity: the jobs of the status line, their buttons, and downloads.

use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use futures::future::{select, Either};
use gpui_kit::Context;
use tidemail_db::types::SyncStatus;

use super::{AppState, StateEvent};
use crate::{
    features::status::{Download, Facts, Fix, Key},
    format,
};

/// How often a running download shows its progress.
const PROGRESS: Duration = Duration::from_millis(200);

impl AppState {
    pub fn on_status(&mut self, status: SyncStatus, cx: &mut Context<Self>) {
        self.status = status;
        cx.emit(StateEvent::StatusChanged);
        self.refresh_activity(cx);
    }

    /// New unread mail in the inbox.
    pub fn on_new_mail(&mut self, n: usize, cx: &mut Context<Self>) {
        self.activity.new_mail(n);
        self.refresh_activity(cx);
    }

    /// Work out what runs. The shell calls it each second: countdowns go on,
    /// and slow work comes up, without a word from the engine.
    pub fn refresh_activity(&mut self, cx: &mut Context<Self>) {
        let facts = Facts {
            status: &self.status,
            accounts: &self.accounts,
            labels: &self.labels,
            downloads: &self.downloads,
        };
        if self.activity.update(facts, tidemail_db::now_ms()) {
            cx.emit(StateEvent::ActivityChanged);
        }
    }

    pub fn toggle_activity(&mut self, cx: &mut Context<Self>) {
        self.activity_open = !self.activity_open;
        cx.emit(StateEvent::OverlaysChanged);
    }

    /// `false`: it is not open.
    pub fn close_activity(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.activity_open;
        if open {
            self.toggle_activity(cx);
        }
        open
    }

    /// The button of a job.
    pub fn run_fix(&mut self, fix: Fix, cx: &mut Context<Self>) {
        cx.emit(StateEvent::FixRun(fix.clone()));
        match fix {
            Fix::Undo(ids) => self.undo(ids, cx),
            Fix::TakeBack(id) | Fix::EditSend(id) => {
                // The message opens in compose.
                self.close_activity(cx);
                self.take_back_send(id, cx);
            }
            Fix::RetrySend(id) => self.engine_write("Retry", cx, move |e| e.retry_send(id)),
            // One that fails does not stop the others.
            Fix::RetryActions(ids) => self.engine_write("Retry", cx, move |e| {
                ids.into_iter().map(|id| e.retry_failed(id)).fold(Ok(()), Result::and)
            }),
            Fix::DismissActions(ids) => self.engine_write("Dismiss", cx, move |e| {
                ids.into_iter().map(|id| e.dismiss_failed(id)).fold(Ok(()), Result::and)
            }),
            Fix::SignIn => self.add_account(cx),
            Fix::SyncNow(id) => self.sync_now(Some(id), cx),
        }
    }

    /// Download an attachment and open it. A file that can run programs is
    /// shown in its folder instead: the user decides, with Mark-of-the-Web.
    pub fn download(&mut self, d: Download, cx: &mut Context<Self>) {
        if self.downloads.iter().any(|other| other.id == d.id) {
            return;
        }
        let (id, engine) = (d.id, self.engine.clone());
        self.downloads.push(d);
        self.refresh_activity(cx);
        cx.spawn(async move |this, cx| {
            let received = Arc::new(AtomicU64::default());
            let mut download = std::pin::pin!(engine.download_attachment(id, received.clone()));
            let result = loop {
                let tick = cx.background_executor().timer(PROGRESS);
                match select(download.as_mut(), tick).await {
                    Either::Left((result, _)) => break result,
                    Either::Right(_) => {
                        let received = received.load(Ordering::Relaxed);
                        let _ = this.update(cx, |this, cx| {
                            if let Some(d) = this.downloads.iter_mut().find(|d| d.id == id) {
                                d.received = received;
                            }
                            this.refresh_activity(cx);
                        });
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(path) if runs_code(&path) => {
                        cx.reveal_path(&path);
                        cx.emit(StateEvent::Notice {
                            text: "This file type can run programs. It is shown in its folder; \
                                   open it only if you trust the sender."
                                .into(),
                        });
                    }
                    Ok(path) => cx.open_with_system(&path),
                    Err(e) => {
                        this.activity.drop_job(Key::Download(id));
                        cx.emit(StateEvent::ActionFailed {
                            text: format!("Download failed. {}", format::user_error(&e)).into(),
                        });
                    }
                }
                this.downloads.retain(|d| d.id != id);
                this.refresh_activity(cx);
            });
        })
        .detach();
    }
}

/// File types Windows runs (or that run code) when opened.
fn runs_code(path: &Path) -> bool {
    const RISKY: &[&str] = &[
        "exe", "com", "scr", "pif", "msi", "msp", "bat", "cmd", "ps1", "psm1", "vbs", "vbe",
        "js", "jse", "wsf", "wsh", "hta", "lnk", "url", "reg", "cpl", "jar", "appref-ms",
        "application", "msc", "scf", "inf", "chm", "iso", "img", "vhd", "vhdx",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| RISKY.iter().any(|r| e.eq_ignore_ascii_case(r)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::runs_code;

    #[test]
    fn flags_risky_types_only() {
        assert!(runs_code(Path::new("a.EXE")));
        assert!(runs_code(Path::new("x.lnk")));
        assert!(!runs_code(Path::new("report.pdf")));
        assert!(!runs_code(Path::new("noext")));
        assert!(!runs_code(Path::new("photo.jpg")));
    }
}
