//! The empty inbox: the logo's envelope on still water, and the way to the next
//! inbox group with unread mail.

use std::f32::consts::TAU;

use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{InboxGroup, View};

use crate::{
    motion::Calm,
    state::AppState,
    theme::{colors, Colors},
    ui,
};

/// Part of the height that is under water.
const SEA: f32 = 0.58;
/// The size that the numbers of `WAVES` are for; the sea stretches to the pane.
const SEA_SIZE: (f32, f32) = (572., 300.);
/// Two layers: mean depth, height and length of the waves, alpha of the accent.
const WAVES: [(f32, f32, f32, f32); 2] = [(150., 6.5, 190., 0.16), (172., 5.5, 150., 0.22)];
/// Of the envelope, in px at 100 %.
const ENVELOPE: (f32, f32) = (72., 54.);

/// Fills the sheet (Tide) or the place of the list (Command) while `group` is
/// empty, `calm` on its way to rest.
pub fn render(group: InboxGroup, calm: Calm, state: &Entity<AppState>, cx: &App) -> Div {
    let c = *colors(cx);
    let (width, height) = ENVELOPE;
    let down = calm.down * state.read(cx).settings.text_scale();
    let rock = Transformation::rotate(radians(calm.turn.to_radians()))
        .with_translation(point(px(0.), px(down)));
    let envelope = |path: &'static str, color| {
        svg().path(path).absolute().size_full().text_color(color).with_transformation(rock)
    };
    div()
        .size_full()
        .relative()
        .overflow_hidden()
        .debug_selector(|| "calm".into())
        .child(sea(calm.waves, &c))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(relative(0.71))
                .flex()
                .justify_center()
                .child(
                    div()
                        .relative()
                        .mt(ui::rem(-40.))
                        .w(ui::rem(width))
                        .h(ui::rem(height))
                        .child(envelope("icons/tide-envelope-paper.svg", c.sheet))
                        .child(envelope("icons/tide-envelope.svg", c.fg)),
                ),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(relative(0.22))
                .opacity(calm.words)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(ui::rem(ui::TEXT_XL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("All clear"),
                )
                .child(
                    div()
                        .text_color(c.muted_fg)
                        .child(format!("Nothing left in {}.", group.name())),
                )
                .when_some(next_unread(group, state.read(cx)), |d, (next, unread)| {
                    let state = state.clone();
                    d.child(
                        ui::text_button("calm-next", format!("{} has {unread} unread", next.name()), &c)
                            .debug_selector(|| "calm-next".into())
                            .mt(px(6.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go_group(next, cx))),
                    )
                }),
        )
}

/// The first group after `group` with unread mail, of the account on screen.
fn next_unread(group: InboxGroup, s: &AppState) -> Option<(InboxGroup, i64)> {
    let all = InboxGroup::ALL;
    let at = all.iter().position(|g| *g == group)?;
    (1..all.len()).map(|n| all[(at + n) % all.len()]).find_map(|next| {
        let unread = s.unread(&View {
            label_key: next.key().into(),
            account_id: s.nav.view.account_id,
        });
        (unread > 0).then_some((next, unread))
    })
}

fn sea(moved: [(f32, f32); 2], c: &Colors) -> impl IntoElement {
    let accent = c.accent;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for ((depth, height, length, alpha), moved) in WAVES.into_iter().zip(moved) {
                if let Ok(path) = wave(bounds, depth, height, length, moved) {
                    window.paint_path(path, accent.opacity(alpha));
                }
            }
        },
    )
    .absolute()
    .left_0()
    .bottom_0()
    .w_full()
    .h(relative(SEA))
}

/// One layer: waves on top, and at the bottom the corners of the sheet, which
/// does not clip what is on it to its own.
fn wave(
    b: Bounds<Pixels>,
    depth: f32,
    height: f32,
    length: f32,
    (right, deeper): (f32, f32),
) -> Result<Path<Pixels>> {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let (sx, sy) = (w / SEA_SIZE.0, h / SEA_SIZE.1);
    let at = |x: f32, y: f32| b.origin + point(px(x), px(y));
    let sy = sy * (1. + deeper);
    let top = |x: f32| (depth - height * ((x / sx - right) / length * TAU).sin()) * sy;
    let r = ui::RADIUS_LG;
    let corner = point(px(r), px(r));
    let mut path = PathBuilder::fill();
    path.move_to(at(0., top(0.)));
    let steps = (w / 4.).ceil() as usize;
    for n in 1..=steps {
        let x = w * n as f32 / steps as f32;
        path.line_to(at(x, top(x)));
    }
    path.line_to(at(w, h - r));
    path.arc_to(corner, px(0.), false, true, at(w - r, h));
    path.line_to(at(r, h));
    path.arc_to(corner, px(0.), false, true, at(0., h - r));
    path.close();
    path.build()
}
