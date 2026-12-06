//! Compose a message (ADR 0004): To, Cc / Bcc behind a toggle, Subject, and
//! a plain-text body in `gpui-component`'s `Editor` set up for prose (slice
//! 0). A new message takes the reader pane (full width in Command); a reply,
//! reply all or forward (slice 2) sits inline at the bottom of the reader.
//! The shell places it and sends what `ComposeEvent::Send` carries.
//!
//! A reply's quote of the original is collapsed behind "…"; clicking it
//! moves the quote into the body.
//!
//! Drafts (slice 3): the form is saved as a local draft `AUTOSAVE` after
//! typing stops and when it closes (Esc). Every write carries the form's
//! `draft_key` and a newer revision, so writes that finish out of order
//! keep the newest text. A form with nothing of yours in it is not kept.
//!
//! Markdown (slice 5): the body is the Markdown subset, its markers dimmed
//! (`markdown`); the send builder renders it to HTML. A new form gets the
//! account's signature under an empty first line; changing From swaps it.
//!
//! Spell check (slice 6): 300 ms after typing stops, lines not checked yet
//! go to Windows (`crate::spell`); results are cached per line text, so the
//! highlighter in `markdown` draws squiggles that follow edits. F7 selects
//! the next misspelling; Ctrl+. and right-click open the suggestions menu.
//!
//! Attachments (slice 7): the "Attach" button / Ctrl+Shift+A (file picker)
//! and files dropped on the form are copied into the draft's outbox folder
//! by the engine; 25 MB in total. A new forward copies the original's files.

mod format;
mod markdown;

pub use markdown::prose_editor;
use markdown::Spell;

use std::{
    cell::Cell,
    collections::HashSet,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::base::input::{Copy, Cut, Paste, SelectAll};
use gpui_kit::component::{
    input::{Editor, EditorState, Escape, Input, InputEvent, InputState},
    native_menu::NativeMenu,
    ActiveTheme,
};
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{OutgoingAttachment, OutgoingMail, ReplyKind, ReplyRef};
use tidemail_gmail::compose::parse_addresses;
use tidemail_render::outgoing;

use crate::{
    actions::{
        AttachFile, FocusNextField, FocusPrevField, FormatBold, FormatItalic, NextMisspelling,
        SendMail, SpellAdd, SpellIgnore, SpellMenu, SpellReplace,
    },
    spell,
    state::{AppState, StateEvent},
    theme::colors,
    ui,
};

/// Key context of the compose root. Bindings for `Input`s inside it
/// (`COMPOSE_CONTEXT > Input`) override the input's own Ctrl+Enter and Tab.
pub const CONTEXT: &str = "TidemailCompose";
/// Save the draft this long after the last change.
const AUTOSAVE: Duration = Duration::from_millis(500);
/// Spell check this long after the last change.
const SPELL_DELAY: Duration = Duration::from_millis(300);
/// Widest the form gets, like the reader column.
const COLUMN_MAX: f32 = 760.0;
/// Gmail's limit for attached files (`tidemail_sync` checks it again).
const MAX_ATTACH: i64 = 25 * 1024 * 1024;
const TOO_BIG: &str = "Attachments are over 25 MB (Gmail's limit)";

/// `12 KB`, `3.4 MB`.
fn size_text(bytes: i64) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{} KB", (b + 1023) / 1024),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

pub enum ComposeEvent {
    Send(Box<OutgoingMail>),
    /// Esc: the shell saves the draft (`Compose::save`) and closes the form.
    Close,
}

/// Nothing of yours to keep: no text (the account's `signature` does not
/// count) and no files, and for a new message no recipient or subject
/// either. Forwarded files alone do not count (an untouched forward).
fn blank(m: &OutgoingMail, signature: &str) -> bool {
    let forwarded = m.reply.as_ref().is_some_and(|r| r.kind == ReplyKind::Forward);
    outgoing::swap_signature(&m.body, signature, "").trim().is_empty()
        && (m.attachments.is_empty() || forwarded)
        && (m.reply.is_some()
            || m.to.is_empty() && m.cc.is_empty() && m.bcc.is_empty() && m.subject.is_empty())
}

impl EventEmitter<ComposeEvent> for Compose {}

pub struct Compose {
    state: Entity<AppState>,
    focus: FocusHandle,
    account_id: i64,
    to: Entity<InputState>,
    cc: Entity<InputState>,
    bcc: Entity<InputState>,
    subject: Entity<InputState>,
    body: Entity<EditorState>,
    show_cc: bool,
    /// Set for reply / reply all / forward; its `quote` is the collapsed one.
    reply: Option<ReplyRef>,
    error: Option<SharedString>,
    /// Opened from a draft edited in Gmail (its HTML became plain text).
    simplified: bool,
    /// `drafts.key` of this form.
    draft_key: String,
    /// Revision of the last draft write.
    rev: i64,
    /// The fields as last written (or as opened).
    saved: OutgoingMail,
    /// A draft row exists for this form (opened from one, or saved since).
    has_draft: bool,
    autosave: Option<Task<()>>,
    /// Spell results the body's highlighter draws.
    spell: Spell,
    /// Spell check language (`None` until resolved, or none installed).
    spell_lang: Option<String>,
    spell_task: Option<Task<()>>,
    /// First paint of the form (bench: open compose to caret paint).
    painted: Rc<Cell<Option<Instant>>>,
    /// Files sent with the message (copies in the outbox folder).
    attachments: Vec<OutgoingAttachment>,
    /// Copies (or a forward's downloads) still running.
    copying: usize,
    copy_tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Compose {
    /// A new message from `account_id`, filled from `mail` (undo send puts
    /// the message back). Focus goes to To, or to the body when To is set.
    pub fn new(
        state: Entity<AppState>,
        mail: OutgoingMail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |placeholder: &'static str, value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let to = field("Recipients", &mail.to, window, cx);
        let cc = field("Cc", &mail.cc, window, cx);
        let bcc = field("Bcc", &mail.bcc, window, cx);
        let subject = field("Subject", &mail.subject, window, cx);
        let has_draft = !mail.draft_key.is_empty();
        // A new form (not a draft, not undo send) gets the signature.
        let signature = state
            .read(cx)
            .account(mail.account_id)
            .map(|a| a.signature.clone())
            .unwrap_or_default();
        let body_text = match has_draft {
            true => mail.body.clone(),
            false => outgoing::with_signature(&mail.body, &signature),
        };
        let draft_key = match has_draft {
            true => mail.draft_key.clone(),
            false => tidemail_db::new_draft_key(),
        };
        let rev = mail.draft_rev;
        // As opened: an untouched new form (only the signature) is blank.
        let initial = OutgoingMail {
            draft_key: draft_key.clone(),
            draft_rev: 0,
            body: body_text.clone(),
            ..mail.clone()
        };
        let spell = Spell::default();
        let body = cx.new(|cx| {
            prose_editor(window, cx, Some(spell.clone()))
                .placeholder("Write your message")
                .default_value(body_text)
        });
        // The caret starts above the signature (and a forwarded original).
        body.update(cx, |b, cx| b.set_selected_range(0..0, cx));
        if mail.to.is_empty() {
            to.update(cx, |i, cx| i.focus(window, cx));
        } else {
            body.update(cx, |b, cx| b.focus(window, cx));
        }
        let mut subs: Vec<Subscription> = [&to, &cc, &bcc, &subject]
            .into_iter()
            .map(|i| cx.subscribe(i, |this, _, e: &InputEvent, cx| this.changed(e, cx)))
            .collect();
        subs.push(cx.subscribe(&body, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                this.schedule_spell(SPELL_DELAY, cx);
            }
            this.changed(e, cx)
        }));
        subs.push(cx.subscribe_in(&state, window, |this, _, e: &StateEvent, window, cx| {
            if let StateEvent::SpellLanguage(tag) = e {
                this.set_language(tag.clone(), cx);
                this.body.update(cx, |b, cx| b.focus(window, cx));
            }
        }));
        // The language: last picked, else Windows' (installed ones only).
        let wish = state.read(cx).settings.spell_language.clone();
        let resolve = cx.spawn(async move |this, cx| {
            let installed = spell::languages().await;
            let wishes: Vec<String> = wish.into_iter().chain(spell::windows_language()).collect();
            if let Some(lang) = spell::pick_language(&wishes, &installed) {
                let _ = this.update(cx, |this, cx| this.set_language(lang, cx));
            }
        });
        // A new forward: the original's files come along.
        let mut copy_tasks = Vec::new();
        let forward_of = mail.reply.as_ref().and_then(|r| r.source_message).filter(|_| !has_draft);
        if let Some(message) = forward_of {
            let engine = state.read(cx).engine.clone();
            let key = draft_key.clone();
            let task = cx.background_spawn(async move { engine.forward_attachments(message, key).await });
            copy_tasks.push(cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.copying -= 1;
                    match result {
                        Ok(files) => {
                            this.attachments.extend(files.clone());
                            // As opened: the forward is still untouched.
                            this.saved.attachments.extend(files);
                        }
                        Err(e) => {
                            this.error = Some(
                                format!("Files of the original not attached. {}", crate::format::user_error(&e)).into(),
                            )
                        }
                    }
                    cx.notify();
                });
            }));
        }
        Self {
            state,
            focus: cx.focus_handle(),
            account_id: mail.account_id,
            show_cc: !mail.cc.is_empty() || !mail.bcc.is_empty(),
            reply: mail.reply,
            saved: initial,
            to,
            cc,
            bcc,
            subject,
            body,
            error: None,
            simplified: mail.simplified,
            draft_key,
            rev,
            has_draft,
            autosave: None,
            spell,
            spell_lang: None,
            spell_task: Some(resolve),
            painted: Rc::default(),
            attachments: mail.attachments,
            copying: copy_tasks.len(),
            copy_tasks,
            _subscriptions: subs,
        }
    }

    /// Ctrl+Shift+A / "Attach": the Windows file picker.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        self.copy_tasks.push(cx.spawn(async move |this, cx| {
            let result = picked.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(Some(paths))) => this.add_files(paths, cx),
                Ok(Ok(None)) => {}
                Ok(Err(e)) => this.fail(format!("The file picker failed: {e}"), cx),
                Err(_) => this.fail("The file picker closed.".into(), cx),
            });
        }));
    }

    /// Copy files into the draft (picker or drop). Folders are skipped;
    /// the whole set is refused when it would pass 25 MB.
    fn add_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let files: Vec<(PathBuf, i64)> = paths
            .into_iter()
            .filter_map(|p| {
                let meta = std::fs::metadata(&p).ok().filter(|m| m.is_file())?;
                Some((p, meta.len() as i64))
            })
            .collect();
        let total: i64 = self.attachments.iter().map(|a| a.size).sum::<i64>()
            + files.iter().map(|(_, n)| n).sum::<i64>();
        if total > MAX_ATTACH {
            return self.fail(TOO_BIG.into(), cx);
        }
        let engine = self.state.read(cx).engine.clone();
        for (path, _) in files {
            let (engine, key) = (engine.clone(), self.draft_key.clone());
            let task = cx.background_spawn(async move { engine.attach_file(key, path).await });
            self.copying += 1;
            self.copy_tasks.push(cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.copying -= 1;
                    match result {
                        Ok(file) => {
                            this.attachments.push(file);
                            this.error = None;
                            this.schedule_save(cx);
                        }
                        Err(e) => this.fail(format!("Not attached. {}", crate::format::user_error(&e)), cx),
                    }
                    cx.notify();
                });
            }));
        }
        self.copy_tasks.retain(|t| !t.is_ready());
        cx.notify();
    }

    fn remove_file(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.attachments.len() {
            self.attachments.remove(i);
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// The file chips under the body: name, size, remove.
    fn attachment_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.attachments.is_empty() && self.copying == 0 {
            return None;
        }
        let c = colors(cx);
        let total: i64 = self.attachments.iter().map(|a| a.size).sum();
        let mut row = div().flex_none().pt_2().flex().flex_wrap().gap_2();
        for (i, a) in self.attachments.iter().enumerate() {
            row = row.child(
                div()
                    .h(px(26.))
                    .pl_2()
                    .pr_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(c.border)
                    .text_size(px(ui::TEXT_SM))
                    .child(div().max_w(px(220.)).truncate().child(a.filename.clone()))
                    .child(div().text_color(c.muted_fg).child(size_text(a.size)))
                    .child(
                        div()
                            .id(("compose-remove-file", i))
                            .px_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(c.muted_fg)
                            .hover(|d| d.bg(c.hover).text_color(c.fg))
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_file(i, cx)))
                            .child("×"),
                    ),
            );
        }
        let status = match self.copying {
            0 => format!("{} of 25 MB", size_text(total)),
            n => format!("Attaching {n} file{}…", if n == 1 { "" } else { "s" }),
        };
        Some(row.child(
            div()
                .h(px(26.))
                .flex()
                .items_center()
                .text_size(px(ui::TEXT_SM))
                .text_color(c.muted_fg)
                .child(status),
        ))
    }

    /// A field changed: save the draft once typing stops.
    fn changed(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            self.schedule_save(cx);
        }
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.autosave = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE).await;
            let _ = this.update(cx, |this, cx| this.save(cx));
        }));
    }

    fn set_language(&mut self, lang: String, cx: &mut Context<Self>) {
        if self.spell_lang.as_ref() != Some(&lang) {
            self.spell.borrow_mut().cache.clear();
        }
        self.spell_lang = Some(lang.clone());
        self.state.update(cx, |s, _| s.spell_language = Some(lang));
        self.schedule_spell(Duration::ZERO, cx);
    }

    /// Check the lines not in the cache after `delay`, then redraw.
    fn schedule_spell(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(lang) = self.spell_lang.clone() else {
            return;
        };
        self.spell_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok(lines) = this.update(cx, |this, cx| this.spell_todo(cx)) else {
                return;
            };
            let results = match lines.is_empty() {
                true => Vec::new(),
                false => spell::check(lang.clone(), lines.clone()).await,
            };
            let _ = this.update(cx, |this, cx| this.spell_done(&lang, lines, results, cx));
        }));
    }

    /// Masked lines with something to check and no cached result.
    fn spell_todo(&self, cx: &App) -> Vec<String> {
        let text = self.body.read(cx).value().to_string();
        let marks = self.spell.borrow();
        let mut out: Vec<String> = Vec::new();
        for line in spell::masked_lines(&text) {
            if line.checkable() && !marks.cache.contains_key(&line.masked) && !out.contains(&line.masked) {
                out.push(line.masked);
            }
        }
        out
    }

    fn spell_done(
        &mut self,
        lang: &str,
        lines: Vec<String>,
        results: Vec<Vec<Range<usize>>>,
        cx: &mut Context<Self>,
    ) {
        if self.spell_lang.as_deref() != Some(lang) {
            return;
        }
        let text = self.body.read(cx).value().to_string();
        let caret = self.body.read(cx).cursor();
        let current = spell::masked_lines(&text);
        {
            let mut marks = self.spell.borrow_mut();
            for (line, errors) in lines.into_iter().zip(results) {
                marks.cache.insert(line, errors);
            }
            // Old line versions pile up while you type: keep the live ones.
            if marks.cache.len() > 2 * current.len() + 200 {
                let live: HashSet<&str> = current.iter().map(|l| l.masked.as_str()).collect();
                marks.cache.retain(|k, _| live.contains(k.as_str()));
            }
            // The word under the caret stays unmarked.
            let held = current.iter().rev().find(|l| l.start <= caret).and_then(|l| {
                let at = caret - l.start;
                let r = marks.cache.get(&l.masked)?.iter().find(|r| r.start <= at && at <= r.end)?;
                Some((l.masked.clone(), r.clone()))
            });
            marks.held = held;
        }
        self.redraw_spell(cx);
    }

    fn redraw_spell(&self, cx: &mut Context<Self>) {
        let spell = self.spell.clone();
        self.body.update(cx, |b, cx| markdown::refresh(b, spell, cx));
    }

    /// The squiggled word that holds the selection (or caret), and its text.
    fn misspelled_at(&self, cx: &App) -> Option<(Range<usize>, String)> {
        let body = self.body.read(cx);
        let sel = body.selected_range();
        let r = self
            .spell
            .borrow()
            .current
            .iter()
            .find(|r| r.start <= sel.start && sel.end <= r.end)?
            .clone();
        let word = body.value().get(r.clone())?.to_string();
        Some((r, word))
    }

    /// F7: select the next misspelling after the selection (wraps).
    fn next_misspelling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.spell.borrow().current.clone();
        let at = self.body.read(cx).selected_range().end;
        let Some(r) = current.iter().find(|r| r.start >= at).or(current.first()).cloned() else {
            return;
        };
        self.body.update(cx, |b, cx| {
            b.set_selected_range(r, cx);
            b.focus(window, cx);
        });
    }

    /// Suggestions, Add, Ignore (on a squiggled word), then the edit items.
    fn spell_menu(&self, cx: &App) -> NativeMenu {
        let mut menu = NativeMenu::new();
        if let (Some((_, word)), Some(lang)) = (self.misspelled_at(cx), self.spell_lang.clone()) {
            // A short COM call on the spell thread; the menu needs its items now.
            let suggestions = futures::executor::block_on(spell::suggest(lang, word));
            if suggestions.is_empty() {
                menu = menu.menu_with_disabled("No suggestions", true, Box::new(SpellIgnore));
            }
            for text in suggestions {
                menu = menu.menu(text.clone(), Box::new(SpellReplace { text }));
            }
            menu = menu
                .separator()
                .menu("Add to dictionary", Box::new(SpellAdd))
                .menu("Ignore in this draft", Box::new(SpellIgnore))
                .separator();
        }
        menu.menu("Cut", Box::new(Cut))
            .menu("Copy", Box::new(Copy))
            .menu("Paste", Box::new(Paste))
            .separator()
            .menu("Select all", Box::new(SelectAll))
    }

    /// Ctrl+.: the spell menu at the caret, on a squiggled word.
    fn show_spell_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.misspelled_at(cx).is_none() {
            return;
        }
        // Caret of the last frame (what completion popups anchor to).
        let at = match self.body.read(cx).cursor_layout() {
            Some((caret, _)) => caret.bottom_left(),
            None => window.mouse_position(),
        };
        self.spell_menu(cx).show(at, window, cx);
    }

    fn spell_replace(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((r, _)) = self.misspelled_at(cx) else {
            return;
        };
        let text = text.to_owned();
        self.body.update(cx, |b, cx| {
            b.set_selected_range(r, cx);
            b.replace(text, window, cx);
        });
    }

    fn spell_add(&mut self, cx: &mut Context<Self>) {
        let (Some((_, word)), Some(lang)) = (self.misspelled_at(cx), self.spell_lang.clone()) else {
            return;
        };
        spell::add(lang, word.clone());
        for (line, errors) in self.spell.borrow_mut().cache.iter_mut() {
            errors.retain(|r| line.get(r.clone()) != Some(word.as_str()));
        }
        self.redraw_spell(cx);
    }

    fn spell_ignore(&mut self, cx: &mut Context<Self>) {
        if let Some((_, word)) = self.misspelled_at(cx) {
            self.spell.borrow_mut().ignored.insert(word);
            self.redraw_spell(cx);
        }
    }

    /// The draft key of this form (the shell matches reopened drafts by it).
    pub fn draft_key(&self) -> &str {
        &self.draft_key
    }

    /// A newer revision than every earlier write of this form.
    fn next_rev(&mut self) -> i64 {
        self.rev = tidemail_db::now_ms().max(self.rev + 1);
        self.rev
    }

    /// Write the draft if it changed (delete it when nothing of yours is
    /// left). True when a draft is kept.
    pub fn save(&mut self, cx: &mut Context<Self>) -> bool {
        self.autosave = None;
        let mail = self.mail(cx);
        if blank(&mail, &self.signature(cx)) {
            if self.has_draft {
                let key = self.draft_key.clone();
                self.state.update(cx, |s, cx| s.delete_draft(key, cx));
                self.has_draft = false;
            }
        } else if mail != self.saved {
            let write = OutgoingMail {
                draft_rev: self.next_rev(),
                ..mail.clone()
            };
            self.state.update(cx, |s, cx| s.save_draft(write, cx));
            self.has_draft = true;
        }
        self.saved = mail;
        self.has_draft
    }

    /// The fields for a discard (newest revision); `None` when there is no
    /// draft and nothing to keep, so closing loses nothing.
    pub fn for_discard(&mut self, cx: &mut Context<Self>) -> Option<OutgoingMail> {
        self.autosave = None;
        let mail = self.mail(cx);
        if !self.has_draft && blank(&mail, &self.signature(cx)) {
            return None;
        }
        Some(OutgoingMail {
            draft_rev: self.next_rev(),
            ..mail
        })
    }

    fn signature(&self, cx: &App) -> String {
        let s = self.state.read(cx);
        s.account(self.account_id).map(|a| a.signature.clone()).unwrap_or_default()
    }

    /// When the form (with the caret in it) was first painted.
    pub fn painted(&self) -> Option<Instant> {
        self.painted.get()
    }

    /// Compose has keyboard focus (the shell drops its single-key bindings).
    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.to.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Thread of the reply / forward (shown inline under it), else `None`.
    pub fn thread(&self) -> Option<i64> {
        self.reply.as_ref().map(|r| r.thread_id)
    }
    /// "…": move the collapsed quote into the body, under your text.
    fn expand_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(quote) = self.reply.as_mut().map(|r| std::mem::take(&mut r.quote)) else {
            return;
        };
        let text = self.body.read(cx).value().to_string();
        let joined = format!("{}\n\n{quote}", text.trim_end());
        self.body.update(cx, |b, cx| {
            b.replace_all(joined, window, cx);
            b.focus(window, cx);
        });
        cx.notify();
    }

    fn mail(&self, cx: &App) -> OutgoingMail {
        let v = |i: &Entity<InputState>| i.read(cx).value().trim().to_string();
        OutgoingMail {
            account_id: self.account_id,
            to: v(&self.to),
            cc: v(&self.cc),
            bcc: v(&self.bcc),
            subject: v(&self.subject),
            body: self.body.read(cx).value().to_string(),
            reply: self.reply.clone(),
            draft_key: self.draft_key.clone(),
            draft_rev: 0,
            simplified: self.simplified,
            attachments: self.attachments.clone(),
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let mail = self.mail(cx);
        let mut count = 0;
        for list in [&mail.to, &mail.cc, &mail.bcc] {
            match parse_addresses(list) {
                Ok(v) => count += v.len(),
                Err(e) => return self.fail(e, cx),
            }
        }
        if count == 0 {
            return self.fail("Add at least one recipient".into(), cx);
        }
        if self.copying > 0 {
            return self.fail("Wait until the files are attached".into(), cx);
        }
        self.autosave = None;
        let mail = OutgoingMail {
            draft_rev: self.next_rev(),
            ..mail
        };
        cx.emit(ComposeEvent::Send(Box::new(mail)));
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    /// Tab order: To, (Cc, Bcc), Subject, body.
    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut order: Vec<FocusHandle> = vec![self.to.read(cx).focus_handle(cx)];
        if self.show_cc {
            order.push(self.cc.read(cx).focus_handle(cx));
            order.push(self.bcc.read(cx).focus_handle(cx));
        }
        order.push(self.subject.read(cx).focus_handle(cx));
        order.push(self.body.read(cx).focus_handle(cx));
        let at = order.iter().position(|f| f.is_focused(window)).unwrap_or(0);
        let n = order.len();
        let next = if forward { (at + 1) % n } else { (at + n - 1) % n };
        order[next].focus(window, cx);
    }

    /// Next account as From; its signature replaces the old one.
    fn cycle_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let accounts = &self.state.read(cx).accounts;
        let Some(i) = accounts.iter().position(|a| a.id == self.account_id) else {
            return;
        };
        let (old, next) = (&accounts[i], &accounts[(i + 1) % accounts.len()]);
        let text = self.body.read(cx).value().to_string();
        let swapped = outgoing::swap_signature(&text, &old.signature, &next.signature);
        self.account_id = next.id;
        if swapped != text {
            self.body.update(cx, |b, cx| b.replace_all(swapped, window, cx));
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Apply a formatting button or key to the body's selection (one undo
    /// step), then put focus back in the body.
    fn format(&mut self, style: format::Style, window: &mut Window, cx: &mut Context<Self>) {
        self.body.update(cx, |b, cx| {
            let e = format::apply(b.value().as_ref(), b.selected_range(), style);
            b.set_selected_range(e.range, cx);
            b.replace(e.text, window, cx);
            b.set_selected_range(e.select, cx);
            b.focus(window, cx);
        });
    }

    /// Ctrl+B / Ctrl+I: only in the body; the address and subject fields
    /// keep the keys.
    fn format_key(&mut self, style: format::Style, window: &mut Window, cx: &mut Context<Self>) {
        if self.body.focus_handle(cx).is_focused(window) {
            self.format(style, window, cx);
        } else {
            cx.propagate();
        }
    }

    /// Bold, italic, link, lists, quote, code: they write Markdown into the body.
    fn format_bar(&self, cx: &mut Context<Self>) -> Div {
        use format::Style;
        const BUTTONS: [(&str, &str, &str, Style); 7] = [
            ("format-bold", "icons/bold.svg", "Bold  Ctrl+B", Style::Bold),
            ("format-italic", "icons/italic.svg", "Italic  Ctrl+I", Style::Italic),
            ("format-link", "icons/link.svg", "Link", Style::Link),
            ("format-bullets", "icons/list.svg", "Bulleted list", Style::Bullets),
            ("format-numbers", "icons/list-ordered.svg", "Numbered list", Style::Numbers),
            ("format-quote", "icons/text-quote.svg", "Quote", Style::Quote),
            ("format-code", "icons/code.svg", "Code", Style::Code),
        ];
        div()
            .flex_none()
            .pt_2()
            .flex()
            .items_center()
            .gap_0p5()
            .children(BUTTONS.into_iter().map(|(id, icon, tip, style)| {
                ui::icon_button(id, icon, tip, cx)
                    .on_click(cx.listener(move |this, _, window, cx| this.format(style, window, cx)))
            }))
    }

    fn row(&self, label: &'static str, field: AnyElement, cx: &App) -> Div {
        let c = colors(cx);
        div()
            .flex_none()
            .h(px(36.))
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(c.border)
            .child(
                div()
                    .w(px(56.))
                    .flex_none()
                    .text_size(px(ui::TEXT_SM))
                    .text_color(c.muted_fg)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(field))
    }
}

impl Render for Compose {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let attachments = self.attachment_row(cx);
        let format_bar = self.format_bar(cx);
        let c = colors(cx);
        let drop_bg = c.hover;
        let font = cx.theme().font_family.clone();
        let input = |i: &Entity<InputState>| Input::new(i).appearance(false).into_any_element();
        let s = self.state.read(cx);
        let from = s
            .account(self.account_id)
            .map(|a| a.email.clone())
            .unwrap_or_default();
        let many = s.accounts.len() > 1;
        let painted = self.painted.clone();
        let me = cx.weak_entity();
        let (title, inline) = match self.reply.as_ref().map(|r| r.kind) {
            None => ("New message", false),
            Some(ReplyKind::Reply) => ("Reply", true),
            Some(ReplyKind::ReplyAll) => ("Reply all", true),
            Some(ReplyKind::Forward) => ("Forward", true),
        };
        let quote = self
            .reply
            .as_ref()
            .is_some_and(|r| !r.quote.is_empty());
        div()
            .id("compose")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .justify_center()
            .on_action(cx.listener(|this, _: &SendMail, _, cx| this.send(cx)))
            // Inputs propagate Escape when they have nothing to dismiss.
            .on_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(ComposeEvent::Close)))
            .on_action(cx.listener(|this, _: &FocusNextField, window, cx| {
                this.move_focus(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPrevField, window, cx| {
                this.move_focus(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextMisspelling, window, cx| {
                this.next_misspelling(window, cx)
            }))
            .on_action(cx.listener(|this, _: &SpellMenu, window, cx| this.show_spell_menu(window, cx)))
            .on_action(cx.listener(|this, a: &SpellReplace, window, cx| {
                this.spell_replace(&a.text, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SpellAdd, _, cx| this.spell_add(cx)))
            .on_action(cx.listener(|this, _: &SpellIgnore, _, cx| this.spell_ignore(cx)))
            .on_action(cx.listener(|this, _: &AttachFile, _, cx| this.pick_files(cx)))
            .on_action(cx.listener(|this, _: &FormatBold, window, cx| {
                this.format_key(format::Style::Bold, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatItalic, window, cx| {
                this.format_key(format::Style::Italic, window, cx)
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(paths.paths().to_vec(), cx)
            }))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(drop_bg))
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    // Inline the reader's column gives the width and padding.
                    .when(!inline, |d| d.max_w(px(COLUMN_MAX + 32.)).px_4().pb_4())
                    .when(inline, |d| {
                        d.px_3()
                            .pb_3()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(c.border)
                    })
                    .child(
                        div()
                            .h(px(if inline { 36. } else { 48. }))
                            .flex_none()
                            .flex()
                            .items_center()
                            .text_size(px(if inline { ui::TEXT_LG } else { ui::TEXT_LG + 2. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(self.row(
                        "From",
                        div()
                            .id("compose-from")
                            .text_size(px(ui::TEXT_SM + 1.))
                            .when(many, |d| {
                                d.cursor_pointer()
                                    .hover(|d| d.text_color(c.accent))
                                    .on_click(cx.listener(|this, _, window, cx| this.cycle_account(window, cx)))
                            })
                            .child(from)
                            .into_any_element(),
                        cx,
                    ))
                    .child(
                        self.row(
                            "To",
                            div()
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(input(&self.to)))
                                .when(!self.show_cc, |d| {
                                    d.child(
                                        div()
                                            .id("compose-cc-toggle")
                                            .flex_none()
                                            .px_1()
                                            .rounded(px(4.))
                                            .cursor_pointer()
                                            .text_size(px(ui::TEXT_SM))
                                            .text_color(c.muted_fg)
                                            .hover(|d| d.bg(c.hover))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.show_cc = true;
                                                this.cc.update(cx, |i, cx| i.focus(window, cx));
                                                cx.notify();
                                            }))
                                            .child("Cc Bcc"),
                                    )
                                })
                                .into_any_element(),
                            cx,
                        ),
                    )
                    .when(self.show_cc, |d| {
                        d.child(self.row("Cc", input(&self.cc), cx))
                            .child(self.row("Bcc", input(&self.bcc), cx))
                    })
                    .child(self.row("Subject", input(&self.subject), cx))
                    .when(self.simplified, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .pt_2()
                                .text_size(px(ui::TEXT_SM))
                                .text_color(c.muted_fg)
                                .child("Edited outside Tidemail; formatting simplified."),
                        )
                    })
                    .child(format_bar)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .pt_1()
                            .child(
                                Editor::new(&self.body)
                                    .context_menu(move |menu, _, cx| match me.upgrade() {
                                        Some(c) => c.read(cx).spell_menu(cx),
                                        None => menu,
                                    })
                                    .font_family(font)
                                    .text_size(px(ui::TEXT_LG))
                                    .h_full(),
                            ),
                    )
                    // The quoted original, collapsed (Gmail's "…").
                    .when(quote, |d| {
                        d.child(
                            div()
                                .id("compose-quote")
                                .flex_none()
                                .mt_2()
                                .self_start()
                                .px_2()
                                .h(px(18.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .bg(c.hover)
                                .cursor_pointer()
                                .text_size(px(ui::TEXT_SM))
                                .text_color(c.muted_fg)
                                .hover(|d| d.text_color(c.fg))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.expand_quote(window, cx)
                                }))
                                .child("…"),
                        )
                    })
                    .children(attachments)
                    .child(
                        div()
                            .flex_none()
                            .pt_3()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                ui::button("compose-send", "Send", true, c)
                                    .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                            )
                            .child(
                                ui::button("compose-attach", "Attach", false, c)
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                            )
                            .child(ui::key_hint(&["Ctrl", "Enter"], "Send", cx))
                            .child(ui::key_hint(&["Esc"], "Save draft", cx))
                            .child(ui::key_hint(&["Ctrl", "Shift", "D"], "Discard", cx))
                            .child(div().flex_1())
                            .when_some(self.error.clone(), |d, e| {
                                d.child(
                                    div()
                                        .text_size(px(ui::TEXT_SM))
                                        .text_color(c.danger)
                                        .child(e),
                                )
                            }),
                    ),
            )
            // Painted after the form (and its caret).
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, _, _| {
                        if painted.get().is_none() {
                            painted.set(Some(Instant::now()));
                        }
                    },
                )
                .size_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    // No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
    use gpui_kit::{AppContext, Entity, Focusable, TestAppContext, VisualTestContext};
    use tidemail_db::types::OutgoingMail;

    use super::Compose;
    use crate::{actions, settings::Settings, state, theme};

    fn compose(cx: &mut TestAppContext) -> (Entity<Compose>, &mut VisualTestContext) {
        crate::spell::disable_for_tests();
        cx.update(|cx| {
            gpui_kit::init(cx);
            actions::bind_keys(cx);
        });
        let state = cx.new(|_| state::for_test().0);
        let mail = OutgoingMail {
            to: "ann@example.test".into(),
            body: "hello world".into(),
            ..Default::default()
        };
        let (view, cx) = cx.add_window_view(|window, cx| {
            theme::apply(&Settings::default(), window, cx);
            Compose::new(state, mail, window, cx)
        });
        cx.run_until_parked();
        (view, cx)
    }

    fn body(view: &Entity<Compose>, cx: &mut VisualTestContext) -> String {
        view.read_with(cx, |c, cx| c.body.read(cx).value().to_string())
    }

    #[gpui_kit::test]
    fn ctrl_b_formats_the_body_and_undoes_in_one_step(cx: &mut TestAppContext) {
        let (view, cx) = compose(cx);
        view.update_in(cx, |c, window, cx| {
            c.body.update(cx, |b, cx| {
                b.set_selected_range(6..11, cx);
                b.focus(window, cx);
            })
        });
        cx.simulate_keystrokes("ctrl-b");
        assert_eq!(body(&view, cx), "hello **world**");
        cx.simulate_keystrokes("ctrl-i");
        assert_eq!(body(&view, cx), "hello ***world***");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(body(&view, cx), "hello **world**");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(body(&view, cx), "hello world");
    }

    #[gpui_kit::test]
    fn ctrl_b_outside_the_body_changes_nothing(cx: &mut TestAppContext) {
        let (view, cx) = compose(cx);
        view.update_in(cx, |c, window, cx| {
            c.subject.update(cx, |i, cx| i.focus(window, cx));
            c.body.update(cx, |b, cx| b.set_selected_range(0..5, cx));
        });
        cx.simulate_keystrokes("ctrl-b ctrl-i");
        assert_eq!(body(&view, cx), "hello world");
        let subject_focused = view.update_in(cx, |c, window, cx| {
            c.subject.focus_handle(cx).is_focused(window)
        });
        assert!(subject_focused);
    }
}
