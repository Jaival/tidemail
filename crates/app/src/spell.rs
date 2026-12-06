//! Spell check (ADR 0004): Windows `ISpellChecker` on one worker thread
//! (COM objects stay there), plus the rules for what is checked.
//!
//! Only your own text is checked: the forwarded original, quote lines
//! (`>`), inline code / code blocks, Markdown markers, URLs, email
//! addresses, ALL-CAPS words and words with digits are blanked out before
//! the text reaches Windows. Blanking keeps byte offsets, so results map
//! straight back onto the body.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{mpsc, OnceLock},
};

use futures::channel::oneshot;
use tidemail_render::outgoing;

/// Suggestions shown in the menu.
pub const MAX_SUGGESTIONS: usize = 5;

/// One line of the body with skipped text blanked (same byte length).
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Byte offset of the line in the body.
    pub start: usize,
    pub masked: String,
}

impl Line {
    /// Worth sending to the checker (has a letter left).
    pub fn checkable(&self) -> bool {
        self.masked.chars().any(char::is_alphabetic)
    }
}

/// The body split into lines (without `\n`), skipped text blanked.
pub fn masked_lines(text: &str) -> Vec<Line> {
    let mut skip = vec![false; text.len()];
    let mut mark = |r: Range<usize>| skip[r].fill(true);
    if let Some(at) = outgoing::forward_start(text) {
        mark(at..text.len());
    }
    outgoing::code_ranges(text).into_iter().for_each(&mut mark);
    outgoing::markdown_markers(text).into_iter().for_each(&mut mark);
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with('>') {
            mark(at..at + line.len());
        }
        at += line.len();
    }
    for r in skipped_tokens(text) {
        mark(r);
    }
    let mut out = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let mut masked = String::with_capacity(line.len());
        for (i, ch) in line.char_indices() {
            if skip[start + i] {
                masked.extend(std::iter::repeat_n(' ', ch.len_utf8()));
            } else {
                masked.push(ch);
            }
        }
        out.push(Line { start, masked });
        start += line.len() + 1;
    }
    out
}

/// URLs, email addresses, ALL-CAPS words and words with digits.
fn skipped_tokens(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    // Whitespace-separated tokens: URLs and addresses.
    let mut token_start = None;
    for (i, ch) in text.char_indices().chain([(text.len(), ' ')]) {
        match (ch.is_whitespace(), token_start) {
            (false, None) => token_start = Some(i),
            (true, Some(s)) => {
                if let Some(r) = url_or_email(&text[s..i]) {
                    out.push(s + r.start..s + r.end);
                }
                token_start = None;
            }
            _ => {}
        }
    }
    // Word runs (letters, digits, inner apostrophes).
    let mut word_start = None;
    for (i, ch) in text.char_indices().chain([(text.len(), ' ')]) {
        let part = ch.is_alphanumeric() || matches!(ch, '\'' | '’');
        match (part, word_start) {
            (true, None) => word_start = Some(i),
            (false, Some(s)) => {
                let w = &text[s..i];
                let letters = w.chars().filter(|c| c.is_alphabetic()).count();
                let caps = letters >= 2 && !w.chars().any(char::is_lowercase);
                if caps || w.chars().any(|c| c.is_numeric()) {
                    out.push(s..i);
                }
                word_start = None;
            }
            _ => {}
        }
    }
    out
}

/// The URL or address inside a whitespace-separated token, if any
/// (`[text](https://…)` keeps its text).
fn url_or_email(token: &str) -> Option<Range<usize>> {
    let lower = token.to_ascii_lowercase();
    let scheme_start = |at: usize| {
        token[..at]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || "+.-".contains(c)))
            .map_or(0, |i| i + 1)
    };
    if let Some(at) = lower.find("://") {
        return Some(scheme_start(at)..token.len());
    }
    for prefix in ["www.", "mailto:"] {
        if let Some(at) = lower.find(prefix) {
            if at == 0 || !token.as_bytes()[at - 1].is_ascii_alphanumeric() {
                return Some(at..token.len());
            }
        }
    }
    let (user, host) = token.split_once('@')?;
    let user = user.trim_start_matches(|c: char| "<([{\"'".contains(c));
    (!user.is_empty() && host.contains('.')).then_some(0..token.len())
}

/// The language to use: the first wish that is installed, else one with
/// the same primary tag (`en-IN` → `en-US`), else the first installed.
pub fn pick_language(wishes: &[String], installed: &[String]) -> Option<String> {
    let primary = |t: &str| t.split('-').next().unwrap_or("").to_ascii_lowercase();
    let wishes: Vec<&String> = wishes.iter().filter(|w| !w.is_empty()).collect();
    for w in &wishes {
        if let Some(l) = installed.iter().find(|l| l.eq_ignore_ascii_case(w)) {
            return Some(l.clone());
        }
    }
    for w in &wishes {
        if let Some(l) = installed.iter().find(|l| primary(l) == primary(w)) {
            return Some(l.clone());
        }
    }
    installed.first().cloned()
}

/// The Windows display language (`en-US`), else the user locale.
pub fn windows_language() -> Vec<String> {
    use windows::Win32::Globalization::{
        GetUserDefaultLocaleName, GetUserDefaultUILanguage, LCIDToLocaleName,
    };
    let mut out = Vec::new();
    let mut buf = [0u16; 85];
    // SAFETY: both write at most `buf.len()` units and return the length
    // including the terminator (0 on failure).
    unsafe {
        let n = LCIDToLocaleName(GetUserDefaultUILanguage() as u32, Some(&mut buf), 0);
        if n > 1 {
            out.push(String::from_utf16_lossy(&buf[..n as usize - 1]));
        }
        let n = GetUserDefaultLocaleName(&mut buf);
        if n > 1 {
            out.push(String::from_utf16_lossy(&buf[..n as usize - 1]));
        }
    }
    out
}

/// "English (United Kingdom)" for `en-GB`, in the Windows language; the
/// tag itself when Windows has no name for it.
pub fn display_name(tag: &str) -> String {
    use windows::core::PCWSTR;
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SLOCALIZEDDISPLAYNAME};
    let wide: Vec<u16> = tag.encode_utf16().chain([0]).collect();
    let mut buf = [0u16; 128];
    // SAFETY: `wide` is null-terminated; the call writes at most `buf.len()`
    // units and returns the length including the terminator (0 on failure).
    let n = unsafe {
        GetLocaleInfoEx(PCWSTR(wide.as_ptr()), LOCALE_SLOCALIZEDDISPLAYNAME, Some(&mut buf))
    };
    match n {
        n if n > 1 => String::from_utf16_lossy(&buf[..n as usize - 1]),
        _ => tag.to_owned(),
    }
}

enum Job {
    Check {
        lang: String,
        lines: Vec<String>,
        reply: oneshot::Sender<Vec<Vec<Range<usize>>>>,
    },
    Suggest {
        lang: String,
        word: String,
        reply: oneshot::Sender<Vec<String>>,
    },
    Add {
        lang: String,
        word: String,
    },
    Languages {
        reply: oneshot::Sender<Vec<String>>,
    },
}

fn send(job: Job) {
    static TX: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("tidemail-spell".into())
            .spawn(move || worker::run(rx))
            .expect("spawn spell thread");
        tx
    });
    let _ = tx.send(job);
}

/// Misspelled byte ranges per line (line-relative). Empty when Windows
/// spell check is not available.
pub async fn check(lang: String, lines: Vec<String>) -> Vec<Vec<Range<usize>>> {
    let (reply, rx) = oneshot::channel();
    send(Job::Check { lang, lines, reply });
    rx.await.unwrap_or_default()
}

/// Up to `MAX_SUGGESTIONS` replacements for `word`.
pub async fn suggest(lang: String, word: String) -> Vec<String> {
    let (reply, rx) = oneshot::channel();
    send(Job::Suggest { lang, word, reply });
    rx.await.unwrap_or_default()
}

/// Add `word` to the Windows user dictionary.
pub fn add(lang: String, word: String) {
    send(Job::Add { lang, word });
}

static INSTALLED: OnceLock<Vec<String>> = OnceLock::new();

/// Headless tests: no installed languages, so compose never starts the
/// spell thread (its wake-ups break the deterministic test scheduler).
#[cfg(test)]
pub fn disable_for_tests() {
    let _ = INSTALLED.set(Vec::new());
}

/// Installed spell check languages (BCP 47 tags); asked once per run.
pub async fn languages() -> Vec<String> {
    if let Some(l) = INSTALLED.get() {
        return l.clone();
    }
    let (reply, rx) = oneshot::channel();
    send(Job::Languages { reply });
    let l = rx.await.unwrap_or_default();
    INSTALLED.get_or_init(|| l).clone()
}

/// `languages()` once it has answered, else empty.
pub fn installed() -> &'static [String] {
    INSTALLED.get().map_or(&[], Vec::as_slice)
}

mod worker {
    use super::*;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Globalization::{
        ISpellChecker, ISpellCheckerFactory, ISpellingError, SpellCheckerFactory,
        CORRECTIVE_ACTION_GET_SUGGESTIONS, CORRECTIVE_ACTION_REPLACE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, IEnumString, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Read and free a COM-allocated string.
    unsafe fn take(p: PWSTR) -> String {
        // SAFETY: `p` is a null-terminated string from COM.
        let s = unsafe { p.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    fn strings(e: &IEnumString, max: usize) -> Vec<String> {
        let mut out = Vec::new();
        while out.len() < max {
            let mut item = [PWSTR::null()];
            let mut got = 0u32;
            // SAFETY: one slot, `got` tells whether it was filled.
            let hr = unsafe { e.Next(&mut item, Some(&mut got)) };
            if hr.is_err() || got == 0 {
                break;
            }
            out.push(unsafe { take(item[0]) });
        }
        out
    }

    struct Worker {
        factory: Option<ISpellCheckerFactory>,
        checkers: HashMap<String, Option<ISpellChecker>>,
    }

    impl Worker {
        fn checker(&mut self, lang: &str) -> Option<&ISpellChecker> {
            let factory = self.factory.as_ref()?;
            self.checkers
                .entry(lang.to_owned())
                .or_insert_with(|| {
                    let tag = wide(lang);
                    // SAFETY: `tag` is null-terminated and outlives the call.
                    unsafe { factory.CreateSpellChecker(PCWSTR(tag.as_ptr())) }
                        .map_err(|e| eprintln!("tidemail: spell checker {lang}: {e}"))
                        .ok()
                })
                .as_ref()
        }

        fn check_line(checker: &ISpellChecker, line: &str) -> Vec<Range<usize>> {
            let mut units = Vec::with_capacity(line.len() + 1);
            // Byte offset of each UTF-16 unit (and of the end).
            let mut byte_at = Vec::with_capacity(line.len() + 1);
            for (i, ch) in line.char_indices() {
                let mut buf = [0u16; 2];
                for u in ch.encode_utf16(&mut buf) {
                    units.push(*u);
                    byte_at.push(i);
                }
            }
            byte_at.push(line.len());
            units.push(0);
            // SAFETY: `units` is null-terminated and outlives the call.
            let Ok(errors) = (unsafe { checker.Check(PCWSTR(units.as_ptr())) }) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            loop {
                let mut e: Option<ISpellingError> = None;
                // SAFETY: S_OK fills `e`; S_FALSE ends the list.
                let hr = unsafe { errors.Next(&mut e) };
                let (true, Some(e)) = (hr.0 == 0, e) else { break };
                let (Ok(start), Ok(len), Ok(action)) =
                    (unsafe { (e.StartIndex(), e.Length(), e.CorrectiveAction()) })
                else {
                    continue;
                };
                // DELETE (a repeated word) is not a misspelling.
                if action != CORRECTIVE_ACTION_GET_SUGGESTIONS && action != CORRECTIVE_ACTION_REPLACE {
                    continue;
                }
                let (s, end) = (start as usize, (start + len) as usize);
                if end < byte_at.len() && s < end {
                    out.push(byte_at[s]..byte_at[end]);
                }
            }
            out
        }

        fn job(&mut self, job: Job) {
            match job {
                Job::Check { lang, lines, reply } => {
                    let result = match self.checker(&lang) {
                        Some(c) => lines.iter().map(|l| Self::check_line(c, l)).collect(),
                        None => vec![Vec::new(); lines.len()],
                    };
                    let _ = reply.send(result);
                }
                Job::Suggest { lang, word, reply } => {
                    let w = wide(&word);
                    let out = self
                        .checker(&lang)
                        // SAFETY: `w` is null-terminated and outlives the call.
                        .and_then(|c| unsafe { c.Suggest(PCWSTR(w.as_ptr())) }.ok())
                        .map(|e| strings(&e, MAX_SUGGESTIONS))
                        .unwrap_or_default();
                    let _ = reply.send(out);
                }
                Job::Add { lang, word } => {
                    let w = wide(&word);
                    if let Some(c) = self.checker(&lang) {
                        // SAFETY: as above.
                        if let Err(e) = unsafe { c.Add(PCWSTR(w.as_ptr())) } {
                            eprintln!("tidemail: add to dictionary: {e}");
                        }
                    }
                }
                Job::Languages { reply } => {
                    let out = self
                        .factory
                        .as_ref()
                        .and_then(|f| unsafe { f.SupportedLanguages() }.ok())
                        .map(|e| strings(&e, 256))
                        .unwrap_or_default();
                    let _ = reply.send(out);
                }
            }
        }
    }

    pub fn run(rx: mpsc::Receiver<Job>) {
        // SAFETY: this thread joins the MTA once and keeps every COM object.
        let factory = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER)
        };
        let mut w = Worker {
            factory: factory
                .map_err(|e| eprintln!("tidemail: spell check unavailable: {e}"))
                .ok(),
            checkers: HashMap::new(),
        };
        for job in rx {
            w.job(job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(text: &str) -> String {
        masked_lines(text)
            .iter()
            .map(|l| l.masked.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" | ")
    }

    #[test]
    fn skips_what_is_not_your_prose() {
        let t = "Hi **Ann**, see `teh code` at https://x.io/teh or mail bob@x.io.\n\
                 NASA and ABC sent v2 and 3rd teh.\n\
                 > quoted teh\n\
                 [link](https://x.io) don't\n\
                 ---------- Forwarded message ---------\nFrom: teh";
        assert_eq!(kept(t), "Hi Ann , see at or mail | and sent and teh. | link don't");
    }

    #[test]
    fn masked_lines_keep_offsets() {
        let t = "héllo `wörld`\nsecond ünï";
        let lines = masked_lines(t);
        assert_eq!(lines.len(), 2);
        for l in &lines {
            assert_eq!(l.masked.len(), t[l.start..].split('\n').next().unwrap().len());
        }
        assert_eq!(&t[lines[1].start..lines[1].start + 6], "second");
        assert!(!lines[0].masked.contains("wörld"));
    }

    #[test]
    fn language_pick() {
        let installed = vec!["en-US".to_string(), "fr-FR".to_string()];
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_language(&s(&["fr-fr"]), &installed).as_deref(), Some("fr-FR"));
        assert_eq!(pick_language(&s(&["de-DE", "en-IN"]), &installed).as_deref(), Some("en-US"));
        assert_eq!(pick_language(&s(&["", "ja-JP"]), &installed).as_deref(), Some("en-US"));
        assert_eq!(pick_language(&s(&["en-US"]), &[]), None);
        assert!(display_name("en-US").starts_with("English"));
    }

    /// Talks to Windows; needs an installed English spell checker.
    #[test]
    fn windows_finds_misspellings() {
        let installed = futures::executor::block_on(languages());
        let Some(lang) = pick_language(&["en-US".into()], &installed) else {
            eprintln!("no spell check languages installed; skipped");
            return;
        };
        if !lang.starts_with("en") {
            eprintln!("no English spell checker; skipped");
            return;
        }
        let lines = vec!["Thsi is a sentense.".to_string(), "All fine here.".to_string()];
        let r = futures::executor::block_on(check(lang.clone(), lines.clone()));
        let words: Vec<&str> = r[0].iter().map(|x| &lines[0][x.clone()]).collect();
        assert_eq!(words, ["Thsi", "sentense"]);
        assert!(r[1].is_empty());
        let s = futures::executor::block_on(suggest(lang, "sentense".into()));
        assert!(s.iter().any(|w| w == "sentence"), "{s:?}");
        assert!(s.len() <= MAX_SUGGESTIONS);
    }
}
