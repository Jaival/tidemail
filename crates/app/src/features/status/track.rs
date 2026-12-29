//! Keeps the list of jobs up to date, and what was just done. In memory only.

use std::collections::HashSet;

use tidemail_db::types::{AccountSyncState, SyncStatus};

use super::jobs::{self, Facts, Job, Key, MailRun, Peaks};

/// "Getting mail" shows at least this long, so that it can be read.
const MAIL_MS: i64 = 800;
/// Finished jobs to keep.
const DONE: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub icon: &'static str,
    pub text: String,
    /// Epoch ms.
    pub at: i64,
}

#[derive(Default)]
pub struct Activity {
    pub jobs: Vec<Job>,
    /// Newest first.
    pub done: Vec<Done>,
    peaks: Peaks,
    mail: Option<MailRun>,
    /// Jobs that the user took back, or that failed: not "done" when they go.
    dropped: HashSet<Key>,
}

impl Activity {
    /// Work the jobs out again. `true`: there is something new to draw.
    pub fn update(&mut self, f: Facts, now: i64) -> bool {
        // The engine could not read the database. Else every job is "done".
        if f.status.accounts.is_empty() && !f.accounts.is_empty() {
            return false;
        }
        self.follow_mail(f.status, now);
        let jobs = jobs::list(f, &mut self.peaks, self.mail.as_ref(), now);
        let listed = |key| jobs.iter().any(|j: &Job| j.key == key);
        let mut ended = Vec::new();
        for job in self.jobs.iter().filter(|j| !listed(j.key)) {
            let well = !self.dropped.contains(&job.key) && ended_well(job, f.status);
            if let Some(text) = job.done.clone().filter(|_| well) {
                ended.push(Done { icon: job.icon, text, at: now });
            }
        }
        self.dropped.retain(|key| listed(*key));
        let changed = jobs != self.jobs || !ended.is_empty();
        self.jobs = jobs;
        self.done.splice(0..0, ended);
        self.done.truncate(DONE);
        changed
    }

    /// A run starts when an account gets mail that was asked for, or much of
    /// it, and ends when all have it. A normal poll never says `Syncing`.
    fn follow_mail(&mut self, status: &SyncStatus, now: i64) {
        let gets_mail = status.accounts.iter().filter(|a| {
            a.state == AccountSyncState::Syncing && a.backfill.is_none()
        });
        let syncing: Vec<i64> = gets_mail.map(|a| a.account_id).collect();
        if syncing.is_empty() {
            self.mail.take_if(|run| now - run.since >= MAIL_MS);
            return;
        }
        let run = self.mail.get_or_insert_with(|| MailRun { since: now, ..Default::default() });
        for id in syncing {
            if !run.accounts.contains(&id) {
                run.accounts.push(id);
            }
        }
    }

    /// `n` new messages came in.
    pub fn new_mail(&mut self, n: usize) {
        if let Some(run) = &mut self.mail {
            run.new += n;
        }
    }

    /// The job will go without being done.
    pub fn drop_job(&mut self, key: Key) {
        self.dropped.insert(key);
    }

    /// It goes on after all.
    pub fn keep_job(&mut self, key: Key) {
        self.dropped.remove(&key);
    }

    pub fn drop_account(&mut self, account_id: i64) {
        let jobs = self.jobs.iter().filter(|j| j.account == Some(account_id));
        self.dropped.extend(jobs.map(|j| j.key));
    }
}

/// `job` is not in the list any more.
fn ended_well(job: &Job, s: &SyncStatus) -> bool {
    let account = |id| s.accounts.iter().find(|a| a.account_id == id);
    match job.key {
        Key::Send(id) => {
            !s.sends.iter().any(|m| m.id == id) && !s.failed_sends.iter().any(|m| m.id == id)
        }
        Key::Request(at) => {
            !s.actions.iter().any(|a| a.created_at == at)
                && !s.failed_actions.iter().any(|a| a.created_at == at)
        }
        Key::FirstSync(id) | Key::OlderMail(id) => {
            account(id).is_some_and(|a| a.backfill.is_none() && a.last_sync_at.is_some())
        }
        Key::Bodies(id) => account(id).is_some_and(|a| a.bodies_left == 0),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::{ActionKind, Backfill, FailedSend, RunningAction};

    use super::*;
    use crate::features::status::jobs::{tests::*, Download};

    /// Feeds one status after the other.
    #[derive(Default)]
    struct Run {
        activity: Activity,
        downloads: Vec<Download>,
        /// Ms after `NOW`.
        at: i64,
    }

    impl Run {
        fn see(&mut self, status: &SyncStatus) -> bool {
            let accounts = accounts();
            let downloads = &self.downloads;
            let f = Facts { status, accounts: &accounts, labels: &[], downloads };
            self.activity.update(f, NOW + self.at)
        }

        fn titles(&self) -> Vec<&str> {
            self.activity.jobs.iter().map(|j| j.title.as_str()).collect()
        }

        fn done(&self) -> Vec<&str> {
            self.activity.done.iter().map(|d| d.text.as_str()).collect()
        }
    }

    fn with(actions: Vec<RunningAction>) -> SyncStatus {
        SyncStatus { actions, ..calm() }
    }

    #[test]
    fn a_finished_request_is_just_done_an_undone_one_is_not() {
        let mut run = Run::default();
        let trash = || action(ActionKind::Trash, 240);
        run.see(&with(vec![trash()]));
        assert_eq!(run.done(), [""; 0]);
        assert!(run.see(&calm()));
        assert_eq!(run.done(), ["Moved 240 threads to Trash"]);
        run.see(&with(vec![trash()]));
        run.activity.drop_job(Key::Request(trash().created_at));
        // Still there while the engine takes it out.
        run.see(&with(vec![trash()]));
        run.see(&calm());
        assert_eq!(run.done().len(), 1);
    }

    #[test]
    fn a_send_is_done_only_when_it_left() {
        let mut run = Run::default();
        let sending = SyncStatus { sends: vec![message(NOW)], ..calm() };
        run.see(&sending);
        let failed = FailedSend {
            id: 3,
            subject: "Saturday".into(),
            error: "not found".into(),
            maybe_sent: false,
        };
        run.see(&SyncStatus { failed_sends: vec![failed], ..calm() });
        assert_eq!(run.done(), [""; 0]);
        run.see(&sending);
        run.see(&calm());
        assert_eq!(run.done(), ["Sent Saturday"]);
    }

    #[test]
    fn the_last_three_are_kept_newest_first() {
        let mut run = Run::default();
        for n in 2..6 {
            run.at += 1;
            run.see(&with(vec![action(ActionKind::Archive, n)]));
            run.see(&calm());
        }
        assert_eq!(run.done(), ["Archived 5 threads", "Archived 4 threads", "Archived 3 threads"]);
        assert_eq!(run.activity.done[0].at, NOW + 4);
    }

    #[test]
    fn a_quiet_request_leaves_no_trace_unless_it_waited() {
        let mut run = Run::default();
        let slow = |retrying| RunningAction {
            due: NOW - 2_000,
            retrying,
            ..action(ActionKind::Star, 1)
        };
        run.see(&with(vec![slow(false)]));
        assert_eq!(run.titles(), ["Starring"]);
        run.see(&calm());
        assert_eq!(run.done(), [""; 0]);
        run.see(&with(vec![slow(true)]));
        run.see(&calm());
        assert_eq!(run.done(), ["Starred Flight to Lisbon"]);
    }

    #[test]
    fn getting_mail_stays_long_enough_to_read() {
        let mut run = Run::default();
        let mut syncing = calm();
        syncing.accounts[0].state = AccountSyncState::Syncing;
        assert!(run.see(&syncing));
        assert_eq!(run.titles(), ["Getting mail"]);
        assert_eq!(run.activity.jobs[0].detail, "Personal · looking for new mail");
        run.activity.new_mail(6);
        run.at = 100;
        run.see(&calm());
        assert_eq!(run.activity.jobs[0].detail, "Personal · 6 new messages");
        run.at = MAIL_MS;
        run.see(&calm());
        assert_eq!((run.titles(), run.done()), (vec![], vec!["Got 6 new messages in Personal"]));
        // Nothing new: nothing to say.
        run.see(&syncing);
        run.at *= 2;
        run.see(&calm());
        assert_eq!((run.titles(), run.done().len()), (vec![], 1));
    }

    #[test]
    fn the_first_sync_is_done_when_all_mail_is_listed() {
        let mut run = Run::default();
        let mut first = calm();
        first.accounts[1].backfill = Some(Backfill { percent: 61, older: false });
        first.accounts[1].state = AccountSyncState::Syncing;
        run.see(&first);
        assert_eq!(run.titles(), ["First sync"]);
        // Google refuses the sign-in: it is not done.
        first.accounts[1].state = AccountSyncState::AuthError;
        run.see(&first);
        assert_eq!((run.titles(), run.done().len()), (vec!["Atlas Work: sign in again"], 0));
        first.accounts[1].state = AccountSyncState::Syncing;
        run.see(&first);
        run.see(&calm());
        assert_eq!(run.done(), ["First sync of Atlas Work is done"]);
    }

    #[test]
    fn a_download_is_done_when_it_goes_unless_it_failed() {
        let mut run = Run::default();
        let download = || Download { id: 5, name: "a.pdf".into(), size: 9, ..Default::default() };
        run.downloads = vec![download()];
        run.see(&calm());
        run.downloads.clear();
        run.see(&calm());
        assert_eq!(run.done(), ["Downloaded a.pdf"]);
        run.downloads = vec![download()];
        run.see(&calm());
        run.activity.drop_job(Key::Download(5));
        run.downloads.clear();
        run.see(&calm());
        assert_eq!(run.done().len(), 1);
    }

    #[test]
    fn a_signed_out_account_finishes_nothing() {
        let mut run = Run::default();
        let on_2 = RunningAction { account_id: Some(2), created_at: 1, ..action(ActionKind::Trash, 3) };
        run.see(&with(vec![action(ActionKind::Archive, 3), on_2]));
        run.activity.drop_account(1);
        run.see(&calm());
        assert_eq!(run.done(), ["Moved 3 threads to Trash"]);
    }

    #[test]
    fn a_status_that_could_not_be_read_ends_nothing() {
        let mut run = Run::default();
        run.see(&with(vec![action(ActionKind::Trash, 3)]));
        assert!(!run.see(&SyncStatus::default()));
        assert_eq!((run.titles().len(), run.done().len()), (1, 0));
    }

    #[test]
    fn nothing_new_is_nothing_to_draw() {
        let mut run = Run::default();
        assert!(!run.see(&calm()));
        let running = with(vec![action(ActionKind::Trash, 3)]);
        assert!(run.see(&running));
        assert!(!run.see(&running));
    }
}
