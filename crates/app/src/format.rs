//! Display formatting shared by views.

use std::time::Duration;

use chrono::{DateTime, Datelike, Days, Local, NaiveTime, TimeZone};
use gpui_kit::{rgb, Hsla, SharedString};

/// List date: time today, "Mar 4" this year, "Mar 4, 2024" before.
pub fn list_date(ms: i64) -> SharedString {
    let Some(d) = Local.timestamp_millis_opt(ms).single() else {
        return SharedString::default();
    };
    let now = Local::now();
    let s = if d.year() != now.year() {
        d.format("%b %-d, %Y").to_string()
    } else if d.date_naive() == now.date_naive() {
        d.format("%-H:%M").to_string()
    } else {
        d.format("%b %-d").to_string()
    };
    s.into()
}

/// Heading of the days a mail belongs to in the list: "Today", "Yesterday",
/// "Earlier this week", "Last week" (weeks start on Monday), then its month:
/// "November" this year, "November 2025" before.
pub fn day_group(ms: i64, now: DateTime<Local>) -> SharedString {
    let Some(d) = Local.timestamp_millis_opt(ms).single() else {
        return SharedString::default();
    };
    // Days, not hours: a day can have 23 or 25 of them.
    let (day, today) = (d.date_naive(), now.date_naive());
    let monday = today - Days::new(today.weekday().num_days_from_monday().into());
    if day >= today {
        "Today".into()
    } else if day == today - Days::new(1) {
        "Yesterday".into()
    } else if day >= monday {
        "Earlier this week".into()
    } else if day >= monday - Days::new(7) {
        "Last week".into()
    } else if day.year() == today.year() {
        day.format("%B").to_string().into()
    } else {
        day.format("%B %Y").to_string().into()
    }
}

/// From `now` to the next local midnight.
pub fn until_midnight(now: DateTime<Local>) -> Duration {
    (now.date_naive() + Days::new(1))
        .and_time(NaiveTime::MIN)
        .and_local_timezone(Local)
        .earliest()
        .and_then(|midnight| (midnight - now).to_std().ok())
        // The clocks go forward at midnight: there is none.
        .unwrap_or(Duration::from_secs(3600))
}

/// Date of the open message, with its time: "Today, 14:05", "Oct 31, 14:05"
/// this year, "Oct 31, 2025, 14:05" before.
pub fn message_date(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(String::new, |d| message_date_at(d, Local::now()))
}

fn message_date_at(d: DateTime<Local>, now: DateTime<Local>) -> String {
    let format = if d.year() != now.year() {
        "%b %-d, %Y, %-H:%M"
    } else if d.date_naive() == now.date_naive() {
        "Today, %-H:%M"
    } else {
        "%b %-d, %-H:%M"
    };
    d.format(format).to_string()
}

/// "21 May 2026" in local time.
pub fn long_date(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(String::new, |d| d.format("%-d %b %Y").to_string())
}

/// Date in a reply's quote line: "Tue, 24 Nov 2026 at 09:05" (local time).
pub fn quote_date(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(String::new, |d| d.format("%a, %-d %b %Y at %H:%M").to_string())
}

/// "12 s", "5 min", "3 h".
pub fn age(ms: i64) -> String {
    let s = (ms.max(0) as f64 / 1000.0).round() as i64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => format!("{} h", s / 3600),
    }
}

/// Time left until `at`, never "0 s": "8 s", "5 min".
pub fn until(at: i64, now: i64) -> String {
    age(((at - now + 999) / 1000).max(1) * 1000)
}

/// "4,812".
pub fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// "1 thread", "4,812 threads".
pub fn plural(n: usize, what: &str) -> String {
    format!("{} {what}{}", number(n), if n == 1 { "" } else { "s" })
}

/// "12 KB", "3.4 MB".
pub fn file_size(bytes: u32) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", bytes / 1024),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// `#rrggbb` or `#rgb`; anything else is gray.
pub fn parse_color(hex: &str) -> Hsla {
    let h = hex.trim_start_matches('#');
    let full = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).collect(),
        _ => h.to_string(),
    };
    u32::from_str_radix(&full, 16)
        .ok()
        .filter(|_| full.len() == 6)
        .map_or_else(|| rgb(0x888888).into(), |v| rgb(v).into())
}

/// `config.toml` is missing or not valid.
pub fn is_setup_error(e: &tidemail_sync::Error) -> bool {
    use tidemail_sync::{api::ApiError, Error as E};
    matches!(
        e,
        E::Api(ApiError::Setup(_)) | E::Gmail(tidemail_gmail::Error::Config(_))
    )
}

/// A short message for the user. The raw error text goes to stderr.
pub fn user_error(e: &tidemail_sync::Error) -> String {
    use tidemail_gmail::Error as G;
    use tidemail_sync::{api::ApiError as A, Error as E};
    eprintln!("tidemail: {e}");
    match e {
        e if is_setup_error(e) => format!(
            "Gmail is not set up. Put your Google client ID and secret in {}",
            tidemail_gmail::config_path().display()
        ),
        E::Api(A::Offline(_)) | E::Gmail(G::Http(_) | G::Token(_)) => "Offline. Try again when connected".into(),
        E::Api(A::MaybeSent(_)) => {
            "Connection lost while sending. Tidemail will retry; check Sent before sending again".into()
        }
        E::Api(A::Auth(_)) | E::Gmail(G::Auth(_) | G::AuthExpired) => {
            "Google sign-in failed or expired. Sign in again".into()
        }
        E::Api(A::NoAccess(_)) | E::Gmail(G::NoAccess(_)) => {
            "Gmail refused access. Sign in again and allow the Gmail permission".into()
        }
        E::Api(A::RateLimited) | E::Gmail(G::RateLimited) => {
            "Gmail is busy. Try again in a minute".into()
        }
        E::Gmail(G::Keyring(_)) => "Windows Credential Manager refused the sign-in token".into(),
        E::Io(io) => format!("Cannot save the file: {}", io.kind()),
        E::NotFound(_) => "Not found. It may have been deleted".into(),
        E::Invalid(text) => text.clone(),
        E::SignedOut(email) => format!("{email} is signed out. Sign in first (Ctrl+K, Sign in)"),
        _ => "Something went wrong (details in the log)".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_date_has_the_time() {
        let at = |y, m, d| Local.with_ymd_and_hms(y, m, d, 14, 5, 0).unwrap();
        let now = at(2026, 12, 12);
        assert_eq!(message_date_at(at(2026, 12, 12), now), "Today, 14:05");
        assert_eq!(message_date_at(at(2026, 10, 31), now), "Oct 31, 14:05");
        assert_eq!(message_date_at(at(2025, 10, 31), now), "Oct 31, 2025, 14:05");
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    fn group(mail: DateTime<Local>, now: DateTime<Local>) -> String {
        day_group(mail.timestamp_millis(), now).to_string()
    }

    #[test]
    fn day_groups_of_a_week() {
        // A Thursday.
        let now = at(2026, 12, 24, 14, 5);
        for (mail, name) in [
            (at(2026, 12, 25, 9, 0), "Today"), // A sender's clock is ahead.
            (at(2026, 12, 24, 0, 0), "Today"),
            (at(2026, 12, 23, 23, 59), "Yesterday"),
            (at(2026, 12, 23, 0, 0), "Yesterday"),
            (at(2026, 12, 22, 23, 59), "Earlier this week"),
            (at(2026, 12, 21, 0, 0), "Earlier this week"),
            (at(2026, 12, 20, 23, 59), "Last week"),
            (at(2026, 12, 14, 0, 0), "Last week"),
            (at(2026, 12, 13, 23, 59), "December"),
            (at(2026, 11, 30, 23, 59), "November"),
            (at(2026, 1, 1, 0, 0), "January"),
            (at(2025, 12, 31, 23, 59), "December 2025"),
        ] {
            assert_eq!(group(mail, now), name, "{mail}");
        }
    }

    #[test]
    fn day_groups_at_the_edges_of_a_week_and_a_year() {
        // On Monday, yesterday is in the last week; on Tuesday no day is left
        // between yesterday and Monday.
        assert_eq!(group(at(2026, 12, 20, 12, 0), at(2026, 12, 21, 0, 0)), "Yesterday");
        assert_eq!(group(at(2026, 12, 19, 12, 0), at(2026, 12, 21, 0, 0)), "Last week");
        assert_eq!(group(at(2026, 12, 21, 12, 0), at(2026, 12, 22, 0, 0)), "Yesterday");
        assert_eq!(group(at(2026, 12, 20, 12, 0), at(2026, 12, 22, 0, 0)), "Last week");
        // The year changes inside a week.
        let now = at(2027, 1, 1, 0, 30);
        assert_eq!(group(at(2026, 12, 31, 23, 30), now), "Yesterday");
        assert_eq!(group(at(2026, 12, 28, 0, 0), now), "Earlier this week");
        assert_eq!(group(at(2026, 12, 21, 0, 0), now), "Last week");
        assert_eq!(group(at(2026, 12, 20, 0, 0), now), "December 2026");
    }

    /// All days of a year, so also the two on which the clocks change here.
    #[test]
    fn each_day_ends_at_its_midnight() {
        let mut day = at(2026, 1, 1, 12, 0).date_naive();
        while day.year() == 2026 {
            let time = |d: chrono::NaiveDate, h, m| {
                d.and_hms_opt(h, m, 0).unwrap().and_local_timezone(Local).earliest()
            };
            let next = day + Days::new(1);
            if let (Some(first), Some(last), Some(midnight), Some(end)) =
                (time(day, 0, 0), time(day, 23, 59), time(next, 0, 0), time(next, 23, 59))
            {
                assert_eq!(group(first, last), "Today", "{day}");
                for now in [midnight, end] {
                    assert_eq!(group(first, now), "Yesterday", "{day}");
                    assert_eq!(group(last, now), "Yesterday", "{day}");
                }
                assert_eq!(first + until_midnight(first), midnight, "{day}");
                assert_eq!(until_midnight(last), Duration::from_secs(60), "{day}");
            }
            day = next;
        }
    }

    #[test]
    fn ages() {
        assert_eq!(age(12_000), "12 s");
        assert_eq!(age(5 * 60_000), "5 min");
        assert_eq!(age(3 * 3_600_000), "3 h");
        assert_eq!(until(10_000, 2_500), "8 s");
        assert_eq!(until(10_000, 9_999), "1 s");
        assert_eq!(until(10_000, 10_500), "1 s");
    }

    #[test]
    fn counts() {
        assert_eq!(plural(1, "thread"), "1 thread");
        assert_eq!(plural(240, "thread"), "240 threads");
        assert_eq!(plural(4_812, "message"), "4,812 messages");
        assert_eq!(number(1_020_300), "1,020,300");
    }

    #[test]
    fn setup_error_names_the_config_file() {
        let e = tidemail_sync::Error::Api(tidemail_sync::api::ApiError::Setup("cannot read".into()));
        assert!(is_setup_error(&e));
        assert!(user_error(&e).contains("config.toml"));
        let e = tidemail_sync::Error::Api(tidemail_sync::api::ApiError::Other("x".into()));
        assert!(!is_setup_error(&e));
        assert!(!user_error(&e).contains('x'));
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), parse_color("#ffffff"));
        assert_eq!(parse_color("nope"), rgb(0x888888).into());
    }
}
