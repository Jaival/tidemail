//! Toast content: an action result with "Undo", or an error. The shell owns
//! the current toast and places it (ADR 0002): bottom of the list pane in
//! Tide, the hint bar in Command. Never over the webview, so no
//! `Overlay::Toast` is pushed.

use std::time::Duration;

use gpui_kit::{prelude::FluentBuilder, *};

use crate::{theme::colors, ui};

/// How long a toast stays (also the undo window of the engine).
pub const LIFETIME: Duration = Duration::from_secs(5);
/// "Undo send" stays for the send queue's undo window (ADR 0004), an action on
/// many threads for its own (`Config::undo_delay`).
pub const SEND_LIFETIME: Duration = Duration::from_secs(10);
/// Notices and errors have no undo window; they stay long enough to read.
pub const NOTICE_LIFETIME: Duration = Duration::from_secs(12);

/// Steps of a notice's timer: it counts only while the window is active.
const ACTIVE_TICK: Duration = Duration::from_millis(250);

pub struct Toast {
    pub text: SharedString,
    /// What "Undo" reverts; `None` for errors and notices.
    pub undo: Option<Undo>,
    pub tone: Tone,
    /// A second button: "Always for this sender" after `p` (ADR 0005).
    pub offer: Option<RuleOffer>,
}

/// "Always for this sender": a project rule the user can confirm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleOffer {
    /// The sender ("ann@x.io").
    pub pattern: String,
    /// Display name of the project.
    pub project: String,
}

/// Icon and edge colour of a toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Success,
    Error,
}

pub enum Undo {
    /// Action queue rows (`AppState::undo`).
    Actions(Vec<i64>),
    /// An outbox row (`AppState::take_back_send`).
    Send(i64),
    /// A discarded draft (`AppState::restore_draft`); `reopen` opens it again.
    Draft { key: String, reopen: bool },
    /// A sender's inbox group: the choice before (`AppState::set_group`).
    Group {
        pattern: String,
        before: Option<tidemail_db::types::InboxGroup>,
    },
}

impl Toast {
    pub fn new(tone: Tone, text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            undo: None,
            tone,
            offer: None,
        }
    }

    pub fn undo(mut self, undo: Undo) -> Self {
        self.undo = Some(undo);
        self
    }

    pub fn offer(mut self, offer: Option<RuleOffer>) -> Self {
        self.offer = offer;
        self
    }

    pub fn lifetime(&self) -> Duration {
        if self.offer.is_some() {
            return SEND_LIFETIME;
        }
        match &self.undo {
            Some(Undo::Actions(ids)) if ids.len() > 1 => SEND_LIFETIME,
            Some(Undo::Actions(_) | Undo::Draft { .. }) => LIFETIME,
            Some(Undo::Send(_) | Undo::Group { .. }) => SEND_LIFETIME,
            None => NOTICE_LIFETIME,
        }
    }
}

/// Wait until a toast with this lifetime expires. Undo toasts run on wall-clock time (the
/// engine's undo window). Notices and errors count only while `active()`,
/// so one that arrives while the user is in the browser (sign-in) or the
/// window is in the tray is still there when they come back.
pub async fn expire(
    lifetime: Duration,
    has_undo: bool,
    executor: BackgroundExecutor,
    mut active: impl FnMut() -> bool,
) {
    if has_undo {
        executor.timer(lifetime).await;
        return;
    }
    let mut left = lifetime;
    while !left.is_zero() {
        let step = ACTIVE_TICK.min(left);
        executor.timer(step).await;
        if active() {
            left -= step;
        }
    }
}

/// Colour of the toast's icon and edge.
fn tone_color(tone: Tone, cx: &App) -> Hsla {
    let c = colors(cx);
    match tone {
        Tone::Info => c.accent,
        // The component theme's green; our palettes have no success colour.
        Tone::Success => gpui_kit::component::ActiveTheme::theme(cx).success,
        Tone::Error => c.danger,
    }
}

/// Icon, text, an offer button, an "Undo" button with its key, and a close
/// button. When `stacked` is true and an offer is present (Tide's narrow
/// floating card), the action buttons sit on a second row so the message does
/// not wrap beside them.
pub fn content(
    toast: &Toast,
    stacked: bool,
    on_offer: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_undo: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let c = colors(cx);
    let icon = match toast.tone {
        Tone::Info => "icons/tide-info.svg",
        Tone::Success => "icons/tide-done.svg",
        Tone::Error => "icons/tide-alert.svg",
    };
    let text = div()
        .flex_1()
        .min_w_0()
        .text_color(if toast.tone == Tone::Error { c.danger } else { c.fg })
        .child(toast.text.clone());
    let offer_btn = toast.offer.is_some().then(|| {
        div()
            .id("toast-offer")
            .flex_none()
            .px_1()
            .rounded(px(ui::RADIUS_SM))
            .cursor_pointer()
            .hover(|d| d.bg(c.hover))
            .text_color(c.accent)
            .font_weight(FontWeight::MEDIUM)
            .child("Always for this sender")
            .on_click(on_offer)
    });
    let undo_btn = toast.undo.is_some().then(|| {
        div()
            .id("toast-undo")
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .rounded(px(ui::RADIUS_SM))
            .cursor_pointer()
            .hover(|d| d.bg(c.hover))
            .text_color(c.accent)
            .font_weight(FontWeight::MEDIUM)
            .child("Undo")
            .child(ui::key_hint(&["Ctrl", "Z"], "", cx))
            .on_click(on_undo)
    });
    let close_btn = div()
        .id("toast-close")
        .flex_none()
        .size(ui::rem(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(ui::RADIUS_SM))
        .cursor_pointer()
        .hover(|d| d.bg(c.hover))
        .child(ui::icon("icons/tide-close.svg", 14., c.muted_fg))
        .on_click(on_close);
    if stacked && offer_btn.is_some() {
        return div()
            .flex()
            .flex_col()
            .gap_1()
            .text_size(ui::rem(ui::TEXT_SM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::icon(icon, 16., tone_color(toast.tone, cx)))
                    .child(text)
                    .child(close_btn),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl(ui::rem(24.))
                    .when_some(offer_btn, |d, b| d.child(b))
                    .when_some(undo_btn, |d, b| d.child(b)),
            );
    }
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(ui::rem(ui::TEXT_SM))
        .child(ui::icon(icon, 16., tone_color(toast.tone, cx)))
        .child(text)
        .when_some(offer_btn, |d, b| d.child(b))
        .when_some(undo_btn, |d, b| d.child(b))
        .child(close_btn)
}

/// Content on a floating card (list pane), with an edge in the tone's colour.
pub fn card(content: Div, tone: Tone, cx: &App) -> Div {
    let c = colors(cx);
    div()
        .relative()
        // A click on "Undo" must not also open the thread under the toast.
        .occlude()
        .rounded(px(ui::RADIUS_LG))
        .border_1()
        .border_color(c.border)
        .bg(c.chrome)
        .shadow_lg()
        // The edge follows the card's corners. A 4 px strip cannot: a radius
        // is at most half the width. So a wider one, covered from 4 px on.
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(20.))
                .rounded_l(px(ui::RADIUS_LG - 1.))
                .bg(tone_color(tone, cx)),
        )
        .child(
            div()
                .relative()
                .ml(px(4.))
                .pl_3()
                .pr_2()
                .py_2()
                .rounded_r(px(ui::RADIUS_LG - 1.))
                .bg(c.chrome)
                .child(content),
        )
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui_kit::TestAppContext;

    // No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
    use super::{expire, Duration, Toast, Tone, Undo};

    fn run(toast: Toast, active: Rc<Cell<bool>>, cx: &mut TestAppContext) -> Rc<Cell<bool>> {
        let done = Rc::new(Cell::new(false));
        let (d, executor) = (done.clone(), cx.executor());
        cx.foreground_executor()
            .spawn(async move {
                expire(toast.lifetime(), toast.undo.is_some(), executor, move || active.get()).await;
                d.set(true);
            })
            .detach();
        done
    }

    fn wait(secs: f32, cx: &mut TestAppContext) {
        cx.executor().advance_clock(Duration::from_secs_f32(secs));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn notices_count_only_active_time(cx: &mut TestAppContext) {
        let active = Rc::new(Cell::new(false));
        let notice = Toast::new(Tone::Info, "Signed in");
        let done = run(notice, active.clone(), cx);
        wait(60., cx);
        assert!(!done.get());
        active.set(true);
        wait(11.5, cx);
        assert!(!done.get());
        wait(1., cx);
        assert!(done.get());
    }

    #[gpui_kit::test]
    fn undo_toasts_keep_the_undo_window(cx: &mut TestAppContext) {
        let undo = Toast::new(Tone::Info, "Archived").undo(Undo::Actions(vec![1]));
        let done = run(undo, Rc::new(Cell::new(false)), cx);
        wait(4.9, cx);
        assert!(!done.get());
        wait(0.2, cx);
        assert!(done.get());
    }
}
