//! Display formatting shared by views.

use chrono::{DateTime, Datelike, Local, TimeZone};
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

/// A short message for the user. The raw error text goes to stderr.
pub fn user_error(e: &tidemail_sync::Error) -> String {
    use tidemail_gmail::Error as G;
    use tidemail_sync::{api::ApiError as A, Error as E};
    eprintln!("tidemail: {e}");
    match e {
        E::Api(A::Setup(_)) | E::Gmail(G::Config(_)) => format!(
            "Gmail is not set up: create {} (see README)",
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

    #[test]
    fn ages() {
        assert_eq!(age(12_000), "12 s");
        assert_eq!(age(5 * 60_000), "5 min");
        assert_eq!(age(3 * 3_600_000), "3 h");
    }

    #[test]
    fn setup_error_names_the_config_file() {
        let e = tidemail_sync::Error::Api(tidemail_sync::api::ApiError::Setup("cannot read".into()));
        assert!(user_error(&e).contains("config.toml"));
        let e = tidemail_sync::Error::Api(tidemail_sync::api::ApiError::Other("x".into()));
        assert!(!user_error(&e).contains('x'));
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), parse_color("#ffffff"));
        assert_eq!(parse_color("nope"), rgb(0x888888).into());
    }
}
