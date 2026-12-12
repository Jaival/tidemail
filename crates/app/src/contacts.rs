//! Recipient autocomplete (ADR 0004): addresses from local mail only (from,
//! To, Cc), people you wrote to first, ranked by how often and how recently.

use std::{collections::HashMap, ops::Range};

use tidemail_gmail::compose::{field_text, parse_header_addresses, Mailbox};

/// A message this many days old counts half as much as one from today.
const HALF_LIFE_DAYS: f64 = 90.0;
const DAY_MS: f64 = 86_400_000.0;
/// Suggestions shown under a field.
pub const MAX_SUGGESTIONS: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Contact {
    pub name: String,
    /// Lowercase.
    pub email: String,
    /// Messages you sent to this address, newer ones weigh more.
    sent: f64,
    /// Messages from this address or that you were sent along with it.
    seen: f64,
    /// Date of the message `name` came from.
    named_at: i64,
}

impl Contact {
    pub fn text(&self) -> String {
        field_text(&[Mailbox {
            name: self.name.clone(),
            email: self.email.clone(),
        }])
    }
}

/// Collects messages (sender, To and Cc, date) into ranked contacts.
pub struct Builder {
    own: Vec<String>,
    now: i64,
    by_email: HashMap<String, Contact>,
}

impl Builder {
    /// `own`: the accounts' addresses; they are never suggested.
    pub fn new(own: impl IntoIterator<Item = String>, now: i64) -> Self {
        Self {
            own: own.into_iter().map(|e| e.to_lowercase()).collect(),
            now,
            by_email: HashMap::new(),
        }
    }

    pub fn add(&mut self, from_name: &str, from_email: &str, to_text: &str, date: i64) {
        let age_days = (self.now - date).max(0) as f64 / DAY_MS;
        let weight = 0.5f64.powf(age_days / HALF_LIFE_DAYS);
        let mine = self.own.iter().any(|o| o.eq_ignore_ascii_case(from_email));
        if !mine {
            self.count(from_name, from_email, date, |c| c.seen += weight);
        }
        for m in parse_header_addresses(to_text) {
            match mine {
                true => self.count(&m.name, &m.email, date, |c| c.sent += weight),
                false => self.count(&m.name, &m.email, date, |c| c.seen += weight),
            }
        }
    }

    fn count(&mut self, name: &str, email: &str, date: i64, f: impl FnOnce(&mut Contact)) {
        let email = email.trim().to_lowercase();
        if email.is_empty() || self.own.contains(&email) {
            return;
        }
        let c = self.by_email.entry(email.clone()).or_insert_with(|| Contact {
            name: String::new(),
            email,
            sent: 0.0,
            seen: 0.0,
            named_at: i64::MIN,
        });
        // The newest name wins; an empty one never replaces a name.
        let name = name.trim();
        if !name.is_empty() && date >= c.named_at {
            c.name = name.to_owned();
            c.named_at = date;
        }
        f(c);
    }

    /// Best first: people you wrote to (by `sent`), then the rest (by `seen`).
    pub fn finish(self) -> Vec<Contact> {
        let mut v: Vec<Contact> = self.by_email.into_values().collect();
        v.sort_by(|a, b| {
            (b.sent > 0.0)
                .cmp(&(a.sent > 0.0))
                .then(b.sent.total_cmp(&a.sent))
                .then(b.seen.total_cmp(&a.seen))
                .then(a.email.cmp(&b.email))
        });
        v
    }
}

/// The address being typed in an address field: from after the last `,` or
/// `;` before the caret, to the caret. `None` when there is nothing to
/// complete (empty, or a full `Name <address>` already).
pub fn token(value: &str, cursor: usize) -> Option<(Range<usize>, &str)> {
    let head = value.get(..cursor)?;
    let start = head.rfind([',', ';']).map_or(0, |i| i + 1);
    let typed = head[start..].trim_start();
    if typed.is_empty() || typed.contains(['<', '>', '"']) {
        return None;
    }
    Some((start..cursor, typed))
}

/// Contacts whose address, or a word of whose name, starts with `query`;
/// addresses in `skip` (already in the field) are left out. Keeps rank order.
pub fn suggest<'a>(contacts: &'a [Contact], query: &str, skip: &[String]) -> Vec<&'a Contact> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    contacts
        .iter()
        .filter(|c| !skip.contains(&c.email))
        .filter(|c| {
            let name = c.name.to_lowercase();
            c.email.starts_with(&q)
                || name.starts_with(&q)
                || name.split_whitespace().any(|w| w.starts_with(&q))
        })
        .take(MAX_SUGGESTIONS)
        .collect()
}

/// Picking `c` for the token at `range`: the part of `value` to replace and
/// the text for it, the address plus ", " so the next one can be typed. A
/// separator right after the token is replaced too, so it is not doubled.
pub fn accept(value: &str, range: Range<usize>, c: &Contact) -> (Range<usize>, String) {
    let lead = if range.start == 0 { "" } else { " " };
    let rest = &value[range.end..];
    let end = range.end + rest.len() - rest.trim_start_matches([',', ' ']).len();
    (range.start..end, format!("{lead}{}, ", c.text()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    fn build(rows: &[(&str, &str, &str, i64)]) -> Vec<Contact> {
        let mut b = Builder::new(["Me@Home.test".to_string()], NOW);
        for (n, e, to, d) in rows {
            b.add(n, e, to, *d);
        }
        b.finish()
    }

    fn emails(v: &[&Contact]) -> Vec<String> {
        v.iter().map(|c| c.email.clone()).collect()
    }

    #[test]
    fn people_you_wrote_to_rank_above_mail_you_got() {
        let mut rows = vec![("Me", "me@home.test", "Ann Lee <ann@x.io>", NOW - DAY)];
        // A newsletter that writes every day still ranks below Ann.
        for i in 0..50 {
            rows.push(("News", "news@ads.test", "me@home.test", NOW - i * DAY));
        }
        let c = build(&rows);
        assert_eq!(emails(&suggest(&c, "", &[])), Vec::<String>::new());
        let all: Vec<&Contact> = c.iter().collect();
        assert_eq!(emails(&all), ["ann@x.io", "news@ads.test"]);
    }

    #[test]
    fn often_and_recent_both_count() {
        let c = build(&[
            ("Me", "me@home.test", "old@x.io", NOW - 400 * DAY),
            ("Me", "me@home.test", "old@x.io", NOW - 400 * DAY),
            ("Me", "me@home.test", "new@x.io", NOW - DAY),
            ("Me", "me@home.test", "often@x.io", NOW - 30 * DAY),
            ("Me", "me@home.test", "often@x.io", NOW - 30 * DAY),
        ]);
        let all: Vec<&Contact> = c.iter().collect();
        assert_eq!(emails(&all), ["often@x.io", "new@x.io", "old@x.io"]);
    }

    #[test]
    fn own_addresses_are_never_suggested_and_the_newest_name_wins() {
        let c = build(&[
            ("Ann", "ANN@x.io", "me@home.test", NOW - 9 * DAY),
            ("Ann Lee", "ann@x.io", "Me <me@home.test>", NOW - DAY),
            ("", "ann@x.io", "", NOW),
        ]);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "Ann Lee");
        assert_eq!(c[0].text(), "Ann Lee <ann@x.io>");
    }

    #[test]
    fn matches_address_or_a_name_word_and_skips_what_is_in_the_field() {
        let c = build(&[(
            "Me",
            "me@home.test",
            "Ann Lee <ann@x.io>, Bob Annan <bob@y.io>, Carl <lee.c@z.io>",
            NOW,
        )]);
        assert_eq!(emails(&suggest(&c, "Ann", &[])), ["ann@x.io", "bob@y.io"]);
        assert_eq!(emails(&suggest(&c, "lee", &[])), ["ann@x.io", "lee.c@z.io"]);
        assert_eq!(emails(&suggest(&c, "ann l", &[])), ["ann@x.io"]);
        assert_eq!(emails(&suggest(&c, "x.io", &[])), Vec::<String>::new());
        assert_eq!(emails(&suggest(&c, "ann", &["ann@x.io".into()])), ["bob@y.io"]);
    }

    #[test]
    fn token_is_the_address_before_the_caret() {
        assert_eq!(token("an", 2), Some((0..2, "an")));
        assert_eq!(token("a@b.co, bo", 10), Some((7..10, "bo")));
        assert_eq!(token("a@b.co; bo", 10), Some((7..10, "bo")));
        assert_eq!(token("a@b.co, ", 8), None);
        assert_eq!(token("Ann <a@b.co>", 12), None);
        assert_eq!(token("bo, a@b.co", 2), Some((0..2, "bo")));
    }

    #[test]
    fn accept_writes_the_address_and_a_separator() {
        let c = build(&[("Me", "me@home.test", "Ann Lee <ann@x.io>", NOW)]);
        let ann = &c[0];
        let after = |v: &str, r: Range<usize>| {
            let (r, insert) = accept(v, r, ann);
            format!("{}{insert}{}", &v[..r.start], &v[r.end..])
        };
        assert_eq!(after("an", 0..2), "Ann Lee <ann@x.io>, ");
        assert_eq!(after("b@c.de, an", 7..10), "b@c.de, Ann Lee <ann@x.io>, ");
        // Text after the caret stays, without a doubled separator.
        assert_eq!(after("an, b@c.de", 0..2), "Ann Lee <ann@x.io>, b@c.de");
    }
}
