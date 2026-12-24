//! Finds the quoted original at the end of a plain-text mail. Pure functions,
//! no GPUI.

/// A trailing quote: the attribution line ("On ... wrote:") and the `>` lines
/// under it, to the end of the text.
#[derive(Debug, PartialEq)]
pub struct Quote {
    /// Byte offset of the attribution line in the text.
    pub start: usize,
    /// Who wrote the quoted mail, if the attribution line names someone.
    pub name: Option<String>,
}

/// The trailing quote of `text`. `None` when there is none, when text follows
/// the quote, or when nothing stands above it: such a mail shows in full.
pub fn trailing(text: &str) -> Option<Quote> {
    // Lines with something on them, from the last one up, with their offset.
    let mut end = text.len();
    let mut lines = text.split_inclusive('\n').rev().filter_map(|line| {
        end -= line.len();
        Some((end, line.trim())).filter(|(_, line)| !line.is_empty())
    });
    let mut quoted = false;
    let (mut start, last) = lines.by_ref().find(|(_, line)| {
        let quote = line.starts_with('>');
        quoted |= quote;
        !quote
    })?;
    if !quoted || !last.ends_with("wrote:") {
        return None;
    }
    let mut attribution = last.to_string();
    if !last.starts_with("On ") {
        // Mail programs wrap a long attribution into a second line.
        let (offset, first) = lines.next().filter(|(_, line)| line.starts_with("On "))?;
        start = offset;
        attribution = format!("{first} {last}");
    }
    lines.next()?;
    Some(Quote { start, name: name(&attribution) })
}

/// "Ann Lee" of "On Tue, 24 Nov 2026 at 09:05, Ann Lee <ann@x.io> wrote:": the
/// words between the date and the address, or the address when there are none.
fn name(attribution: &str) -> Option<String> {
    let who = attribution.strip_suffix("wrote:")?.trim_end();
    let (who, address) = match who.rsplit_once('<') {
        Some((who, address)) => (who, address.trim_end_matches('>')),
        None => (who, ""),
    };
    let date = |word: &str| {
        word.ends_with(',')
            || word.contains(|c: char| c.is_ascii_digit())
            || ["AM", "PM"].iter().any(|m| word.eq_ignore_ascii_case(m))
    };
    let mut words: Vec<_> = who.split_whitespace().rev().take_while(|w| !date(w)).collect();
    words.reverse();
    let words = words.join(" ");
    let name = match words.trim_matches('"') {
        "" => address,
        name => name,
    };
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What stays on screen, and the name on the button.
    fn split(text: &str) -> Option<(&str, Option<String>)> {
        trailing(text).map(|q| (&text[..q.start], q.name))
    }

    #[test]
    fn gmail_reply() {
        let text = "Noon works.\r\n\r\nOn Tue, Nov 24, 2026 at 9:05\u{202f}AM Ann Lee <ann@x.io> wrote:\r\n\r\n> Noon?\r\n>\r\n>> older\r\n";
        assert_eq!(split(text), Some(("Noon works.\r\n\r\n", Some("Ann Lee".into()))));
        // Our own replies, and Gmail outside the US.
        let text = "Yes\n\nOn Tue, 24 Nov 2026 at 09:05, Ann Lee <ann@x.io> wrote:\n> Noon?";
        assert_eq!(split(text), Some(("Yes\n\n", Some("Ann Lee".into()))));
    }

    #[test]
    fn attribution_over_two_lines() {
        let text = "Yes\n\nOn Tue, Nov 24, 2026 at 9:05 AM Ann Lee <\nann@x.io> wrote:\n\n> Noon?\n";
        assert_eq!(split(text), Some(("Yes\n\n", Some("Ann Lee".into()))));
        let text = "Yes\nOn 24/11/2026 09:05, Ann\nLee wrote:\n> Noon?\n";
        assert_eq!(split(text), Some(("Yes\n", Some("Ann Lee".into()))));
    }

    #[test]
    fn attribution_without_a_name() {
        let text = "Yes\nOn 24 Nov 2026, <ann@x.io> wrote:\n> Noon?\n";
        assert_eq!(split(text), Some(("Yes\n", Some("ann@x.io".into()))));
        let text = "Yes\nOn 24 Nov 2026, wrote:\n> Noon?\n";
        assert_eq!(split(text), Some(("Yes\n", None)));
    }

    #[test]
    fn outlook_style_shows_in_full() {
        let text = "Yes\n\n-----Original Message-----\nFrom: Ann Lee <ann@x.io>\nSubject: Lunch\n\nNoon?\n";
        assert_eq!(split(text), None);
        // An attribution line, but no quoted lines.
        assert_eq!(split("Yes\n\nOn Tuesday Ann wrote:\nNoon?\n"), None);
        assert_eq!(split("Yes\n\nOn Tuesday Ann wrote:\n"), None);
    }

    #[test]
    fn reply_below_or_inside_the_quote_shows_in_full() {
        assert_eq!(split("Hi\nOn Tuesday Ann wrote:\n> Noon?\n\nNoon works.\n"), None);
        // Only the last quote closes.
        let text = "On Monday Bo wrote:\n> One?\nOne works.\nOn Tuesday Ann wrote:\n> Noon?\n";
        let above = "On Monday Bo wrote:\n> One?\nOne works.\n";
        assert_eq!(split(text).map(|s| s.0), Some(above));
    }

    #[test]
    fn only_a_quote_shows_in_full() {
        assert_eq!(split("\n\nOn Tuesday Ann wrote:\n> Noon?\n"), None);
        assert_eq!(split("> Noon?\n"), None);
        assert_eq!(split("> Noon?\n\nYes\n> two\n"), None);
        assert_eq!(split(""), None);
    }
}
