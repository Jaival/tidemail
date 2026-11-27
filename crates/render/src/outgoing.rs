//! Outgoing mail (ADR 0004): compose's Markdown subset to HTML, the
//! signature block, Gmail-style quotes, and the marker ranges compose dims.
//!
//! The body is plain text with Markdown: bold, italic, links, lists, quotes,
//! inline code (and code blocks). Raw HTML is shown as text, never passed
//! through. A line break is a line break (mail, not documents). Headings are
//! not part of the subset: `# x` stays `# x`.

use std::ops::Range;

use pulldown_cmark::{html, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Line that starts the signature (RFC 3676 "-- ").
pub const SIG_DELIMITER: &str = "-- ";
/// First line of a forwarded original (`tidemail_gmail::compose::Forwarded`).
pub const FORWARD_MARKER: &str = "---------- Forwarded message ---------";

const QUOTE_STYLE: &str = "margin:0 0 0 .8ex;border-left:1px #ccc solid;padding-left:1ex";

/// Byte offset of the first line of `text` for which `is` holds.
fn line_start(text: &str, is: impl Fn(&str) -> bool) -> Option<usize> {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if is(line.trim_end_matches(['\n', '\r'])) {
            return Some(at);
        }
        at += line.len();
    }
    None
}

fn last_line_start(text: &str, is: impl Fn(&str) -> bool) -> Option<usize> {
    let mut found = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if is(line.trim_end_matches(['\n', '\r'])) {
            found = Some(at);
        }
        at += line.len();
    }
    found
}

fn is_delimiter(line: &str) -> bool {
    line.trim_end() == "--"
}

/// `body` split into your text, the signature (after its delimiter line)
/// and the forwarded original (from its marker line).
fn parts(body: &str) -> (&str, Option<&str>, Option<&str>) {
    let (main, forward) = match line_start(body, |l| l == FORWARD_MARKER) {
        Some(at) => (&body[..at], Some(&body[at..])),
        None => (body, None),
    };
    match last_line_start(main, is_delimiter) {
        Some(at) => {
            let after = main[at..].split_once('\n').map_or("", |(_, rest)| rest);
            (&main[..at], Some(after), forward)
        }
        None => (main, None, forward),
    }
}

/// The body compose opens with: `body` plus the signature block, above a
/// forwarded original. No change for an empty signature.
pub fn with_signature(body: &str, signature: &str) -> String {
    let signature = signature.trim_end();
    if signature.trim().is_empty() {
        return body.to_owned();
    }
    let (head, tail) = match line_start(body, |l| l == FORWARD_MARKER) {
        Some(at) => (&body[..at], &body[at..]),
        None => (body, ""),
    };
    let mut out = format!("{}\n\n{SIG_DELIMITER}\n{signature}", head.trim_end());
    if !tail.is_empty() {
        out.push_str("\n\n");
        out.push_str(tail);
    }
    out
}

/// The sender changed: replace `old`'s signature block with `new`'s. A body
/// without `old`'s block (edited, or none) only gets `new` added when it
/// has no signature at all.
pub fn swap_signature(body: &str, old: &str, new: &str) -> String {
    let (old, new) = (old.trim_end(), new.trim_end());
    let block = |s: &str| format!("\n\n{SIG_DELIMITER}\n{s}");
    if !old.trim().is_empty() {
        let old_block = block(old);
        let whole = body.match_indices(&old_block).find(|(at, _)| {
            let end = at + old_block.len();
            end == body.len() || body[end..].starts_with('\n')
        });
        if let Some((at, _)) = whole {
            let replacement = if new.trim().is_empty() { String::new() } else { block(new) };
            return format!("{}{replacement}{}", &body[..at], &body[at + old_block.len()..]);
        }
    }
    if parts(body).1.is_none() {
        return with_signature(body, new);
    }
    body.to_owned()
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => {}
            '\n' => out.push_str("<br>\n"),
            c => out.push(c),
        }
    }
    out
}

fn safe_url(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:"].iter().any(|s| lower.starts_with(s))
}

fn heading_marks(level: HeadingLevel) -> &'static str {
    match level {
        HeadingLevel::H1 => "# ",
        HeadingLevel::H2 => "## ",
        HeadingLevel::H3 => "### ",
        HeadingLevel::H4 => "#### ",
        HeadingLevel::H5 => "##### ",
        HeadingLevel::H6 => "###### ",
    }
}

/// The Markdown subset as HTML.
pub fn markdown_html(text: &str) -> String {
    let mut events: Vec<Event> = Vec::new();
    // Per open link / image: kept as a link (else only its text shows).
    let mut links: Vec<bool> = Vec::new();
    for event in Parser::new_ext(text, Options::empty()) {
        match event {
            Event::SoftBreak => events.push(Event::HardBreak),
            Event::Html(s) | Event::InlineHtml(s) => {
                let mut lines = s.split('\n').peekable();
                while let Some(line) = lines.next() {
                    if !line.is_empty() {
                        events.push(Event::Text(CowStr::from(line.to_owned())));
                    }
                    if lines.peek().is_some_and(|rest| !rest.is_empty()) {
                        events.push(Event::HardBreak);
                    }
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                events.push(Event::Start(Tag::Paragraph));
                events.push(Event::Text(heading_marks(level).into()));
            }
            Event::End(TagEnd::Heading(_)) => events.push(Event::End(TagEnd::Paragraph)),
            Event::Start(Tag::Link { link_type, dest_url, title, id })
            | Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let keep = safe_url(&dest_url);
                links.push(keep);
                if keep {
                    events.push(Event::Start(Tag::Link { link_type, dest_url, title, id }));
                }
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if links.pop().unwrap_or(false) {
                    events.push(Event::End(TagEnd::Link));
                }
            }
            e => events.push(e),
        }
    }
    let mut out = String::with_capacity(text.len() * 3 / 2);
    html::push_html(&mut out, events.into_iter());
    out
}

/// A plain-text reply quote ("On … wrote:" then `> ` lines) as Gmail's
/// `gmail_quote` block.
fn quote_html(quote: &str) -> String {
    let quote = quote.trim_end();
    let (attribution, rest) = quote.split_once('\n').unwrap_or((quote, ""));
    let original: Vec<&str> = rest
        .lines()
        .map(|l| l.strip_prefix("> ").or_else(|| l.strip_prefix('>')).unwrap_or(l))
        .collect();
    format!(
        "<div class=\"gmail_quote\"><div dir=\"auto\" class=\"gmail_attr\">{}<br></div>\
         <blockquote class=\"gmail_quote\" style=\"{QUOTE_STYLE}\">{}</blockquote></div>",
        escape_text(attribution),
        escape_text(&original.join("\n")),
    )
}

/// The HTML part of a message: your text (Markdown), the signature, then a
/// forwarded original or the reply `quote` (plain text, as in `ReplyRef`).
pub fn compose_html(body: &str, quote: &str) -> String {
    let (main, signature, forward) = parts(body);
    let mut out = String::from("<div dir=\"auto\">");
    out.push_str(&markdown_html(main));
    if let Some(sig) = signature {
        out.push_str("<div class=\"gmail_signature\">-- <br>");
        out.push_str(&markdown_html(sig));
        out.push_str("</div>");
    }
    out.push_str("</div>");
    if let Some(forward) = forward {
        out.push_str("<br><div class=\"gmail_quote\">");
        out.push_str(&escape_text(forward.trim_end()));
        out.push_str("</div>");
    }
    if !quote.trim().is_empty() {
        out.push_str("<br>");
        out.push_str(&quote_html(quote));
    }
    out
}

/// Byte ranges of Markdown markers in `text` (`**`, `_`, `` ` ``, `[`, `](url)`,
/// list bullets, `>`, code fences), for compose to dim. Ascending, disjoint.
pub fn markdown_markers(text: &str) -> Vec<Range<usize>> {
    let len = text.len();
    let mut covered = vec![false; len];
    let mut marker = vec![false; len];
    let mut tags: Vec<Range<usize>> = Vec::new();
    for (event, range) in Parser::new_ext(text, Options::empty()).into_offset_iter() {
        match event {
            Event::Text(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::Html(_)
            | Event::InlineHtml(_)
            | Event::Rule => covered[range].fill(true),
            Event::Code(_) => {
                let ticks = text[range.clone()].bytes().take_while(|b| *b == b'`').count();
                covered[range.clone()].fill(true);
                marker[range.start..range.start + ticks].fill(true);
                marker[range.end - ticks..range.end].fill(true);
            }
            Event::Start(
                Tag::Emphasis
                | Tag::Strong
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::Item
                | Tag::BlockQuote(_)
                | Tag::CodeBlock(_),
            ) => tags.push(range),
            _ => {}
        }
    }
    let bytes = text.as_bytes();
    for range in tags {
        for i in range {
            if !covered[i] && !bytes[i].is_ascii_whitespace() {
                marker[i] = true;
            }
        }
    }
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, m) in marker.into_iter().enumerate() {
        if !m {
            continue;
        }
        match out.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// Byte ranges of inline code and code blocks in `text` (ticks and fences
/// included), which spell check skips. Ascending.
pub fn code_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (event, range) in Parser::new_ext(text, Options::empty()).into_offset_iter() {
        if matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))) {
            match out.last_mut() {
                Some(r) if r.end >= range.start => r.end = r.end.max(range.end),
                _ => out.push(range),
            }
        }
    }
    out
}

/// Byte offset where the forwarded original starts (its marker line).
pub fn forward_start(body: &str) -> Option<usize> {
    line_start(body, |l| l == FORWARD_MARKER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_and_forward_ranges() {
        let t = "See `teh x` and\n\n```\nfn mian()\n```\nok\n---------- Forwarded message ---------\nFrom: a";
        let r = code_ranges(t);
        assert_eq!(&t[r[0].clone()], "`teh x`");
        assert!(t[r[1].clone()].contains("fn mian()"), "{r:?}");
        assert_eq!(&t[forward_start(t).unwrap()..][..10], "----------");
        assert_eq!(forward_start("no forward"), None);
    }

    #[test]
    fn subset_renders_and_html_is_escaped() {
        let h = markdown_html(
            "Hi **Ann**, see _this_ and `x<y`.\nNext line\n\n- one\n- [two](https://e.x/?a=1&b=2)\n\n> quoted\n\n<b onclick=x>raw</b> <script>alert(1)</script>\n# not a heading",
        );
        assert!(h.contains("<strong>Ann</strong>"), "{h}");
        assert!(h.contains("<em>this</em>"));
        assert!(h.contains("<code>x&lt;y</code>"));
        assert!(h.contains("see <em>this</em> and <code>x&lt;y</code>.<br />\nNext line"), "{h}");
        assert!(h.contains("<li>one</li>"));
        assert!(h.contains("<a href=\"https://e.x/?a=1&amp;b=2\">two</a>"), "{h}");
        assert!(h.contains("<blockquote>"));
        assert!(!h.contains("<b ") && !h.contains("<script"), "{h}");
        assert!(h.contains("&lt;b onclick=x&gt;raw&lt;/b&gt;"), "{h}");
        assert!(h.contains("# not a heading"), "{h}");
        assert!(!h.contains("<h1"));
    }

    #[test]
    fn unsafe_links_keep_only_their_text() {
        let h = markdown_html("[a](javascript:alert(1)) [b](file:///c:/x) ![i](https://e.x/i.png)");
        assert!(!h.contains("javascript") && !h.contains("file:"), "{h}");
        assert!(!h.contains("<img"), "{h}");
        assert!(h.contains("<a href=\"https://e.x/i.png\">i</a>"), "{h}");
    }

    #[test]
    fn signature_goes_in_and_swaps() {
        assert_eq!(with_signature("", "Ann\n*Tide*"), "\n\n-- \nAnn\n*Tide*");
        assert_eq!(with_signature("Hi", "  "), "Hi");
        let fwd = format!("\n\n{FORWARD_MARKER}\nFrom: x\n\nbody\n");
        assert_eq!(
            with_signature(&fwd, "Ann"),
            format!("\n\n-- \nAnn\n\n{FORWARD_MARKER}\nFrom: x\n\nbody\n")
        );
        let body = "Hello\n\n-- \nAnn";
        assert_eq!(swap_signature(body, "Ann", "Bob"), "Hello\n\n-- \nBob");
        assert_eq!(swap_signature(body, "Ann", ""), "Hello");
        assert_eq!(swap_signature("Hello", "", "Bob"), "Hello\n\n-- \nBob");
        // Edited signature: left alone.
        assert_eq!(swap_signature("Hi\n\n-- \nAnn L.", "Ann", "Bob"), "Hi\n\n-- \nAnn L.");
    }

    #[test]
    fn html_has_signature_forward_and_quote() {
        let body = format!("**Hi**\nThanks\n\n-- \nAnn\n[site](https://a.io)\n\n{FORWARD_MARKER}\nFrom: <x@y.z>\n\n*not md*\n");
        let h = compose_html(&body, "");
        assert!(h.contains("<strong>Hi</strong><br />\nThanks"), "{h}");
        // "Thanks" above "-- " is not a setext heading.
        assert!(!h.contains("<h2"), "{h}");
        assert!(h.contains("<div class=\"gmail_signature\">-- <br><p>Ann<br />\n<a href=\"https://a.io\">site</a></p>\n</div>"), "{h}");
        assert!(h.contains("<div class=\"gmail_quote\">---------- Forwarded message ---------<br>\nFrom: &lt;x@y.z&gt;<br>\n<br>\n*not md*</div>"), "{h}");
        let h = compose_html("Yes", "On Tue, Ann <a@x.io> wrote:\n> Lunch?\n>\n>> older\n");
        assert!(h.starts_with("<div dir=\"auto\"><p>Yes</p>\n</div><br><div class=\"gmail_quote\">"), "{h}");
        assert!(h.contains("gmail_attr\">On Tue, Ann &lt;a@x.io&gt; wrote:<br></div>"), "{h}");
        assert!(h.contains(&format!("style=\"{QUOTE_STYLE}\">Lunch?<br>\n<br>\n&gt; older</blockquote></div>")), "{h}");
    }

    #[test]
    fn markers_cover_syntax_only() {
        let text = "a **b** _c_ `d` [e](https://f)\n- g\n> h";
        let marks: Vec<&str> = markdown_markers(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(marks, ["**", "**", "_", "_", "`", "`", "[", "](https://f)", "-", ">"]);
        assert!(markdown_markers("plain *text with no close").is_empty());
        let text = "Hi **Ann**, see _this_ and `code`.\n- one\n> quoted <b>raw</b>\n\n-- \n**Alex**\n_Personal_ - [site](https://a.x)";
        let marks: Vec<&str> = markdown_markers(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(marks, ["**", "**", "_", "_", "`", "`", "-", ">", "**", "**", "_", "_", "[", "](https://a.x)"]);
        // Multi-byte text next to markers keeps char boundaries.
        let text = "**héllo** [ü](https://ü.x)";
        for r in markdown_markers(text) {
            assert!(text.is_char_boundary(r.start) && text.is_char_boundary(r.end));
        }
    }
}
