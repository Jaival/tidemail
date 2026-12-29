//! What the reader draws around and in the open mail: toolbar, subject,
//! message strip, sender, attachments, drafts and the body area.

use std::path::Path;

use gpui_kit::component::{tooltip::Tooltip, ActiveTheme};
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{Attachment, DraftRow, MessageMeta, ProjectSuggestion, SendState, ThreadDetail, ThreadRow};

use super::{page, text::QUOTE_BUTTON, Reader, STRIP_INSET};
use crate::{
    actions::{
        Archive, Forward, PickLabel, PickMove, PickProject, Reply, ReplyAll, ToggleStar, Trash,
    },
    features::status::Download,
    fonts::Fonts,
    format, motion,
    theme::{colors, CHIP_ALPHA},
    ui,
};

/// Longest line of a plain-text mail, in widths of "0". In the interface font
/// that is about 72 letters. In the code font every letter is as wide as "0";
/// 78 keeps the lines of senders who wrap their mail themselves.
const TEXT_COLUMNS: f32 = 62.0;
const CODE_COLUMNS: f32 = 78.0;

fn sender(m: &MessageMeta) -> &str {
    if m.from_name.is_empty() {
        &m.from_email
    } else {
        &m.from_name
    }
}

/// The file extension, if it is short enough for the tile of a card.
fn file_type(name: &str) -> Option<String> {
    let ext = Path::new(name).extension()?.to_str()?;
    (ext.chars().count() <= 4).then(|| ext.to_lowercase())
}

impl Reader {
    fn toolbar(&self, thread: &ThreadRow, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *colors(cx);
        let star = |path, color| ui::icon(path, ui::ICON_BUTTON, color);
        let star = match (thread.is_starred, self.state.read(cx).is_new_star(thread.id)) {
            (false, _) => star("icons/tide-star.svg", c.muted_fg).into_any_element(),
            (true, false) => star("icons/tide-star-fill.svg", c.warning).into_any_element(),
            (true, true) => {
                motion::star_on(star("icons/tide-star-fill.svg", c.warning)).into_any_element()
            }
        };
        let (archive_icon, archive) = if self.state.read(cx).in_archive() {
            ("icons/tide-inbox.svg", "Move to Inbox  e")
        } else {
            ("icons/tide-archive.svg", "Archive  e")
        };
        macro_rules! button {
            ($id:literal, $icon:expr, $tip:expr, $action:expr) => {
                button!(ui::icon_button($id, $icon, $tip, cx), $action)
            };
            ($button:expr, $action:expr) => {
                $button.on_click(cx.listener(
                    |_, _: &ClickEvent, window, cx| window.dispatch_action(Box::new($action), cx),
                ))
            };
        }
        div()
            .h(ui::rem(44.))
            .flex()
            .flex_none()
            .items_center()
            .gap_0p5()
            // The icons line up with the text column, not their buttons.
            .ml(px(-10.))
            .mr(px(-6.))
            // The main action: the only one with a word.
            .child(
                div()
                    .id("reply")
                    .h(ui::rem(28.))
                    .px(px(10.))
                    .mr_1()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded(px(ui::RADIUS))
                    .bg(c.raised)
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|d| d.bg(c.raised.blend(c.hover)))
                    .child(ui::icon("icons/tide-reply.svg", 16., c.fg))
                    .child("Reply")
                    .tooltip(|window, cx| Tooltip::new("Reply  r").build(window, cx))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Reply), cx)),
            )
            .child(button!("reply-all", "icons/tide-replyall.svg", "Reply all  a", ReplyAll))
            .child(button!("forward", "icons/tide-forward.svg", "Forward  f", Forward))
            .child(div().flex_1())
            .child(button!("archive", archive_icon, archive, Archive))
            .child(button!("trash", "icons/tide-trash.svg", "Trash  #", Trash))
            .child(button!(ui::icon_button_of("star", star, "Star  s", cx), ToggleStar))
            .child(button!("label", "icons/tide-label.svg", "Label  l", PickLabel))
            .child(button!(
                "move",
                "icons/tide-move.svg",
                "Move to  v",
                PickMove
            ))
    }

    pub(super) fn header(&self, detail: &ThreadDetail, cx: &mut Context<Self>) -> impl IntoElement {
        let subject: SharedString = if detail.thread.subject.is_empty() {
            "(no subject)".into()
        } else {
            detail.thread.subject.clone().into()
        };
        div()
            .flex_none()
            .px(px(ui::SHEET_PAD))
            .pb_3()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(self.toolbar(&detail.thread, cx))
            .child(
                div()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(ui::rem(ui::TEXT_XL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(subject),
            )
            .child(self.project_row(detail, cx))
    }

    /// Under the subject: the thread's project (or "Add to project", or the
    /// suggestion), then its labels.
    fn project_row(&self, detail: &ThreadDetail, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *colors(cx);
        let state = self.state.read(cx);
        let labels = || {
            detail
                .label_keys
                .iter()
                .filter_map(|k| state.labels.iter().find(|l| &l.label_key == k))
                .filter(|l| !l.is_system)
        };
        let projects: Vec<_> = labels().filter_map(|l| l.project_name()).collect();
        let project = projects.join(", ");
        let chips: Vec<_> = labels()
            .filter(|l| l.project_name().is_none())
            .map(|l| {
                let color = l.color.as_deref().map_or(c.muted_fg, format::parse_color);
                ui::chip(l.name.clone(), color)
            })
            .collect();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .child(match self.suggestion.clone() {
                Some(s) => self.suggestion_row(s, detail.thread.id, cx).into_any_element(),
                None => div()
                    .id("project")
                    .h(ui::rem(22.))
                    // The icon lines up with the subject; the hover fill reaches out.
                    .ml(px(-6.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded(px(ui::RADIUS_SM))
                    .cursor_pointer()
                    .hover(|d| d.bg(c.hover))
                    .text_size(ui::rem(ui::TEXT_SM))
                    .text_color(c.muted_fg)
                    .child(ui::icon("icons/tide-project.svg", 14., c.muted_fg))
                    .child(if project.is_empty() {
                        div().child("Add to project")
                    } else {
                        div().text_color(c.fg).child(project)
                    })
                    .child(ui::key("p", &c))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(PickProject), cx))
                    .into_any_element(),
            })
            .children(chips)
    }

    /// "Add to House?" with Add (`p` `Enter` does the same) and × (no more
    /// suggestions for this sender).
    fn suggestion_row(
        &self,
        s: ProjectSuggestion,
        thread_id: i64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = *colors(cx);
        let (project, email) = (s.project.clone(), s.email.clone());
        div()
            .h(ui::rem(22.))
            .flex()
            .items_center()
            .gap_2()
            .text_size(ui::rem(ui::TEXT_SM))
            .child(ui::icon("icons/tide-project.svg", 14., c.muted_fg))
            .child(div().text_color(c.muted_fg).child(format!("Add to {}?", s.project)))
            .child(
                ui::text_button("suggest-add", "Add", &c)
                    .child(ui::key_hint(&["p"], "", cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.suggestion = None;
                        this.state.update(cx, |s, _| s.suggested = None);
                        let project = project.clone();
                        this.state
                            .update(cx, |st, cx| st.set_project(thread_id, Some(project), cx));
                    })),
            )
            .child(
                ui::small_icon_button("suggest-off", "icons/tide-close.svg", 20., 12., &c)
                    .tooltip(|window, cx| {
                        Tooltip::new("No more suggestions for this sender").build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.suggestion = None;
                        let email = email.clone();
                        this.state.update(cx, |st, cx| {
                            st.suggested = None;
                            st.suggest_off(email, cx)
                        });
                        cx.notify();
                    })),
            )
    }

    /// The messages other than the open one, one line each; click opens it.
    pub(super) fn strip(&self, detail: &ThreadDetail, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .id("strip")
            .flex_none()
            // The avatars line up with the subject; the box reaches out.
            .mx(px(-STRIP_INSET))
            .p_1()
            .rounded(px(ui::RADIUS_LG))
            .bg(c.raised)
            // Smaller while a reply is open under the thread.
            .max_h(relative(if self.compose_here() { 0.16 } else { 0.3 }))
            .overflow_y_scroll()
            .track_scroll(&self.strip_scroll)
            .flex()
            .flex_col()
            .children(
                detail
                    .messages
                    .iter()
                    .filter(|m| Some(m.id) != self.expanded)
                    .map(|m| {
                        let id = m.id;
                        div()
                            .id(("msg", id as usize))
                            .h(ui::rem(34.))
                            .flex_none()
                            .px(px(STRIP_INSET - 4.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(ui::RADIUS))
                            .cursor_pointer()
                            .hover(|d| d.bg(c.hover))
                            .text_size(ui::rem(ui::TEXT_SM))
                            .on_click(cx.listener(move |this, _, _, cx| this.expand(id, cx)))
                            .child(ui::avatar(sender(m), 20.))
                            .child(
                                div()
                                    .w(ui::rem(104.))
                                    .flex_none()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(sender(m).to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c.muted_fg)
                                    .child(m.snippet.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(c.muted_fg)
                                    .child(format::list_date(m.internal_date)),
                            )
                    }),
            )
    }

    /// Sender line, "Load images" and attachments of the open message.
    pub(super) fn meta(&self, m: &MessageMeta, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let show_images = self
            .body
            .as_ref()
            .is_some_and(|b| b.remote_images && !b.body.as_ref().is_some_and(|b| b.load_images));
        let email = m.from_email.clone();
        let attachments: Vec<_> = m.attachments.iter().filter(|a| !a.is_inline).collect();
        let downloads = self.state.read(cx).downloads.iter();
        let downloads = downloads.filter(|d| m.attachments.iter().any(|a| a.id == d.id));
        div()
            .flex_none()
            .pt_3()
            .pb(px(14.))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(ui::avatar(sender(m), 34.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_none()
                                            // A long name leaves room for the address.
                                            .max_w(relative(0.6))
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(sender(m).to_string()),
                                    )
                                    .when(!m.from_name.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(ui::rem(ui::TEXT_SM))
                                                .text_color(c.muted_fg)
                                                .child(m.from_email.clone()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ui::rem(ui::TEXT_SM))
                                    .text_color(c.muted_fg)
                                    .child(format!("to {}", m.to_text)),
                            ),
                    )
                    .when_some(m.send_state, |d, state| {
                        let (text, color) = match state {
                            SendState::Sending => ("Sending…", c.muted_fg),
                            SendState::Queued => ("Queued (offline)", c.warning),
                            SendState::Failed => ("Not sent", c.danger),
                        };
                        d.child(ui::chip(text, color))
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_size(ui::rem(ui::TEXT_SM))
                            .text_color(c.muted_fg)
                            .child(format::message_date(m.internal_date)),
                    ),
            )
            .when(show_images, |d| {
                d.child(
                    div()
                        .id("load-images")
                        .flex_none()
                        .self_start()
                        .px_2()
                        .h(ui::rem(24.))
                        .flex()
                        .items_center()
                        .rounded(px(ui::RADIUS))
                        .border_1()
                        .border_color(c.line)
                        .cursor_pointer()
                        .hover(|d| d.bg(c.hover))
                        .text_size(ui::rem(ui::TEXT_SM))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.allow_images(email.clone(), cx)
                        }))
                        .child("Load images from this sender"),
                )
            })
            .when(!attachments.is_empty(), |d| {
                d.child(
                    div()
                        .id("attachments")
                        // Two rows of cards and half of the third: the mail
                        // keeps its room.
                        .max_h(ui::rem(140.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(attachments.into_iter().map(|a| self.attachment(a, cx))),
                )
            })
            .children(downloads.map(|d| {
                div()
                    .debug_selector(|| "download".into())
                    .text_size(ui::rem(ui::TEXT_SM))
                    .text_color(c.muted_fg)
                    .child(page::download_text(d))
            }))
    }

    /// Card of an attachment of the open message; click downloads and opens it.
    fn attachment(&self, a: &Attachment, cx: &Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let id = a.id;
        let full_name = SharedString::from(a.filename.clone());
        let thread = self.thread.as_ref();
        let download = Download {
            id,
            name: a.filename.clone(),
            subject: thread.map(|t| t.thread.subject.clone()).unwrap_or_default(),
            size: a.size,
            received: 0,
        };
        div()
            .id(("att", id as usize))
            .debug_selector(|| format!("attachment-{id}"))
            .w(ui::rem(216.))
            .max_w_full()
            .p(px(7.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(ui::RADIUS_LG))
            .bg(c.raised)
            .cursor_pointer()
            .hover(|d| d.bg(c.raised.blend(c.hover)))
            // The card can cut a long name.
            .tooltip(move |window, cx| Tooltip::new(full_name.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| s.download(download.clone(), cx))
            }))
            .child(
                div()
                    .size(ui::rem(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(ui::RADIUS))
                    .bg(Hsla { a: CHIP_ALPHA, ..c.accent })
                    .text_size(ui::rem(ui::TEXT_XS))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.accent)
                    .child(match file_type(&a.filename) {
                        Some(ext) => ext.into_any_element(),
                        None => ui::icon("icons/tide-attach.svg", 16., c.accent).into_any_element(),
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(ui::rem(ui::TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .child(a.filename.clone()),
                    )
                    .child(
                        div()
                            .text_size(ui::rem(ui::TEXT_XS))
                            .text_color(c.muted_fg)
                            .child(format::file_size(a.size)),
                    ),
            )
    }

    /// Under a plain-text mail that ends in a quote: opens it in place.
    fn quote_button(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let c = colors(cx);
        let (quote, open) = self.text.quote()?;
        let verb = if open { "Hide" } else { "Show" };
        let label = match &quote.name {
            Some(name) => format!("{verb} quote from {name}"),
            None => format!("{verb} quote"),
        };
        Some(
            div()
                .id("quote")
                .debug_selector(|| "quote".into())
                .flex_none()
                .self_start()
                .max_w_full()
                .h(ui::rem(QUOTE_BUTTON))
                // The icon lines up with the text; the hover fill reaches out.
                .ml(px(-6.))
                .pl(px(6.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(ui::RADIUS))
                .cursor_pointer()
                .hover(|d| d.bg(c.hover).text_color(c.fg))
                .text_size(ui::rem(ui::TEXT_SM))
                .text_color(c.muted_fg)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.text.toggle_quote(window, cx);
                    cx.notify();
                }))
                .child(ui::chevron(self.text.unfolded, 13., c.muted_fg))
                .child(div().min_w_0().truncate().child(label))
                .into_any_element(),
        )
    }

    /// "Draft" line at the end of the thread; click opens it in compose.
    pub(super) fn draft_block(&self, d: &DraftRow, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let id = d.id;
        let text = match d.snippet.as_str() {
            "" => "(empty)".to_string(),
            s => s.to_string(),
        };
        div()
            .id(("draft", id as usize))
            .flex_none()
            .mt_2()
            .h(ui::rem(36.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(c.line)
            .cursor_pointer()
            .hover(|d| d.bg(c.hover))
            .text_size(ui::rem(ui::TEXT_SM))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| s.open_draft(id, cx))
            }))
            .child(ui::icon("icons/tide-drafts.svg", 14., c.danger))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.danger)
                    .child(if d.failed { "Not sent" } else { "Draft" }),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(c.muted_fg).child(text))
            .child(
                div()
                    .flex_none()
                    .text_color(c.muted_fg)
                    .child(format::list_date(d.updated_at)),
            )
    }

    /// The webview on light paper, or native text on the sheet when the
    /// message has no HTML.
    pub(super) fn body_area(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let area = div().flex_1().min_h_0();
        match (&self.host, self.html_mode) {
            (Some(host), true) => {
                // Our own element instead of `gpui_webview`'s: that one sets the
                // WebView2 bounds and visibility on every frame (costly while the
                // list scrolls). Visibility is `sync_visibility`'s job.
                let (view, applied) = (host.view.clone(), host.applied.clone());
                area.rounded(px(ui::RADIUS))
                    // The paper is close to the light sheets: an edge.
                    .border_1()
                    .border_color(c.line)
                    .bg(c.paper)
                    // Keeps the webview's square corners inside the round ones.
                    .p(px(2.))
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                if applied.replace(bounds) != bounds {
                                    let rect = wry::Rect {
                                        position: wry::dpi::LogicalPosition::new(
                                            f64::from(bounds.origin.x),
                                            f64::from(bounds.origin.y),
                                        )
                                        .into(),
                                        size: wry::dpi::LogicalSize::new(
                                            f64::from(bounds.size.width),
                                            f64::from(bounds.size.height),
                                        )
                                        .into(),
                                    };
                                    let _ = view.read(cx).set_bounds(rect);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    )
            }
            _ => {
                if self.body.as_ref().is_none_or(|b| b.body.is_none()) {
                    // A signed-out account cannot download it.
                    let signed_out = self.thread.as_ref().is_some_and(|t| {
                        let s = self.state.read(cx);
                        s.account(t.thread.account_id).is_some_and(|a| a.signed_out)
                    });
                    return area.text_color(c.muted_fg).child(if signed_out {
                        "Sign in to this account to download this message (Ctrl+K, Sign in)"
                    } else {
                        "Loading message…"
                    });
                }
                let settings = &self.state.read(cx).settings;
                // Plain-text mail is often code, logs or keys: the code font
                // (and with it "Hide secrets in code"), unless switched off.
                let (family, size, columns) = if settings.plain_text_mono {
                    let code = Fonts::from_settings(settings).code();
                    (code.family.into(), ui::TEXT_MONO, CODE_COLUMNS)
                } else {
                    (cx.theme().font_family.clone(), ui::TEXT_LG, TEXT_COLUMNS)
                };
                let fonts = cx.text_system();
                let zero = fonts
                    .ch_advance(fonts.resolve_font(&font(family.clone())), px(size))
                    .map_or(size * 0.6, f32::from);
                let button = self.quote_button(cx);
                area.max_w(ui::rem(zero * columns))
                    .child(self.text.element(family, size, c.fg, button, window, cx))
            }
        }
    }
}
