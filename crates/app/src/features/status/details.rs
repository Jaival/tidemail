//! The Sync details overlay (`Overlay::SyncDetails`), opened from the status
//! line: per account the last and the next check, the mail on this PC, the
//! message text still to download and the last error. "Sync now" is F5 too.

use std::time::Duration;

use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{Account, AccountSync};

use crate::{
    actions::OpenThread,
    format,
    state::{AppState, Overlay, StateEvent},
    theme::{colors, Colors},
    ui,
};

pub struct SyncDetails {
    state: Entity<AppState>,
    focus: FocusHandle,
    _subscription: Subscription,
}

/// What the panel says about one account: label and value.
fn rows(sync: &AccountSync, now: i64) -> Vec<(&'static str, String)> {
    let ago = |at: i64| format!("{} ago", format::age(now - at));
    let mut mail = match sync.sync_from {
        None => "All mail".to_owned(),
        Some(from) => format!("Since {}", format::long_date(from)),
    };
    if let Some(b) = sync.backfill {
        mail.push_str(&format!(" · listing, {} %", b.percent));
    }
    vec![
        ("Last sync", sync.last_sync_at.map_or("Not yet".into(), ago)),
        (
            "Next check",
            match sync.next_check_at {
                Some(at) if at > now => format!("In {}", format::age(at - now)),
                _ => "Now".into(),
            },
        ),
        ("Mail on this PC", mail),
        (
            "Message text",
            match sync.bodies_left {
                0 => "Downloaded".into(),
                n => format!("{n} left to download"),
            },
        ),
        (
            "Last error",
            match &sync.last_error {
                None => "None since Tidemail started".into(),
                Some(e) => format!("{} ({})", e.text, ago(e.at)),
            },
        ),
    ]
}

impl SyncDetails {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&state, |_, _, event, cx| {
            if matches!(event, StateEvent::StatusChanged | StateEvent::AccountsChanged) {
                cx.notify();
            }
        });
        // The ages and the countdown run while the panel is open.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            state,
            focus,
            _subscription: subscription,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |s, cx| s.close_overlay(&Overlay::SyncDetails, cx));
    }

    fn card(account: &Account, sync: Option<&AccountSync>, now: i64, c: &Colors) -> Div {
        let rows = match sync {
            _ if account.signed_out => vec![("Sync", "Off: signed out".to_owned())],
            None => vec![("Sync", "Not yet".to_owned())],
            Some(s) => rows(s, now),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(ui::rem(ui::TEXT_SM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::dot(Some(format::parse_color(&account.color)), 8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(account.email.clone()),
                    ),
            )
            .children(rows.into_iter().map(|(label, value)| {
                div()
                    .flex()
                    .child(
                        div()
                            .w(ui::rem(120.))
                            .flex_none()
                            .text_color(c.muted_fg)
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().child(value))
            }))
    }
}

impl Render for SyncDetails {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *colors(cx);
        let now = tidemail_db::now_ms();
        let s = self.state.read(cx);
        // Next to the status line: at the right end of the hint bar, else at
        // the bottom left.
        let right = s.spec().hint_bar;
        let cards: Vec<Div> = s
            .accounts
            .iter()
            .map(|a| {
                let sync = s.status.accounts.iter().find(|s| s.account_id == a.id);
                Self::card(a, sync, now, &c)
            })
            .collect();
        let panel = div()
            .id("sync-details")
            .key_context("TidemailSyncDetails")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenThread, _, cx| this.close(cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(ui::rem(400.))
            .max_h(window.viewport_size().height - px(96.))
            .flex()
            .flex_col()
            .rounded(px(ui::RADIUS_LG))
            .border_1()
            .border_color(c.border)
            .bg(c.bg)
            .text_color(c.fg)
            .shadow_lg()
            .child(
                div()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .text_size(ui::rem(ui::TEXT_LG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Sync details"),
            )
            .child(
                div()
                    .id("sync-details-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.))
                    .pb(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .when(cards.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(ui::rem(ui::TEXT_SM))
                                .text_color(c.muted_fg)
                                .child("No accounts yet."),
                        )
                    })
                    .children(cards),
            )
            .child(
                div()
                    .p(px(12.))
                    .flex()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(c.border)
                    .child(
                        ui::button("sync-details-now", "Sync now", false, &c).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, cx| s.sync_now(cx))
                            }),
                        ),
                    )
                    .child(div().flex_1())
                    .child(
                        ui::button("sync-details-done", "Done", true, &c)
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            );
        deferred(
            div()
                .id("sync-details-layer")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_end()
                .map(|d| if right { d.justify_end() } else { d.justify_start() })
                .pb(px(44.))
                .px(px(12.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::{AccountSync, Backfill, SyncError};

    use super::rows;

    #[test]
    fn rows_say_what_is_left_and_what_failed() {
        let mut s = AccountSync {
            last_sync_at: Some(10_000),
            next_check_at: Some(17_000),
            ..Default::default()
        };
        let values = |s: &AccountSync| rows(s, 15_000).into_iter().map(|(_, v)| v).collect::<Vec<_>>();
        assert_eq!(
            values(&s),
            ["5 s ago", "In 2 s", "All mail", "Downloaded", "None since Tidemail started"]
        );
        s.next_check_at = Some(14_000);
        s.backfill = Some(Backfill { percent: 40, older: false });
        s.bodies_left = 812;
        s.last_error = Some(SyncError { text: "No connection to Gmail".into(), at: 3_000 });
        assert_eq!(
            values(&s)[1..],
            [
                "Now",
                "All mail · listing, 40 %",
                "812 left to download",
                "No connection to Gmail (12 s ago)"
            ]
        );
    }
}
