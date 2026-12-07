//! Outgoing mail: address lists as typed in compose, and the raw RFC 822
//! message for `messages.send` (plain text, UTF-8, base64 body).

use base64::{engine::general_purpose::STANDARD, Engine};

/// One address: `"Name" <email>` or a bare email (`name` empty).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    pub name: String,
    pub email: String,
}

impl Mailbox {
    /// Header form: RFC 2047 name when it is not plain ASCII.
    fn header(&self) -> String {
        if self.name.is_empty() {
            return self.email.clone();
        }
        let name = if self.name.is_ascii() && !self.name.chars().any(|c| c.is_control()) {
            let escaped = self.name.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{escaped}\"")
        } else {
            encoded_words(&self.name).join(" ")
        };
        format!("{name} <{}>", self.email)
    }
}

impl std::fmt::Display for Mailbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.name.is_empty() {
            f.write_str(&self.email)
        } else {
            write!(f, "{} <{}>", self.name, self.email)
        }
    }
}

/// Parse `a@b.c, "Last, First" <d@e.f>; g@h.i`. Commas and semicolons
/// separate addresses outside quotes and angle brackets. The error names the
/// first entry that is not an email address.
pub fn parse_addresses(input: &str) -> Result<Vec<Mailbox>, String> {
    split_list(input)
        .iter()
        .map(|p| {
            parse_one(p).ok_or_else(|| format!("\u{201c}{p}\u{201d} is not an email address"))
        })
        .collect()
}

/// Addresses from a received header (`To`, `Cc`, `Reply-To`). Entries that
/// are not an address (`undisclosed-recipients:;`) are skipped.
pub fn parse_header_addresses(raw: &str) -> Vec<Mailbox> {
    split_list(raw).iter().filter_map(|p| parse_one(p)).collect()
}

/// Addresses as compose shows them in To / Cc; `parse_addresses` reads the
/// text back to the same list (names with `,` `;` `<` `>` are quoted).
pub fn field_text(list: &[Mailbox]) -> String {
    list.iter()
        .map(|m| {
            // A `"` inside a name would end the quoted name early.
            let name = m.name.replace('"', "");
            if name.is_empty() {
                m.email.clone()
            } else if name.contains([',', ';', '<', '>']) {
                format!("\"{name}\" <{}>", m.email)
            } else {
                format!("{name} <{}>", m.email)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One entry: `Name <email>`, `"Name" <email>` or a bare email.
fn parse_one(p: &str) -> Option<Mailbox> {
    let (name, email) = match (p.rfind('<'), p.rfind('>')) {
        (Some(a), Some(b)) if a < b && p[b + 1..].trim().is_empty() => {
            (p[..a].trim().trim_matches('"').trim(), p[a + 1..b].trim())
        }
        _ => ("", p),
    };
    is_email(email).then(|| Mailbox {
        name: name.to_owned(),
        email: email.to_owned(),
    })
}

/// Split an address list at commas and semicolons outside quotes and angle
/// brackets. Entries are trimmed; empty ones are dropped.
fn split_list(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut cur, mut quoted, mut angle) = (String::new(), false, false);
    for ch in input.chars() {
        match ch {
            '"' if !angle => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' | ';' if !quoted && !angle => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    parts.push(cur);
    parts
        .into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

fn is_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    let bad = |c: char| c.is_whitespace() || c.is_control() || "<>\"(),;:@[]\\".contains(c);
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !local.chars().any(bad)
        && !domain.chars().any(bad)
}

/// RFC 2047 `=?UTF-8?B?…?=` words, each at most 75 chars, never splitting a
/// character.
fn encoded_words(text: &str) -> Vec<String> {
    // 45 bytes of input -> 60 base64 chars + 12 for the wrapper.
    const MAX: usize = 45;
    let mut words = Vec::new();
    let mut start = 0;
    let mut end = 0;
    for (i, ch) in text.char_indices() {
        if i + ch.len_utf8() - start > MAX {
            words.push(&text[start..end]);
            start = i;
        }
        end = i + ch.len_utf8();
    }
    if start < text.len() {
        words.push(&text[start..]);
    }
    words
        .into_iter()
        .map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w)))
        .collect()
}

fn header_text(text: &str) -> String {
    if text.is_ascii() && !text.chars().any(|c| c.is_control()) {
        text.to_owned()
    } else {
        encoded_words(text).join("\r\n ")
    }
}

/// `Tue, 24 Nov 2026 09:05:00 +0000` from epoch ms (UTC).
fn rfc2822_date(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} +0000",
        WEEKDAYS[days.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize],
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// True when `subject` already starts with one of `prefixes` (any case,
/// colon right after, e.g. `RE:` or `Fwd:`).
fn has_prefix(subject: &str, prefixes: &[&str]) -> bool {
    let s = subject.trim_start();
    prefixes.iter().any(|p| {
        s.len() > p.len()
            && s.is_char_boundary(p.len())
            && s[..p.len()].eq_ignore_ascii_case(p)
            && s[p.len()..].starts_with(':')
    })
}

/// `Re: <subject>`, never `Re: Re:`.
pub fn reply_subject(subject: &str) -> String {
    if has_prefix(subject, &["re"]) {
        subject.trim().to_owned()
    } else {
        format!("Re: {}", subject.trim())
    }
}

/// `Fwd: <subject>`, never doubled (`Fw:` counts too).
pub fn forward_subject(subject: &str) -> String {
    if has_prefix(subject, &["fwd", "fw"]) {
        subject.trim().to_owned()
    } else {
        format!("Fwd: {}", subject.trim())
    }
}

/// Raw headers of the message a reply answers.
pub struct Original<'a> {
    pub from: &'a str,
    pub reply_to: &'a str,
    pub to: &'a str,
    pub cc: &'a str,
}

/// To and Cc of a reply. Reply goes to `Reply-To` when present, else to
/// `From`. Reply all adds the original To (to To) and Cc (to Cc). The
/// account's own address is left out, and each address is listed once. When
/// the original is our own message the reply goes to its recipients.
pub fn reply_recipients(o: &Original, all: bool, own: &str) -> (Vec<Mailbox>, Vec<Mailbox>) {
    let is_own = |m: &Mailbox| m.email.eq_ignore_ascii_case(own);
    let from = parse_header_addresses(o.from);
    let reply_to = parse_header_addresses(o.reply_to);
    let sender = if reply_to.is_empty() { from.clone() } else { reply_to };
    let ours = from.iter().any(is_own);
    let mut to: Vec<Mailbox> = if ours {
        parse_header_addresses(o.to)
    } else {
        sender
    };
    let mut cc = Vec::new();
    if all {
        if !ours {
            to.extend(parse_header_addresses(o.to));
        }
        cc = parse_header_addresses(o.cc);
    }
    let mut seen: Vec<String> = vec![own.to_ascii_lowercase()];
    let mut keep = |m: &Mailbox| {
        let e = m.email.to_ascii_lowercase();
        let new = !seen.contains(&e);
        seen.push(e);
        new
    };
    to.retain(&mut keep);
    cc.retain(&mut keep);
    (to, cc)
}

/// `References` of a reply: the original's `References` (or its
/// `In-Reply-To` when it has none) plus its `Message-ID`.
pub fn references(refs: &str, in_reply_to: &str, message_id: &str) -> String {
    let base = if refs.trim().is_empty() { in_reply_to } else { refs };
    let mut ids: Vec<&str> = base.split_whitespace().collect();
    if !message_id.is_empty() && !ids.contains(&message_id) {
        ids.push(message_id);
    }
    ids.join(" ")
}

/// Gmail-style plain-text quote: the attribution line, then each line of
/// the original prefixed with `> `.
pub fn quote_reply(attribution: &str, body: &str) -> String {
    let mut out = format!("{attribution}\n");
    for line in body.replace("\r\n", "\n").trim_end().lines() {
        if line.is_empty() || line.starts_with('>') {
            out.push('>');
        } else {
            out.push_str("> ");
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The original under a forward, Gmail-style, with its headers.
pub struct Forwarded<'a> {
    pub from: &'a str,
    pub date: &'a str,
    pub subject: &'a str,
    pub to: &'a str,
    pub cc: &'a str,
    pub body: &'a str,
}

impl Forwarded<'_> {
    pub fn text(&self) -> String {
        let mut out = String::from("---------- Forwarded message ---------\n");
        for (name, value) in [
            ("From", self.from),
            ("Date", self.date),
            ("Subject", self.subject),
            ("To", self.to),
            ("Cc", self.cc),
        ] {
            if !value.is_empty() {
                out.push_str(&format!("{name}: {value}\n"));
            }
        }
        out.push('\n');
        out.push_str(self.body.replace("\r\n", "\n").trim_end());
        out.push('\n');
        out
    }
}

/// A file sent with a message.
pub struct AttachmentPart<'a> {
    pub filename: &'a str,
    pub mime_type: &'a str,
    pub data: &'a [u8],
}

/// `Content-Type` / `Content-Disposition` parameters for a file name:
/// quoted ASCII, else RFC 2047 in `name` (old clients) and RFC 2231 in
/// `filename*`.
fn filename_params(name: &str) -> (String, String) {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || c == '"' || c == '\\' { '_' } else { c })
        .collect();
    if clean.is_ascii() {
        return (format!("name=\"{clean}\""), format!("filename=\"{clean}\""));
    }
    let mut pct = String::new();
    for b in clean.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            pct.push(b as char);
        } else {
            pct.push_str(&format!("%{b:02X}"));
        }
    }
    (
        format!("name=\"{}\"", encoded_words(&clean).join(" ")),
        format!("filename*=UTF-8''{pct}"),
    )
}

fn base64_lines(out: &mut String, data: &[u8]) {
    let encoded = STANDARD.encode(data);
    for line in encoded.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        out.push_str("\r\n");
    }
}

/// An outgoing message: plain text, or `multipart/alternative` (text + HTML)
/// when `html` is set, inside `multipart/mixed` when there are attachments.
/// Bcc stays in the headers: Gmail delivers to it and removes it from what
/// recipients get. `in_reply_to` / `references` are left out when empty.
pub struct PlainMessage<'a> {
    pub from: &'a Mailbox,
    pub to: &'a [Mailbox],
    pub cc: &'a [Mailbox],
    pub bcc: &'a [Mailbox],
    pub subject: &'a str,
    pub body: &'a str,
    /// HTML alternative of `body`; empty for plain text only.
    pub html: &'a str,
    pub date_ms: i64,
    /// `<…>`, chosen by the sender so a retry can find the message in
    /// Gmail (`rfc822msgid:`); empty: Gmail adds one.
    pub message_id: &'a str,
    pub in_reply_to: &'a str,
    pub references: &'a str,
    pub attachments: &'a [AttachmentPart<'a>],
}

impl PlainMessage<'_> {
    pub fn to_rfc822(&self) -> Vec<u8> {
        let mut out = String::new();
        let mut header = |name: &str, value: &str| {
            out.push_str(name);
            out.push_str(": ");
            out.push_str(value);
            out.push_str("\r\n");
        };
        let list = |v: &[Mailbox]| {
            v.iter()
                .map(Mailbox::header)
                .collect::<Vec<_>>()
                .join(",\r\n ")
        };
        header("Date", &rfc2822_date(self.date_ms));
        // One token, like In-Reply-To below.
        if let Some(id) = self.message_id.split_whitespace().next() {
            header("Message-ID", id);
        }
        header("From", &self.from.header());
        for (name, v) in [("To", self.to), ("Cc", self.cc), ("Bcc", self.bcc)] {
            if !v.is_empty() {
                header(name, &list(v));
            }
        }
        header("Subject", &header_text(self.subject));
        // One token: a line break from a received header cannot start a new header.
        if let Some(id) = self.in_reply_to.split_whitespace().next() {
            header("In-Reply-To", id);
        }
        if !self.references.is_empty() {
            // One id per line keeps long chains under the line limit.
            let folded = self.references.split_whitespace().collect::<Vec<_>>();
            header("References", &folded.join("\r\n "));
        }
        header("MIME-Version", "1.0");
        // `=_` never occurs in base64 lines.
        let mixed = format!("=_tidemail_m_{:x}", self.date_ms);
        if !self.attachments.is_empty() {
            out.push_str(&format!(
                "Content-Type: multipart/mixed; boundary=\"{mixed}\"\r\n\r\n--{mixed}\r\n"
            ));
        }
        let part = |out: &mut String, kind: &str, text: &str| {
            out.push_str(&format!("Content-Type: text/{kind}; charset=UTF-8\r\n"));
            out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
            let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
            base64_lines(out, text.as_bytes());
        };
        if self.html.is_empty() {
            part(&mut out, "plain", self.body);
        } else {
            let boundary = format!("=_tidemail_{:x}", self.date_ms);
            out.push_str(&format!(
                "Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n"
            ));
            for (kind, text) in [("plain", self.body), ("html", self.html)] {
                out.push_str(&format!("--{boundary}\r\n"));
                part(&mut out, kind, text);
            }
            out.push_str(&format!("--{boundary}--\r\n"));
        }
        if self.attachments.is_empty() {
            return out.into_bytes();
        }
        for a in self.attachments {
            let (name, filename) = filename_params(a.filename);
            let mime = if a.mime_type.is_empty() {
                "application/octet-stream"
            } else {
                a.mime_type
            };
            out.push_str(&format!(
                "--{mixed}\r\nContent-Type: {mime}; {name}\r\n\
                 Content-Disposition: attachment; {filename}\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n"
            ));
            base64_lines(&mut out, a.data);
        }
        out.push_str(&format!("--{mixed}--\r\n"));
        out.into_bytes()
    }
}

/// MIME type from a file name's extension (what compose attaches).
pub fn mime_for(filename: &str) -> &'static str {
    let ext = filename.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("txt" | "log") => "text/plain",
        Some("csv") => "text/csv",
        Some("htm" | "html") => "text/html",
        Some("md") => "text/markdown",
        Some("json") => "application/json",
        Some("xml") => "application/xml",
        Some("zip") => "application/zip",
        Some("ics") => "text/calendar",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_address_lists() {
        let v = parse_addresses(" a@b.co, \"Last, First\" <d@e.fr>; Ann Lee <g@h.io>,").unwrap();
        assert_eq!(
            v,
            vec![
                Mailbox { name: "".into(), email: "a@b.co".into() },
                Mailbox { name: "Last, First".into(), email: "d@e.fr".into() },
                Mailbox { name: "Ann Lee".into(), email: "g@h.io".into() },
            ]
        );
        assert!(parse_addresses("").unwrap().is_empty());
        for bad in ["bob", "a@b", "a b@c.de", "<>", "x@y.z, nope"] {
            assert!(parse_addresses(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_addresses("x@y.z, nope").unwrap_err(),
            "\u{201c}nope\u{201d} is not an email address"
        );
    }

    #[test]
    fn date_is_rfc2822() {
        assert_eq!(rfc2822_date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        // 2026-11-24 09:05:07 UTC
        assert_eq!(rfc2822_date(1_795_511_107_000), "Tue, 24 Nov 2026 09:05:07 +0000");
        assert_eq!(rfc2822_date(951_782_400_000), "Tue, 29 Feb 2000 00:00:00 +0000");
    }

    #[test]
    fn encoded_words_stay_short_and_whole() {
        let text = "Grüße aus Köln — 東京でお会いしましょう 🎉".repeat(3);
        let words = encoded_words(&text);
        assert!(words.len() > 1);
        let mut back = Vec::new();
        for w in &words {
            assert!(w.len() <= 75, "{w}");
            let b64 = w.strip_prefix("=?UTF-8?B?").unwrap().strip_suffix("?=").unwrap();
            let bytes = STANDARD.decode(b64).unwrap();
            assert!(std::str::from_utf8(&bytes).is_ok());
            back.extend(bytes);
        }
        assert_eq!(String::from_utf8(back).unwrap(), text);
    }

    #[test]
    fn builds_plain_message() {
        let from = Mailbox { name: "Me".into(), email: "me@x.io".into() };
        let to = parse_addresses("Zoë <z@y.io>, b@c.de").unwrap();
        let bcc = parse_addresses("hidden@c.de").unwrap();
        let raw = PlainMessage {
            from: &from,
            to: &to,
            cc: &[],
            bcc: &bcc,
            subject: "Café plans",
            body: "Hi\nsee you ☕\n",
            html: "",
            date_ms: 0,
            message_id: "",
            in_reply_to: "",
            references: "",
            attachments: &[],
        }
        .to_rfc822();
        let raw = String::from_utf8(raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(raw.is_ascii());
        assert!(head.contains("From: \"Me\" <me@x.io>\r\n"));
        assert!(head.contains("To: =?UTF-8?B?Wm/Dqw==?= <z@y.io>,\r\n b@c.de\r\n"));
        assert!(!head.contains("Cc:"));
        assert!(head.contains("Bcc: hidden@c.de\r\n"));
        assert!(head.contains("Subject: =?UTF-8?B?"));
        assert!(head.contains("Content-Type: text/plain; charset=UTF-8"));
        let decoded = STANDARD.decode(body.replace("\r\n", "")).unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "Hi\r\nsee you ☕\r\n");
    }

    #[test]
    fn builds_multipart_alternative() {
        let from = Mailbox { name: String::new(), email: "me@x.io".into() };
        let to = parse_addresses("ann@x.io").unwrap();
        let raw = PlainMessage {
            from: &from,
            to: &to,
            cc: &[],
            bcc: &[],
            subject: "Hi",
            body: "**Hi**\n",
            html: "<p><strong>Hi</strong></p>",
            date_ms: 255,
            message_id: "",
            in_reply_to: "",
            references: "",
            attachments: &[],
        }
        .to_rfc822();
        let raw = String::from_utf8(raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(head.ends_with(
            "MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"=_tidemail_ff\""
        ));
        let parts: Vec<&str> = body.split("--=_tidemail_ff").collect();
        assert_eq!(parts.len(), 4, "{body}");
        assert_eq!(parts[0], "");
        assert_eq!(parts[3], "--\r\n");
        let decode = |p: &str, kind: &str| {
            let (h, b) = p.split_once("\r\n\r\n").unwrap();
            assert_eq!(
                h,
                format!("\r\nContent-Type: text/{kind}; charset=UTF-8\r\nContent-Transfer-Encoding: base64")
            );
            String::from_utf8(STANDARD.decode(b.replace("\r\n", "")).unwrap()).unwrap()
        };
        assert_eq!(decode(parts[1], "plain"), "**Hi**\r\n");
        assert_eq!(decode(parts[2], "html"), "<p><strong>Hi</strong></p>");
    }

    #[test]
    fn subject_prefixes_are_not_doubled() {
        assert_eq!(reply_subject("Lunch"), "Re: Lunch");
        assert_eq!(reply_subject("Re: Lunch"), "Re: Lunch");
        assert_eq!(reply_subject("RE:Lunch"), "RE:Lunch");
        assert_eq!(reply_subject(" re: Lunch "), "re: Lunch");
        assert_eq!(reply_subject("Fwd: Lunch"), "Re: Fwd: Lunch");
        assert_eq!(reply_subject("Regarding lunch"), "Re: Regarding lunch");
        assert_eq!(reply_subject(""), "Re: ");
        assert_eq!(forward_subject("Lunch"), "Fwd: Lunch");
        assert_eq!(forward_subject("Fwd: Lunch"), "Fwd: Lunch");
        assert_eq!(forward_subject("FW: Lunch"), "FW: Lunch");
        assert_eq!(forward_subject("Re: Lunch"), "Fwd: Re: Lunch");
        assert_eq!(forward_subject("Für dich"), "Fwd: Für dich");
    }

    fn emails(v: &[Mailbox]) -> Vec<&str> {
        v.iter().map(|m| m.email.as_str()).collect()
    }

    #[test]
    fn reply_goes_to_reply_to_or_from() {
        let o = Original {
            from: "Ann <ann@x.io>",
            reply_to: "",
            to: "Me <me@x.io>, bob@x.io",
            cc: "carl@x.io",
        };
        let (to, cc) = reply_recipients(&o, false, "me@x.io");
        assert_eq!(emails(&to), ["ann@x.io"]);
        assert!(cc.is_empty());
        let o = Original { reply_to: "List <list@x.io>", ..o };
        let (to, _) = reply_recipients(&o, false, "me@x.io");
        assert_eq!(emails(&to), ["list@x.io"]);
    }

    #[test]
    fn reply_all_drops_own_address_and_duplicates() {
        let o = Original {
            from: "Ann <ann@x.io>",
            reply_to: "",
            to: "ME@x.io, \"Lee, Bob\" <bob@x.io>, undisclosed-recipients:;",
            cc: "carl@x.io, Ann <ANN@x.io>, me@x.io",
        };
        let (to, cc) = reply_recipients(&o, true, "me@x.io");
        assert_eq!(emails(&to), ["ann@x.io", "bob@x.io"]);
        assert_eq!(emails(&cc), ["carl@x.io"]);
        assert_eq!(to[1].name, "Lee, Bob");
        // Compose text parses back to the same list.
        assert_eq!(parse_addresses(&field_text(&to)).unwrap(), to);
        // Reply all to our own message: its recipients, not us.
        let o = Original {
            from: "Me <me@x.io>",
            reply_to: "",
            to: "ann@x.io, bob@x.io",
            cc: "carl@x.io",
        };
        let (to, cc) = reply_recipients(&o, true, "me@x.io");
        assert_eq!(emails(&to), ["ann@x.io", "bob@x.io"]);
        assert_eq!(emails(&cc), ["carl@x.io"]);
        let (to, cc) = reply_recipients(&o, false, "me@x.io");
        assert_eq!(emails(&to), ["ann@x.io", "bob@x.io"]);
        assert!(cc.is_empty());
    }

    #[test]
    fn references_chain() {
        assert_eq!(references("", "", "<a@x>"), "<a@x>");
        assert_eq!(references("<a@x>  <b@x>", "<b@x>", "<c@x>"), "<a@x> <b@x> <c@x>");
        assert_eq!(references("", "<b@x>", "<c@x>"), "<b@x> <c@x>");
        assert_eq!(references("<a@x>", "", "<a@x>"), "<a@x>");
        assert_eq!(references("", "", ""), "");
    }

    #[test]
    fn quotes_and_forwards() {
        let q = quote_reply("On Tue, 24 Nov 2026 at 09:05, Ann <ann@x.io> wrote:", "Hi\r\n\r\n> old\nbye\n");
        assert_eq!(
            q,
            "On Tue, 24 Nov 2026 at 09:05, Ann <ann@x.io> wrote:\n> Hi\n>\n>> old\n> bye\n"
        );
        let f = Forwarded {
            from: "Ann <ann@x.io>",
            date: "Tue, 24 Nov 2026 at 09:05",
            subject: "Lunch",
            to: "me@x.io",
            cc: "",
            body: "See you\n",
        }
        .text();
        assert_eq!(
            f,
            "---------- Forwarded message ---------\nFrom: Ann <ann@x.io>\n\
             Date: Tue, 24 Nov 2026 at 09:05\nSubject: Lunch\nTo: me@x.io\n\nSee you\n"
        );
    }

    #[test]
    fn reply_has_threading_headers() {
        let from = Mailbox { name: String::new(), email: "me@x.io".into() };
        let to = parse_addresses("ann@x.io").unwrap();
        let raw = PlainMessage {
            from: &from,
            to: &to,
            cc: &[],
            bcc: &[],
            subject: "Re: Lunch",
            body: "Yes",
            html: "",
            date_ms: 0,
            message_id: "",
            in_reply_to: "<b@x>",
            references: "<a@x> <b@x>",
            attachments: &[],
        }
        .to_rfc822();
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.contains("Subject: Re: Lunch\r\nIn-Reply-To: <b@x>\r\nReferences: <a@x>\r\n <b@x>\r\n"));
    }
    #[test]
    fn header_values_cannot_add_lines() {
        let from = Mailbox { name: String::new(), email: "me@x.io".into() };
        let to = vec![Mailbox { name: "Ann\r\nBcc: evil@x.io".into(), email: "ann@x.io".into() }];
        let files = [AttachmentPart {
            filename: "a\r\nBcc: evil@x.io\r\n--x.txt",
            mime_type: "",
            data: b"x",
        }];
        let raw = PlainMessage {
            from: &from,
            to: &to,
            cc: &[],
            bcc: &[],
            subject: "Re: Lunch",
            body: "Yes",
            html: "",
            date_ms: 0,
            message_id: "",
            in_reply_to: "<b@x>\r\nBcc: evil@x.io",
            references: "",
            attachments: &files,
        }
        .to_rfc822();
        let raw = String::from_utf8(raw).unwrap();
        assert!(!raw.lines().any(|l| l.starts_with("Bcc:") || l.starts_with("--x")), "{raw}");
        assert!(raw.contains("In-Reply-To: <b@x>\r\n"));
    }

    #[test]
    fn builds_multipart_mixed_with_files() {
        let from = Mailbox { name: String::new(), email: "me@x.io".into() };
        let to = parse_addresses("ann@x.io").unwrap();
        let files = [
            AttachmentPart { filename: "a.pdf", mime_type: "application/pdf", data: b"%PDF" },
            AttachmentPart { filename: "Grüße \"1\".txt", mime_type: "", data: &[0, 255] },
        ];
        let raw = PlainMessage {
            from: &from,
            to: &to,
            cc: &[],
            bcc: &[],
            subject: "Files",
            body: "Here\n",
            html: "<p>Here</p>",
            date_ms: 255,
            message_id: "",
            in_reply_to: "",
            references: "",
            attachments: &files,
        }
        .to_rfc822();
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.is_ascii());
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(head.ends_with("Content-Type: multipart/mixed; boundary=\"=_tidemail_m_ff\""));
        let parts: Vec<&str> = body.split("--=_tidemail_m_ff").collect();
        assert_eq!(parts.len(), 5, "{body}");
        assert_eq!(parts[4], "--\r\n");
        assert!(parts[1].starts_with("\r\nContent-Type: multipart/alternative; boundary=\"=_tidemail_ff\""));
        assert!(parts[1].contains("--=_tidemail_ff--\r\n"));
        let file = |p: &str| {
            let (h, b) = p.split_once("\r\n\r\n").unwrap();
            (h.to_owned(), STANDARD.decode(b.replace("\r\n", "")).unwrap())
        };
        let (h, data) = file(parts[2]);
        assert_eq!(
            h,
            "\r\nContent-Type: application/pdf; name=\"a.pdf\"\r\n\
             Content-Disposition: attachment; filename=\"a.pdf\"\r\n\
             Content-Transfer-Encoding: base64"
        );
        assert_eq!(data, b"%PDF");
        let (h, data) = file(parts[3]);
        assert!(h.contains("Content-Type: application/octet-stream; name=\"=?UTF-8?B?"), "{h}");
        assert!(h.contains("filename*=UTF-8''Gr%C3%BC%C3%9Fe%20_1_.txt"), "{h}");
        assert_eq!(data, [0, 255]);
        assert_eq!(mime_for("X.JPG"), "image/jpeg");
        assert_eq!(mime_for("noext"), "application/octet-stream");
    }
}
