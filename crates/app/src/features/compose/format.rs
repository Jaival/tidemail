//! Formatting buttons and keys (ADR 0004): each turns the selection of the
//! compose body into Markdown, or removes it again. Pure text functions; the
//! form applies the result as one edit (one undo step).

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Code,
    Link,
    Bullets,
    Numbers,
    Quote,
}

/// Replace `range` of the old text with `text`, then select `select`
/// (offsets in the new text). All offsets are bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub select: Range<usize>,
}

/// The edit that applies (or removes) `style` at `sel` in `text`.
pub fn apply(text: &str, sel: Range<usize>, style: Style) -> Edit {
    let sel = sel.start.min(text.len())..sel.end.min(text.len());
    match style {
        Style::Bold => inline(text, sel, "**"),
        Style::Italic => inline(text, sel, "*"),
        Style::Code if text[sel.clone()].contains('\n') => fence(text, sel),
        Style::Code => inline(text, sel, "`"),
        Style::Link => link(text, sel),
        Style::Bullets | Style::Numbers | Style::Quote => block(text, sel, style),
    }
}

/// Length of the run of `c` that ends at `at`.
fn run_before(text: &str, at: usize, c: char) -> usize {
    text[..at].chars().rev().take_while(|&x| x == c).count()
}

/// Length of the run of `c` that starts at `at`.
fn run_after(text: &str, at: usize, c: char) -> usize {
    text[at..].chars().take_while(|&x| x == c).count()
}

/// The marker run around a selection says it already has the style:
/// bold is a run of 2 or 3 (bold italic), italic a run of 1 or 3.
fn has_marker(run: usize, marker: &str) -> bool {
    match marker {
        "**" => run == 2 || run == 3,
        "*" => run == 1 || run == 3,
        _ => run == 1,
    }
}

/// Where the text of a line starts, after indentation and a list or quote marker.
fn content_start(line: &str) -> usize {
    let mut at = line.len() - line.trim_start().len();
    loop {
        let rest = &line[at..];
        let marker = if rest.starts_with("> ") || rest.starts_with("- ") || rest.starts_with("* ") {
            2
        } else {
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            if digits > 0 && rest[digits..].starts_with(". ") {
                digits + 2
            } else {
                0
            }
        };
        if marker == 0 {
            return at;
        }
        at += marker;
    }
}

/// Byte ranges of the lines (without their line breaks) that `sel` touches.
fn lines_of(text: &str, sel: &Range<usize>) -> Range<usize> {
    let start = text[..sel.start].rfind('\n').map_or(0, |i| i + 1);
    // A selection that ends at a line start does not take in that line.
    let end_at = if sel.end > sel.start && text[..sel.end].ends_with('\n') {
        sel.end - 1
    } else {
        sel.end
    };
    let end = text[end_at..].find('\n').map_or(text.len(), |i| end_at + i);
    start..end.max(start)
}

/// Bold, italic, inline code. Spaces at the selection edges stay outside
/// the markers (`** x**` is not Markdown). A selection over several lines
/// marks each line on its own (emphasis does not cross paragraphs).
fn inline(text: &str, sel: Range<usize>, marker: &str) -> Edit {
    let c = marker.chars().next().expect("marker");
    let m = marker.len();
    if sel.is_empty() || text[sel.clone()].trim().is_empty() {
        // Caret between new markers, or out of markers around it.
        let at = sel.start;
        let around = has_marker(run_before(text, at, c), marker)
            && has_marker(run_after(text, at, c), marker)
            && text[at - m..at + m] == *marker.repeat(2);
        if around {
            return Edit {
                range: at - m..at + m,
                text: String::new(),
                select: at - m..at - m,
            };
        }
        return Edit {
            range: sel.clone(),
            text: marker.repeat(2),
            select: sel.start + m..sel.start + m,
        };
    }
    let lines = lines_of(text, &sel);
    let block = &text[lines.clone()];
    if block.contains('\n') {
        // Each line's own part of the selection, trimmed and after its marker.
        let mut parts = Vec::new();
        let mut at = lines.start;
        for line in block.split('\n') {
            let line_range = at..at + line.len();
            let start = sel.start.max(line_range.start + content_start(line));
            let end = sel.end.min(line_range.end);
            if start < end {
                let s = &text[start..end];
                let lead = s.len() - s.trim_start().len();
                let trail = s.len() - s.trim_end().len();
                if lead + trail < s.len() {
                    let (s, e) = (start + lead, end - trail);
                    // Markers inside the selection count as around it.
                    let inner = &text[s..e];
                    let marked = inner.len() >= 2 * m
                        && inner.starts_with(marker)
                        && inner.ends_with(marker)
                        && has_marker(run_after(text, s, c), marker)
                        && has_marker(run_before(text, e, c), marker);
                    parts.push(if marked { (s + m, e - m) } else { (s, e) });
                }
            }
            at = line_range.end + 1;
        }
        let wrapped = |&(s, e): &(usize, usize)| {
            has_marker(run_before(text, s, c), marker) && has_marker(run_after(text, e, c), marker)
        };
        let remove = !parts.is_empty() && parts.iter().all(wrapped);
        let mut out = String::new();
        let mut last = lines.start;
        for (s, e) in &parts {
            if remove {
                out.push_str(&text[last..s - m]);
                out.push_str(&text[*s..*e]);
                last = e + m;
            } else {
                out.push_str(&text[last..*s]);
                out.push_str(marker);
                out.push_str(&text[*s..*e]);
                out.push_str(marker);
                last = *e;
            }
        }
        out.push_str(&text[last..lines.end]);
        let len = out.len();
        return Edit {
            range: lines.clone(),
            text: out,
            select: lines.start..lines.start + len,
        };
    }
    let s = &text[sel.clone()];
    let (start, end) = (
        sel.start + (s.len() - s.trim_start().len()),
        sel.end - (s.len() - s.trim_end().len()),
    );
    // The markers are inside the selection: `**word**` selected.
    let inner = &text[start..end];
    if inner.len() >= 2 * m
        && inner.starts_with(marker)
        && inner.ends_with(marker)
        && has_marker(run_after(text, start, c), marker)
        && has_marker(run_before(text, end, c), marker)
    {
        let core = inner[m..inner.len() - m].to_string();
        let len = core.len();
        return Edit {
            range: start..end,
            text: core,
            select: start..start + len,
        };
    }
    // The markers are just outside it: `word` selected in `**word**`.
    if start >= m
        && end + m <= text.len()
        && has_marker(run_before(text, start, c), marker)
        && has_marker(run_after(text, end, c), marker)
    {
        return Edit {
            range: start - m..end + m,
            text: inner.to_string(),
            select: start - m..end - m,
        };
    }
    Edit {
        range: start..end,
        text: format!("{marker}{inner}{marker}"),
        select: start + m..end + m,
    }
}

/// Code over several lines: a fenced block on its own lines.
fn fence(text: &str, sel: Range<usize>) -> Edit {
    let lines = lines_of(text, &sel);
    let block = &text[lines.clone()];
    if let Some(inner) = block
        .strip_prefix("```\n")
        .and_then(|b| b.strip_suffix("\n```"))
    {
        let len = inner.len();
        return Edit {
            range: lines.clone(),
            text: inner.to_string(),
            select: lines.start..lines.start + len,
        };
    }
    Edit {
        range: lines.clone(),
        text: format!("```\n{block}\n```"),
        select: lines.start + 4..lines.start + 4 + block.len(),
    }
}

/// `[text](url)`: the URL part is selected to type over. A selected URL
/// becomes the target, with the caret in the empty text.
fn link(text: &str, sel: Range<usize>) -> Edit {
    let s = &text[sel.clone()];
    let (start, end) = (
        sel.start + (s.len() - s.trim_start().len()),
        sel.end - (s.len() - s.trim_end().len()).min(s.len()),
    );
    let inner = if start < end { &text[start..end] } else { "" };
    let (start, end) = if inner.is_empty() { (sel.start, sel.end) } else { (start, end) };
    if inner.starts_with("http://") || inner.starts_with("https://") || inner.starts_with("mailto:") {
        return Edit {
            range: start..end,
            text: format!("[]({inner})"),
            select: start + 1..start + 1,
        };
    }
    const URL: &str = "https://";
    let out = format!("[{inner}]({URL})");
    let url_at = start + 1 + inner.len() + 2;
    Edit {
        range: start..end,
        text: out,
        select: url_at..url_at + URL.len(),
    }
}

/// The list or quote marker a line starts with, after indentation.
fn line_marker(line: &str, style: Style) -> Option<usize> {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    let len = match style {
        Style::Quote => rest.starts_with("> ").then_some(2),
        _ => {
            if rest.starts_with("- ") || rest.starts_with("* ") {
                Some(2)
            } else {
                let digits = rest.chars().take_while(char::is_ascii_digit).count();
                (digits > 0 && rest[digits..].starts_with(". ")).then_some(digits + 2)
            }
        }
    }?;
    Some(indent + len)
}

/// Bulleted list, numbered list, quote: a marker at the start of every
/// non-blank line the selection touches. When all lines have the marker
/// already, it is removed. A list replaces the other kind of list.
fn block(text: &str, sel: Range<usize>, style: Style) -> Edit {
    let lines = lines_of(text, &sel);
    let block = &text[lines.clone()];
    let kind_of = |line: &str| -> Option<Style> {
        let end = line_marker(line, style)?;
        Some(match style {
            Style::Quote => Style::Quote,
            _ if line[..end].trim_start().starts_with(['-', '*']) => Style::Bullets,
            _ => Style::Numbers,
        })
    };
    let filled: Vec<&str> = block.split('\n').filter(|l| !l.trim().is_empty()).collect();
    let remove = !filled.is_empty() && filled.iter().all(|l| kind_of(l) == Some(style));
    let mut n = 0;
    let out: Vec<String> = block
        .split('\n')
        .map(|line| {
            if line.trim().is_empty() && !filled.is_empty() {
                return line.to_string();
            }
            let bare = match line_marker(line, style) {
                Some(end) => &line[end..],
                None => line,
            };
            if remove {
                return bare.to_string();
            }
            n += 1;
            match style {
                Style::Bullets => format!("- {bare}"),
                Style::Numbers => format!("{n}. {bare}"),
                _ => format!("> {line}"),
            }
        })
        .collect();
    let out = out.join("\n");
    let len = out.len();
    // A caret on an empty line ends up after the new marker.
    let select = if sel.is_empty() && block.is_empty() {
        lines.start + len..lines.start + len
    } else {
        lines.start..lines.start + len
    };
    Edit {
        range: lines,
        text: out,
        select,
    }
}

#[cfg(test)]
mod tests {
    use tidemail_render::outgoing::markdown_html;

    use super::*;

    /// Apply to `text` where `[` and `]` mark the selection; the result with
    /// its selection marked the same way.
    fn run(marked: &str, style: Style) -> String {
        let start = marked.find('[').unwrap();
        let end = marked.find(']').unwrap() - 1;
        let text = marked.replacen('[', "", 1).replacen(']', "", 1);
        let e = apply(&text, start..end, style);
        let mut out = text.clone();
        out.replace_range(e.range.clone(), &e.text);
        out.insert(e.select.end, ']');
        out.insert(e.select.start, '[');
        out
    }

    fn html(marked: &str) -> String {
        markdown_html(&marked.replace(['[', ']'], ""))
    }

    #[test]
    fn bold_wraps_and_unwraps() {
        assert_eq!(run("a [word] b", Style::Bold), "a **[word]** b");
        assert_eq!(run("a **[word]** b", Style::Bold), "a [word] b");
        assert_eq!(run("a [**word**] b", Style::Bold), "a [word] b");
        assert!(html(&run("a [word] b", Style::Bold)).contains("<strong>word</strong>"));
    }

    #[test]
    fn spaces_at_the_edges_stay_outside() {
        assert_eq!(run("a[ word ]b", Style::Bold), "a **[word]** b");
        assert!(html(&run("a[ word ]b", Style::Italic)).contains("<em>word</em>"));
    }

    #[test]
    fn empty_selection_puts_the_caret_between_markers() {
        assert_eq!(run("a [] b", Style::Bold), "a **[]** b");
        assert_eq!(run("a **[]** b", Style::Bold), "a [] b");
        assert_eq!(run("[]", Style::Italic), "*[]*");
        assert_eq!(run("[]", Style::Code), "`[]`");
    }

    #[test]
    fn italic_and_bold_tell_their_markers_apart() {
        // Italic inside bold adds a third star; bold on italic too.
        assert_eq!(run("**[x]**", Style::Italic), "***[x]***");
        assert_eq!(run("***[x]***", Style::Italic), "**[x]**");
        assert_eq!(run("***[x]***", Style::Bold), "*[x]*");
        assert!(html(&run("**[x]**", Style::Italic)).contains("<em><strong>x</strong></em>"));
    }

    #[test]
    fn several_lines_are_marked_one_by_one() {
        let r = run("[one\n\ntwo]", Style::Bold);
        assert_eq!(r, "[**one**\n\n**two**]");
        let h = html(&r);
        assert!(h.contains("<strong>one</strong>") && h.contains("<strong>two</strong>"));
        assert_eq!(run(&r, Style::Bold), "[one\n\ntwo]");
        // List markers stay outside.
        assert_eq!(run("[- a\n- b]", Style::Italic), "[- *a*\n- *b*]");
    }

    #[test]
    fn unicode_is_kept_whole() {
        assert_eq!(run("é [中文 👍🏽] ü", Style::Bold), "é **[中文 👍🏽]** ü");
        assert_eq!(run("[ü\nß]", Style::Italic), "[*ü*\n*ß*]");
    }

    #[test]
    fn code_is_inline_or_a_fence() {
        assert_eq!(run("run [ls -l] now", Style::Code), "run `[ls -l]` now");
        let r = run("[a\nb]", Style::Code);
        assert_eq!(r, "```\n[a\nb]\n```");
        assert!(html(&r).contains("<pre><code>a\nb\n</code></pre>"));
        assert_eq!(run("[```\na\nb\n```]", Style::Code), "[a\nb]");
    }

    #[test]
    fn link_selects_the_url_to_type() {
        let e = apply("see docs here", 4..8, Style::Link);
        assert_eq!(e.text, "[docs](https://)");
        assert_eq!(&"see [docs](https://) here"[e.select.clone()], "https://");
        let e = apply("go https://x.test", 3..17, Style::Link);
        assert_eq!(e.text, "[](https://x.test)");
        assert_eq!(e.select, 4..4);
        assert!(markdown_html("[docs](https://x.test)").contains("<a href=\"https://x.test\">docs</a>"));
    }

    #[test]
    fn lists_and_quotes_mark_every_line() {
        assert_eq!(run("[a\nb]", Style::Bullets), "[- a\n- b]");
        assert_eq!(run("[- a\n- b]", Style::Bullets), "[a\nb]");
        assert_eq!(run("[a\n\nb]", Style::Numbers), "[1. a\n\n2. b]");
        assert_eq!(run("[- a\n- b]", Style::Numbers), "[1. a\n2. b]");
        assert_eq!(run("x\nl[in]e\ny", Style::Quote), "x\n[> line]\ny");
        assert_eq!(run("[> a\n> b]", Style::Quote), "[a\nb]");
        assert_eq!(run("[]", Style::Bullets), "- []");
        assert!(html(&run("[a\nb]", Style::Numbers)).contains("<ol>"));
        assert!(html(&run("[a\nb]", Style::Quote)).contains("<blockquote"));
    }
}
