//! Reader pane: native header, toolbar, message strip and attachments; the
//! message body is one warm WebView2 (`host.rs`) with scripts off.

mod host;
mod page;
mod quote;
mod text;
mod view;

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use futures::{
    future::{select, Either},
    StreamExt,
};
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::{
    read, rules, types::Body, types::ProjectSuggestion, types::ThreadDetail, write,
};

use crate::{
    features::compose::Compose,
    fonts::Fonts,
    preset::ReaderPlacement,
    state::{AppState, StateEvent},
    theme::colors,
    ui,
};
use host::Host;
use text::TextBody;

/// The strip's box reaches this far outside the text column, in px.
const STRIP_INSET: f32 = 12.0;
/// Below this window height a reply hides the message strip, in px.
const STRIP_WITH_REPLY: f32 = 760.0;
/// How often a running download shows its progress.
const PROGRESS: Duration = Duration::from_millis(200);

/// Body of the expanded message, with what the header needs to know.
struct BodyView {
    body: Option<Body>,
    remote_images: bool,
}

pub struct Reader {
    state: Entity<AppState>,
    thread: Option<ThreadDetail>,
    /// Message shown in full (default: the last).
    expanded: Option<i64>,
    body: Option<BodyView>,
    strip_scroll: ScrollHandle,
    host: Option<Host>,
    /// The webview could not be created: bodies show as plain text.
    host_failed: bool,
    /// The body area shows the webview (else native text).
    html_mode: bool,
    text: TextBody,
    /// `present` ran: give `text` the body at the next render (it needs
    /// the window).
    text_stale: bool,
    /// What the webview holds: message, images allowed, hash of the HTML.
    key: Option<(i64, bool, u64)>,
    /// Nonce of the last `load_html`.
    nonce: u64,
    /// Document being loaded: nonce and thread.
    pending: Option<(u64, i64)>,
    /// Thread whose content is on screen.
    shown: Option<i64>,
    /// Attachment progress or error.
    notice: Option<SharedString>,
    /// "Add to <project>?" for the shown thread (ADR 0005).
    suggestion: Option<ProjectSuggestion>,
    loading: Option<Task<()>>,
    download: Option<Task<()>>,
    /// Reply / forward form and its thread; shown under that thread only.
    compose: Option<(Entity<Compose>, i64)>,
    _subscriptions: Vec<Subscription>,
}

impl Reader {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(&state, |this, _, event, cx| match event {
            StateEvent::SelectionChanged => this.load(cx),
            StateEvent::DataChanged { thread_ids, .. }
                if this
                    .state
                    .read(cx)
                    .selected
                    .is_some_and(|id| thread_ids.contains(&id)) =>
            {
                this.load(cx)
            }
            // The label list reloaded: a label chip may have a new name, and
            // the suggested project may be ended, renamed or deleted.
            StateEvent::AccountsChanged if this.suggestion.is_some() => this.load(cx),
            StateEvent::AccountsChanged => cx.notify(),
            StateEvent::ReadingChanged
            | StateEvent::OverlaysChanged
            | StateEvent::ComposeChanged => {
                this.sync_visibility(cx);
                cx.notify();
            }
            // Preset or theme: the page colours live in the document head.
            StateEvent::SettingsChanged => {
                if let Some(host) = &mut this.host {
                    host.images = None;
                }
                this.zoom(cx);
                this.key = None;
                this.present(cx);
            }
            _ => {}
        });
        // WebView2 start costs; keep it off the cold-launch path: after frame 2.
        let this = cx.weak_entity();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                let _ = this.update(cx, |this, cx| this.create_host(window, cx));
            })
        });
        Self {
            state,
            thread: None,
            expanded: None,
            body: None,
            strip_scroll: ScrollHandle::new(),
            host: None,
            host_failed: false,
            html_mode: false,
            text: TextBody::new(window, cx),
            text_stale: false,
            key: None,
            nonce: 0,
            pending: None,
            shown: None,
            notice: None,
            suggestion: None,
            loading: None,
            download: None,
            compose: None,
            _subscriptions: vec![sub],
        }
    }

    /// Text size setting for HTML bodies: a page zoom, as most mails set
    /// their own font sizes in px. It stays over page loads.
    fn zoom(&self, cx: &App) {
        let Some(host) = &self.host else { return };
        let scale = self.state.read(cx).settings.text_scale();
        if let Err(e) = host.view.read(cx).raw().zoom(scale.into()) {
            eprintln!("tidemail: reader zoom failed: {e}");
        }
    }

    /// Show a reply / forward form at the bottom (its thread only); `None`
    /// removes it.
    pub fn set_compose(&mut self, compose: Option<(Entity<Compose>, i64)>, cx: &mut Context<Self>) {
        self.compose = compose;
        cx.notify();
    }

    /// The reply / forward form belongs to the thread on screen.
    fn compose_here(&self) -> bool {
        self.compose
            .as_ref()
            .is_some_and(|(_, t)| self.thread.as_ref().map(|d| d.thread.id) == Some(*t))
    }

    /// Thread whose content is on screen: the page finished loading (bench:
    /// open-to-paint includes the body).
    pub fn shown(&self) -> Option<i64> {
        self.shown
    }

    #[cfg(test)]
    pub fn text(&self) -> &TextBody {
        &self.text
    }

    fn create_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let db = self.state.read(cx).db.clone();
        let paper = colors(cx).paper;
        let rgb: gpui_kit::Rgba = paper.into();
        let background = [rgb.r, rgb.g, rgb.b].map(|v| (v * 255.0).round() as u8);
        let parent = crate::win::hwnd(window);
        let executor = cx.background_executor().clone();
        // WebView2 creation pumps messages: build it outside any App borrow
        // (see `host.rs`), then attach it in an update.
        cx.spawn_in(window, async move |this, cx| {
            let built = host::build(parent, db, background, executor);
            let _ = this.update_in(cx, |this, window, cx| this.attach_host(built, window, cx));
        })
        .detach();
    }

    fn attach_host(
        &mut self,
        built: wry::Result<host::Built>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host::Built {
            webview,
            loaded_tx: tx,
            mut loaded,
            mut menus,
        } = match built {
            Ok(built) => built,
            Err(e) => {
                eprintln!("tidemail: reader webview unavailable: {e}");
                self.host_failed = true;
                self.present(cx);
                return;
            }
        };
        let webview = gpui_webview::WebView::new(webview, window, cx);
        let (copied, mut copies) = futures::channel::mpsc::unbounded();
        let host = Host {
            view: cx.new(|_| webview),
            applied: Default::default(),
            loaded: tx,
            images: None,
            copied,
        };
        // Selection script results: to the clipboard, unless another
        // document came in meanwhile or nothing was selected.
        cx.spawn(async move |this, cx| {
            while let Some((nonce, json)) = copies.next().await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(text) = page::parse_selection(&json).filter(|_| this.nonce == nonce) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                });
            }
        })
        .detach();
        // Right-click on selected text: our menu. `TrackPopupMenuEx` runs a
        // nested message loop, so it runs here, between updates.
        let parent = crate::win::hwnd(window);
        cx.spawn(async move |this, cx| {
            while let Some(text) = menus.next().await {
                const COPY: u32 = 1;
                const SELECT_ALL: u32 = 2;
                let items = [("Copy\tCtrl+C", COPY), ("Select all\tCtrl+A", SELECT_ALL)];
                match crate::win::context_menu(parent, &items) {
                    Some(COPY) if !text.is_empty() => {
                        let _ = this.update(cx, |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text))
                        });
                    }
                    Some(SELECT_ALL) => {
                        let _ = this.update(cx, |this, cx| this.select_all(cx));
                    }
                    _ => {}
                }
            }
        })
        .detach();
        let _ = host.view.update(cx, |v, _| v.set_visible(false));
        // Page-load events arrive on the UI thread; turn them into entity updates.
        cx.spawn(async move |this, cx| {
            while let Some(nonce) = loaded.next().await {
                let _ = this.update(cx, |this, cx| {
                    if let Some((n, thread)) = this.pending.filter(|(n, _)| *n == nonce) {
                        debug_assert_eq!(n, nonce);
                        this.pending = None;
                        this.shown = Some(thread);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        self.host = Some(host);
        self.zoom(cx);
        // Content that arrived before the host existed.
        self.key = None;
        self.present(cx);
    }

    /// Load the selected thread and the body of the message to show.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.state.read(cx).selected else {
            self.thread = None;
            self.expanded = None;
            self.body = None;
            self.shown = None;
            self.pending = None;
            self.loading = None;
            self.html_mode = false;
            self.sync_visibility(cx);
            cx.notify();
            return;
        };
        let keep = self
            .thread
            .as_ref()
            .filter(|t| t.thread.id == id)
            .and(self.expanded);
        let engine = self.state.read(cx).engine.clone();
        let task = self.state.read(cx).db.read(cx, move |c| {
            let Some(detail) = read::get_thread(c, id)? else {
                return Ok(None);
            };
            let message = keep
                .filter(|m| detail.messages.iter().any(|x| x.id == *m))
                .or(detail.messages.last().map(|m| m.id));
            let body = match message {
                Some(m) => Some(load_body(c, m, &engine)?),
                None => None,
            };
            let suggestion = rules::suggestion(c, id)?;
            Ok(Some((detail, message, body, suggestion)))
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = None;
                if let Ok(Some((detail, message, body, suggestion))) = loaded {
                    let suggested = suggestion
                        .as_ref()
                        .map(|s| (detail.thread.id, tidemail_db::types::project_key(&s.project)));
                    this.state.update(cx, |s, _| s.suggested = suggested);
                    this.suggestion = suggestion;
                    // A long thread: show the messages next to the open one.
                    if this.thread.as_ref().is_none_or(|t| t.thread.id != detail.thread.id) {
                        this.strip_scroll.scroll_to_bottom();
                    }
                    this.thread = Some(detail);
                    this.expanded = message;
                    this.body = body;
                    this.notice = None;
                    this.present(cx);
                }
            });
        }));
    }

    /// Show another message of the thread in full.
    fn expand(&mut self, message: i64, cx: &mut Context<Self>) {
        if self.expanded == Some(message) {
            return;
        }
        self.expanded = Some(message);
        self.notice = None;
        self.reload_body(cx);
    }

    fn reload_body(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self.expanded else { return };
        let engine = self.state.read(cx).engine.clone();
        let task = self
            .state
            .read(cx)
            .db
            .read(cx, move |c| load_body(c, message, &engine));
        self.loading = Some(cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = None;
                if let (Ok(body), true) = (loaded, this.expanded == Some(message)) {
                    this.body = Some(body);
                    this.present(cx);
                }
            });
        }));
    }

    /// Put the loaded body on screen: into the webview, or as native text.
    fn present(&mut self, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread.as_ref().map(|t| t.thread.id) else {
            return;
        };
        let (message, load_images, html) = match (&self.expanded, &self.body) {
            (Some(m), Some(b)) => (
                *m,
                b.body.as_ref().is_some_and(|b| b.load_images),
                b.body.as_ref().and_then(|b| b.html.clone()),
            ),
            _ => (0, false, None),
        };
        match html {
            Some(html) if !self.host_failed => {
                self.html_mode = true;
                let mut hasher = DefaultHasher::new();
                html.hash(&mut hasher);
                let key = (message, load_images, hasher.finish());
                // Same content again (a data-changed burst): keep what is shown.
                if self.key != Some(key) {
                    self.key = Some(key);
                    self.nonce += 1;
                    self.pending = Some((self.nonce, thread_id));
                    if let Some(host) = self.host.as_mut().filter(|h| h.images == Some(load_images)) {
                        let (tx, nonce) = (host.loaded.clone(), self.nonce);
                        let script = page::swap_script(&html, nonce);
                        let swapped = host.view.read(cx).raw().evaluate_script_with_callback(
                            &script,
                            move |title| {
                                // JSON of document.title: the nonce once the body is in.
                                if title.trim_matches('"') == nonce.to_string() {
                                    let _ = tx.unbounded_send(nonce);
                                }
                            },
                        );
                        if let Err(e) = swapped {
                            eprintln!("tidemail: reader body swap failed: {e}");
                            host.images = None;
                        }
                    }
                    if let Some(host) = self.host.as_mut().filter(|h| h.images != Some(load_images)) {
                        host.images = Some(load_images);
                        let c = colors(cx);
                        let code = Fonts::from_settings(&self.state.read(cx).settings).code();
                        let doc = page::document(
                            &html,
                            self.nonce,
                            load_images,
                            &page::css_color(c.paper),
                            &page::css_color(c.paper_fg),
                            ui::TEXT_LG,
                            code.family,
                        );
                        if let Err(e) = host.view.read(cx).load_html(&doc) {
                            eprintln!("tidemail: reader load_html failed: {e}");
                            self.html_mode = false;
                            self.key = None;
                            self.pending = None;
                            self.shown = Some(thread_id);
                        }
                    }
                }
            }
            _ => {
                self.html_mode = false;
                self.key = None;
                self.pending = None;
                self.shown = Some(thread_id);
            }
        }
        self.text_stale = !self.html_mode;
        self.sync_visibility(cx);
        cx.notify();
    }

    /// The HTML body is on screen.
    fn html_visible(&self, cx: &App) -> bool {
        self.html_mode && self.host.as_ref().is_some_and(|h| h.view.read(cx).visible())
    }

    /// Ctrl+C in the shell: copy the HTML body's selection (plain text).
    /// `false` when no HTML body is on screen.
    pub fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        let Some(host) = self.host.as_ref().filter(|_| self.html_visible(cx)) else {
            return false;
        };
        let (tx, nonce) = (host.copied.clone(), self.nonce);
        let asked = host
            .view
            .read(cx)
            .raw()
            .evaluate_script_with_callback(page::SELECTION_SCRIPT, move |json| {
                let _ = tx.unbounded_send((nonce, json));
            });
        if let Err(e) = asked {
            eprintln!("tidemail: reading the reader selection failed: {e}");
        }
        true
    }

    /// Ctrl+A in the shell: select the whole HTML body. `false` when no
    /// HTML body is on screen.
    pub fn select_all(&self, cx: &mut Context<Self>) -> bool {
        let Some(host) = self.host.as_ref().filter(|_| self.html_visible(cx)) else {
            return false;
        };
        if let Err(e) = host.view.read(cx).raw().evaluate_script(page::SELECT_ALL_SCRIPT) {
            eprintln!("tidemail: select all in the reader failed: {e}");
        }
        true
    }

    /// The OS draws the webview above GPUI: show it only where the reader is
    /// on screen and nothing is drawn over it.
    fn sync_visibility(&self, cx: &mut Context<Self>) {
        let Some(host) = &self.host else { return };
        let state = self.state.read(cx);
        let on = self.html_mode
            && state.selected.is_some()
            && !state.overlay_open()
            // A new message covers the reader; an inline reply does not.
            && !(state.composing && state.compose_thread.is_none())
            && (state.spec().reader == ReaderPlacement::Split || state.reading);
        host.view.update(cx, |v, _| {
            if v.visible() != on {
                let _ = v.set_visible(on);
            }
        });
    }

    fn open_attachment(&mut self, id: i64, name: String, size: u32, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine.clone();
        self.notice = Some(page::download_text(&name, 0, size).into());
        let message = self.expanded;
        self.download = Some(cx.spawn(async move |this, cx| {
            let received = Arc::new(AtomicU64::default());
            let mut download = std::pin::pin!(engine.download_attachment(id, received.clone()));
            let result = loop {
                let tick = cx.background_executor().timer(PROGRESS);
                match select(download.as_mut(), tick).await {
                    Either::Left((result, _)) => break result,
                    Either::Right(_) => {
                        let text = page::download_text(&name, received.load(Ordering::Relaxed), size);
                        let _ = this.update(cx, |this, cx| {
                            // Not under another message the user went to.
                            if this.expanded == message
                                && this.notice.as_ref().is_none_or(|n| *n != text)
                            {
                                this.notice = Some(text.into());
                                cx.notify();
                            }
                        });
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.notice = match result {
                    Ok(path) if runs_code(&path) => {
                        cx.reveal_path(&path);
                        Some("This file type can run programs. It is shown in its folder; open it only if you trust the sender.".into())
                    }
                    Ok(path) => {
                        cx.open_with_system(&path);
                        None
                    }
                    Err(e) => Some(format!("Download failed. {}", crate::format::user_error(&e)).into()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Allow remote images from this sender, then show the body again.
    fn allow_images(&mut self, email: String, cx: &mut Context<Self>) {
        let task = self
            .state
            .read(cx)
            .db
            .read(cx, move |c| write::set_sender_images(c, &email, true));
        cx.spawn(async move |this, cx| {
            if task.await.is_ok() {
                let _ = this.update(cx, |this, cx| this.reload_body(cx));
            }
        })
        .detach();
    }
}

/// Body of a message and whether its HTML refers to remote images. Asks the
/// engine to fetch a missing body (it arrives as `DataChanged`).
fn load_body(
    c: &tidemail_db::Connection,
    message: i64,
    engine: &tidemail_sync::Engine,
) -> tidemail_db::Result<BodyView> {
    let body = read::get_body(c, message)?;
    if body.is_none() {
        engine.fetch_body(message);
    }
    let remote_images = body
        .as_ref()
        .and_then(|b| b.html.as_deref())
        .is_some_and(page::has_remote_images);
    Ok(BodyView {
        body,
        remote_images,
    })
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Before `set`: a new mail starts at its top, with or without a hit.
        let words = self.state.read(cx).search_words.clone();
        self.text.search(words, window, cx);
        if std::mem::take(&mut self.text_stale) {
            let body = self.body.as_ref().and_then(|b| b.body.as_ref());
            if let (Some(message), Some(body)) = (self.expanded, body) {
                self.text.set(message, &body.text, window, cx);
            }
        }
        let Some(detail) = self.thread.clone() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(colors(cx).muted_fg)
                .child("Select a thread")
                .into_any_element();
        };
        let open = detail
            .messages
            .iter()
            .find(|m| Some(m.id) == self.expanded)
            .cloned();
        let compose = self
            .compose
            .as_ref()
            .filter(|_| self.compose_here())
            .map(|(c, _)| c.clone());
        let strip = detail.messages.len() > 1
            && (compose.is_none()
                || window.viewport_size().height
                    >= ui::rem(STRIP_WITH_REPLY).to_pixels(window.rem_size()));
        // Plain text on its own scrolls down to the edge of the sheet.
        let to_edge = !self.html_mode
            && compose.is_none()
            && detail.drafts.is_empty()
            && self.text.quote().is_none();
        // Header and body share one centred column (Command's reader is full width).
        div()
            .size_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .size_full()
                    .max_w(ui::rem(ui::COLUMN_MAX + 2. * ui::SHEET_PAD))
                    .flex()
                    .flex_col()
                    .child(self.header(&detail, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .px(px(ui::SHEET_PAD))
                            .when(!to_edge, |d| d.pb_4())
                            .flex()
                            .flex_col()
                            // The message gives way to a reply, never the form.
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    // Room for the strip's box.
                                    .mx(px(-STRIP_INSET))
                                    .px(px(STRIP_INSET))
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .when(strip, |d| d.child(self.strip(&detail, cx)))
                                    .children(open.map(|m| self.meta(&m, cx)))
                                    .child(self.body_area(window, cx)),
                            )
                            // Draft replies to this thread (hidden while one is open here).
                            .when(compose.is_none(), |d| {
                                d.children(detail.drafts.iter().map(|dr| self.draft_block(dr, cx)))
                            })
                            // Reply / forward: the body above shrinks (the
                            // webview follows its bounds).
                            .when_some(compose, |d, compose| {
                                let form = compose.read(cx).min_height();
                                d.child(
                                    div()
                                        .flex_none()
                                        .h(relative(0.5))
                                        // Plus the padding above the form.
                                        .min_h(ui::rem(form + 12.))
                                        .pt_3()
                                        .child(compose),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// File types Windows runs (or that run code) when opened. These are shown
/// selected in Explorer instead: the user decides, with Mark-of-the-Web.
fn runs_code(path: &std::path::Path) -> bool {
    const RISKY: &[&str] = &[
        "exe", "com", "scr", "pif", "msi", "msp", "bat", "cmd", "ps1", "psm1", "vbs", "vbe",
        "js", "jse", "wsf", "wsh", "hta", "lnk", "url", "reg", "cpl", "jar", "appref-ms",
        "application", "msc", "scf", "inf", "chm", "iso", "img", "vhd", "vhdx",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| RISKY.iter().any(|r| e.eq_ignore_ascii_case(r)))
}

#[cfg(test)]
mod runs_code_tests {
    use super::runs_code;
    use std::path::Path;

    #[test]
    fn flags_risky_types_only() {
        assert!(runs_code(Path::new("a.EXE")));
        assert!(runs_code(Path::new("x.lnk")));
        assert!(!runs_code(Path::new("report.pdf")));
        assert!(!runs_code(Path::new("noext")));
        assert!(!runs_code(Path::new("photo.jpg")));
    }
}
