//! What a request does, in words, and Gmail's errors in words.

use tidemail_db::types::{ActionKind, Label};

use crate::format::plural;

pub struct Words {
    /// "Moving 240 threads to Trash", or "Moving to Trash": one thread is
    /// named on the line below.
    pub running: String,
    /// "3 threads to Trash".
    pub waiting: String,
    /// "Moved Flight to Lisbon to Trash".
    pub done: String,
    /// "3 threads not archived", "Not archived".
    pub failed: String,
}

/// For `n` threads; `subject` is that of the only one.
pub fn words(kind: &ActionKind, n: usize, subject: &str, labels: &[Label]) -> Words {
    let threads = plural(n, "thread");
    let one = n == 1;
    let with = |word: &str| if one { String::new() } else { format!("{word} {threads}") };
    let (many, to, from) = (with(""), with(" to"), with(" from"));
    let not = if one { "Not".to_owned() } else { format!("{threads} not") };
    let done = if one { subject } else { &threads };
    let its = if one { "its project" } else { "their projects" };
    // " Travel"; nothing for a label that Gmail no longer has.
    let label = |key: &str| {
        let label = labels.iter().find(|l| l.label_key == key);
        label.map_or(String::new(), |l| format!(" {}", l.project_name().unwrap_or(&l.name)))
    };
    let [running, waiting, done, failed] = match kind {
        ActionKind::Archive => [
            format!("Archiving{many}"),
            format!("Archive {threads}"),
            format!("Archived {done}"),
            format!("{not} archived"),
        ],
        ActionKind::Unarchive => [
            format!("Moving{many} to Inbox"),
            format!("{threads} to Inbox"),
            format!("Moved {done} to Inbox"),
            format!("{not} moved to Inbox"),
        ],
        ActionKind::Trash => [
            format!("Moving{many} to Trash"),
            format!("{threads} to Trash"),
            format!("Moved {done} to Trash"),
            format!("{not} moved to Trash"),
        ],
        ActionKind::Untrash => [
            format!("Taking{many} out of Trash"),
            format!("Take {threads} out of Trash"),
            format!("Took {done} out of Trash"),
            format!("{not} taken out of Trash"),
        ],
        ActionKind::Star => [
            format!("Starring{many}"),
            format!("Star {threads}"),
            format!("Starred {done}"),
            format!("{not} starred"),
        ],
        ActionKind::Unstar => [
            format!("Unstarring{many}"),
            format!("Unstar {threads}"),
            format!("Unstarred {done}"),
            format!("{not} unstarred"),
        ],
        ActionKind::MarkRead => [
            format!("Marking{many} as read"),
            format!("Mark {threads} as read"),
            format!("Marked {done} as read"),
            format!("{not} marked as read"),
        ],
        ActionKind::MarkUnread => [
            format!("Marking{many} as unread"),
            format!("Mark {threads} as unread"),
            format!("Marked {done} as unread"),
            format!("{not} marked as unread"),
        ],
        ActionKind::AddLabel { label_key } => {
            let label = label(label_key);
            [
                format!("Adding label{label}{to}"),
                format!("Add label{label}{to}"),
                format!("Added label{label} to {done}"),
                format!("Label{label} not added{to}"),
            ]
        }
        ActionKind::RemoveLabel { label_key } => {
            let label = label(label_key);
            [
                format!("Removing label{label}{from}"),
                format!("Remove label{label}{from}"),
                format!("Removed label{label} from {done}"),
                format!("Label{label} not removed{from}"),
            ]
        }
        ActionKind::Move { label_key } => {
            let label = Some(label(label_key)).filter(|l| !l.is_empty());
            let label = label.unwrap_or(" a label".into());
            [
                format!("Moving{many} to{label}"),
                format!("{threads} to{label}"),
                format!("Moved {done} to{label}"),
                format!("{not} moved to{label}"),
            ]
        }
        ActionKind::SetProject { name: Some(name) } => [
            format!("Adding{many} to {name}"),
            format!("Add {threads} to {name}"),
            format!("Added {done} to {name}"),
            format!("{not} added to {name}"),
        ],
        ActionKind::SetProject { name: None } => [
            format!("Removing{many} from {its}"),
            format!("Remove {threads} from {its}"),
            format!("Removed {done} from {its}"),
            format!("{not} removed from {its}"),
        ],
    };
    Words { running, waiting, done, failed }
}

pub fn icon(kind: &ActionKind) -> &'static str {
    match kind {
        ActionKind::Archive => "icons/tide-archive.svg",
        ActionKind::Unarchive | ActionKind::Untrash => "icons/tide-inbox.svg",
        ActionKind::Trash => "icons/tide-trash.svg",
        ActionKind::Star | ActionKind::Unstar => "icons/tide-star.svg",
        ActionKind::MarkRead => "icons/tide-check.svg",
        ActionKind::MarkUnread => "icons/tide-envelope.svg",
        ActionKind::AddLabel { .. } | ActionKind::RemoveLabel { .. } => "icons/tide-label.svg",
        ActionKind::Move { .. } => "icons/tide-move.svg",
        ActionKind::SetProject { .. } => "icons/tide-project.svg",
    }
}

/// Why Gmail did not do it, without a full stop. `error` is the text the
/// engine stored.
pub fn reason(error: &str) -> String {
    let error = error.trim_end_matches('.');
    let gmail = error.split_once("): ").filter(|(head, _)| head.starts_with("Gmail API "));
    match (error, gmail) {
        ("not found", _) => "Not in Gmail any more".into(),
        ("rate limited", _) => "Gmail is busy".into(),
        (e, _) if e.starts_with("no Gmail permission") => {
            "Sign in again and allow the Gmail permission".into()
        }
        (_, Some((_, message))) => format!("Gmail said: {message}"),
        (e, None) => e.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::{ActionKind, Label};

    use super::{reason, words};

    fn texts(kind: ActionKind, n: usize) -> [String; 4] {
        let labels = [Label {
            id: 1,
            account_id: 1,
            gmail_id: "L1".into(),
            label_key: "u:1:L1".into(),
            name: "Travel".into(),
            is_system: false,
            color: None,
            hidden: false,
        }];
        let w = words(&kind, n, "Flight to Lisbon", &labels);
        [w.running, w.waiting, w.done, w.failed]
    }

    #[test]
    fn one_thread_is_named_by_its_subject() {
        assert_eq!(
            texts(ActionKind::Trash, 1),
            [
                "Moving to Trash",
                "1 thread to Trash",
                "Moved Flight to Lisbon to Trash",
                "Not moved to Trash"
            ]
        );
        let travel = || "u:1:L1".to_owned();
        assert_eq!(
            texts(ActionKind::AddLabel { label_key: travel() }, 1),
            [
                "Adding label Travel",
                "Add label Travel",
                "Added label Travel to Flight to Lisbon",
                "Label Travel not added"
            ]
        );
        assert_eq!(texts(ActionKind::Move { label_key: travel() }, 1)[0], "Moving to Travel");
        assert_eq!(texts(ActionKind::Archive, 1)[3], "Not archived");
    }

    #[test]
    fn more_threads_are_counted() {
        assert_eq!(
            texts(ActionKind::Trash, 240),
            [
                "Moving 240 threads to Trash",
                "240 threads to Trash",
                "Moved 240 threads to Trash",
                "240 threads not moved to Trash"
            ]
        );
        let label_key = "u:1:L1".to_owned();
        assert_eq!(
            texts(ActionKind::RemoveLabel { label_key }, 3),
            [
                "Removing label Travel from 3 threads",
                "Remove label Travel from 3 threads",
                "Removed label Travel from 3 threads",
                "Label Travel not removed from 3 threads"
            ]
        );
    }

    #[test]
    fn a_label_that_is_gone_has_no_name() {
        let gone = || "u:1:gone".to_owned();
        let added = texts(ActionKind::AddLabel { label_key: gone() }, 1);
        assert_eq!((added[0].as_str(), added[3].as_str()), ("Adding label", "Label not added"));
        let moved = texts(ActionKind::Move { label_key: gone() }, 2);
        assert_eq!(moved[0], "Moving 2 threads to a label");
    }

    #[test]
    fn errors_in_words() {
        assert_eq!(reason("not found"), "Not in Gmail any more");
        assert_eq!(
            reason("Gmail API 400 (invalidArgument): Attachment too large"),
            "Gmail said: Attachment too large"
        );
        assert_eq!(reason("something else"), "something else");
        assert_eq!(
            reason("Gmail API 503 (backendError): The service is currently unavailable."),
            "Gmail said: The service is currently unavailable"
        );
    }
}
