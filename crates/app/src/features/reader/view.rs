//! What the reader draws around and in the open mail: toolbar, subject,
//! message strip, sender, attachments, drafts and the body area.

use gpui_kit::component::{tooltip::Tooltip, ActiveTheme};
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{DraftRow, MessageMeta, ProjectSuggestion, SendState, ThreadDetail};

use super::{page, Reader, STRIP_INSET};
use crate::{
    actions::{
        Archive, Forward, PickLabel, PickMove, PickProject, Reply, ReplyAll, ToggleStar, Trash,
    },
    fonts::Fonts,
    format,
    theme::colors,
    ui,
};

fn sender(m: &MessageMeta) -> &str {
    if m.from_name.is_empty() {
        &m.from_email
    } else {
        &m.from_name
    }
}

impl Reader {
    fn toolbar(&self, starred: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *colors(cx);
        let (star, star_color) = if starred {
            ("icons/tide-star-fill.svg", c.warning)
        } else {
            ("icons/tide-star.svg", c.muted_fg)
        };
        let (archive_icon, archive) = if self.state.read(cx).in_archive() {
            ("icons/tide-inbox.svg", "Move to Inbox  e")
        } else {
            ("icons/tide-archive.svg", "Archive  e")
        };
        macro_rules! button {
            ($id:literal, $icon:expr, $tip:expr, $action:expr) => {
                button!($id, $icon, c.muted_fg, $tip, $action)
            };
            ($id:literal, $icon:expr, $color:expr, $tip:expr, $action:expr) => {
                ui::icon_button_in($id, $icon, $color, $tip, cx).on_click(cx.listener(
                    |_, _: &ClickEvent, window, cx| window.dispatch_action(Box::new($action), cx),
                ))
            };
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_0p5()
            // The main action: the only one with a word.
            .child(
                div()
                    .id("reply")
                    .h(ui::rem(28.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded(px(ui::RADIUS))
                    .border_1()
                    .border_color(c.border)
                    .text_size(ui::rem(ui::TEXT_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|d| d.bg(c.hover))
                    .child(ui::icon("icons/tide-reply.svg", 16., c.fg))
                    .child("Reply")
                    .tooltip(|window, cx| Tooltip::new("Reply  r").build(window, cx))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Reply), cx)),
            )
            .child(button!("reply-all", "icons/tide-replyall.svg", "Reply all  a", ReplyAll))
            .child(button!("forward", "icons/tide-forward.svg", "Forward  f", Forward))
            .child(div().w(ui::rem(12.)).flex_none())
            .child(button!("archive", archive_icon, archive, Archive))
            .child(button!("trash", "icons/tide-trash.svg", "Trash  #", Trash))
            .child(button!("star", star, star_color, "Star  s", ToggleStar))
            .child(button!("label", "icons/tide-label.svg", "Label  l", PickLabel))
            .child(button!(
                "move",
                "icons/tide-move.svg",
                "Move to  v",
                PickMove
            ))
            .child(button!(
                "project",
                "icons/tide-project.svg",
                "Project  p",
                PickProject
            ))
    }

    pub(super) fn header(&self, detail: &ThreadDetail, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let subject: SharedString = if detail.thread.subject.is_empty() {
            "(no subject)".into()
        } else {
            detail.thread.subject.clone().into()
        };
        let chips: Vec<_> = detail
            .label_keys
            .iter()
            .filter_map(|k| state.labels.iter().find(|l| &l.label_key == k))
            .filter(|l| !l.is_system)
            .map(|l| {
                if let Some(project) = l.project_name() {
                    ui::chip(project.to_owned(), colors(cx).muted_fg)
                } else {
                    let color = match &l.color {
                        Some(c) => format::parse_color(c),
                        None => colors(cx).muted_fg,
                    };
                    ui::chip(l.name.clone(), color)
                }
            })
            .collect();
        div()
            .flex_none()
            .px_4()
            .pt_3()
            .pb_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.toolbar(detail.thread.is_starred, cx))
            .child(
                div()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(ui::rem(ui::TEXT_XL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(subject),
            )
            .when(!chips.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap_1().children(chips))
            })
            .when_some(self.suggestion.clone(), |d, s| {
                d.child(self.suggestion_row(s, detail.thread.id, cx))
            })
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

    /// One line per message other than the open one; click opens it.
    pub(super) fn strip(&self, detail: &ThreadDetail, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .id("strip")
            .flex_none()
            // The text lines up with the subject; the hover fill reaches out.
            .mx(px(-STRIP_INSET))
            // Smaller while a reply is open under the thread.
            .max_h(relative(if self.compose_here() { 0.12 } else { 0.3 }))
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
                            .h(ui::rem(28.))
                            .flex_none()
                            .px(px(STRIP_INSET))
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(ui::RADIUS))
                            .cursor_pointer()
                            .hover(|d| d.bg(c.hover))
                            .text_size(ui::rem(ui::TEXT_SM))
                            .on_click(cx.listener(move |this, _, _, cx| this.expand(id, cx)))
                            .child(
                                div()
                                    .w(ui::rem(140.))
                                    .flex_none()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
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
        div()
            .flex_none()
            .py_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::avatar(sender(m), 28.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{} <{}>", sender(m), m.from_email)),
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
                        .border_color(c.border)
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
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(attachments.into_iter().map(|a| {
                            let (id, name, size) = (a.id, a.filename.clone(), a.size);
                            div()
                                .id(("att", id as usize))
                                .h(ui::rem(26.))
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_1()
                                .rounded(px(ui::RADIUS))
                                .border_1()
                                .border_color(c.border)
                                .cursor_pointer()
                                .hover(|d| d.bg(c.hover))
                                .text_size(ui::rem(ui::TEXT_SM))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_attachment(id, name.clone(), size, cx)
                                }))
                                .child(ui::icon("icons/tide-attach.svg", 14., c.muted_fg))
                                .child(a.filename.clone())
                                .child(
                                    div()
                                        .text_color(c.muted_fg)
                                        .child(page::size(a.size)),
                                )
                        })),
                )
            })
            .when_some(self.notice.clone(), |d, n| {
                d.child(
                    div()
                        .text_size(ui::rem(ui::TEXT_SM))
                        .text_color(c.muted_fg)
                        .child(n),
                )
            })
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
            .border_color(c.border)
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

    /// The webview, or native text when the message has no HTML.
    pub(super) fn body_area(&self, cx: &App) -> impl IntoElement {
        let c = colors(cx);
        let area = div()
            .flex_1()
            .min_h_0()
            .rounded(px(ui::RADIUS))
            .overflow_hidden()
            // The mail surface is close to the light backgrounds: an edge.
            .border_1()
            .border_color(c.border)
            .bg(c.paper)
            .text_color(c.paper_fg);
        match (&self.host, self.html_mode) {
            (Some(host), true) => {
                // Our own element instead of `gpui_webview`'s: that one sets the
                // WebView2 bounds and visibility on every frame (costly while the
                // list scrolls). Visibility is `sync_visibility`'s job.
                let (view, applied) = (host.view.clone(), host.applied.clone());
                area.child(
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
                    return area.child(div().p_4().child(if signed_out {
                        "Sign in to this account to download this message (Ctrl+K, Sign in)"
                    } else {
                        "Loading message…"
                    }));
                }
                let settings = &self.state.read(cx).settings;
                // Plain-text mail is often code, logs or keys: the code font
                // (and with it "Hide secrets in code"), unless switched off.
                let (font, size) = if settings.plain_text_mono {
                    let code = Fonts::from_settings(settings).code();
                    (code.family.into(), ui::TEXT_MONO)
                } else {
                    (cx.theme().font_family.clone(), ui::TEXT_LG)
                };
                area.child(self.text.element(font, size, c.paper_fg))
            }
        }
    }
}
