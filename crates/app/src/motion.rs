//! Every motion of the app: what moves, how far and for how long. The rest of
//! the code names a motion and never a duration or a curve.
//!
//! With "Animation effects" off in Windows the first frame is the final one.
//! `gpui_kit::init` reads that setting into `App::reduce_motion`, and GPUI's
//! animations and transitions obey it.

use std::time::Duration;

use gpui_kit::base::motion::{transition, Easing, Transition};
use gpui_kit::{
    px, size, Animation, AnimationElement, AnimationExt, App, ElementId, IntoElement, Styled, Svg,
    Transformation, Window,
};

/// Fast at first, then it settles.
const EASE: Easing = Easing::CubicBezier { x1: 0.22, y1: 0.8, x2: 0.3, y2: 1. };

const PANEL: Duration = Duration::from_millis(120);
const SIDE_PANEL: Duration = Duration::from_millis(160);
const TOAST_IN: Duration = Duration::from_millis(180);
/// A toast is drawn for this long after it closed.
pub const TOAST_OUT: Duration = Duration::from_millis(120);
const STAR: Duration = Duration::from_millis(200);
/// A star counts as new for this long: the row shows it when the database has
/// it, and a row that scrolls back later must not play it again.
pub const NEW_STAR: Duration = Duration::from_secs(1);
const TAB: Duration = Duration::from_millis(160);
const SECTION: Duration = Duration::from_millis(150);
const QUOTE: Duration = Duration::from_millis(160);

fn play(duration: Duration, easing: Easing) -> Animation {
    Animation::new(duration).with_easing(move |t| easing.sample(t))
}

/// Fades in, from `x` px at the right of its place and `y` px below it. The
/// margins of `element` are used for that.
fn enter<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
    duration: Duration,
    x: f32,
    y: f32,
) -> AnimationElement<E> {
    element.with_animation(id, play(duration, EASE), move |e, t| {
        let (x, y) = (px(x * (1. - t)), px(y * (1. - t)));
        e.opacity(t).ml(x).mr(-x).mt(y).mb(-y)
    })
}

/// The palette, a picker or Activity opens.
pub fn panel_in<E: Styled + IntoElement + 'static>(panel: E) -> AnimationElement<E> {
    enter("panel-in", panel, PANEL, 0., 6.)
}

/// A panel at the right of the window opens.
pub fn side_panel_in<E: Styled + IntoElement + 'static>(panel: E) -> AnimationElement<E> {
    enter("side-panel-in", panel, SIDE_PANEL, 14., 0.)
}

/// The toast with this number comes.
pub fn toast_in<E: Styled + IntoElement + 'static>(number: usize, toast: E) -> AnimationElement<E> {
    enter(("toast-in", number), toast, TOAST_IN, 0., 14.)
}

/// The toast with this number goes, in [`TOAST_OUT`].
pub fn toast_out<E: Styled + IntoElement + 'static>(number: usize, toast: E) -> AnimationElement<E> {
    toast.with_animation(("toast-out", number), play(TOAST_OUT, EASE), |e, t| e.opacity(1. - t))
}

/// The user starred a mail: the star comes small, grows and settles.
pub fn star_on(star: Svg) -> AnimationElement<Svg> {
    star.with_animation("star-on", play(STAR, Easing::EaseOut), |star, t| {
        let scale = if t < 0.5 { 0.6 + 1.4 * t } else { 1.6 - 0.6 * t };
        star.with_transformation(Transformation::scale(size(scale, scale)))
    })
}

/// Moves to `to`, from where it is. The first value is taken at once.
fn follow(
    id: impl Into<ElementId>,
    to: f32,
    duration: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    transition(id.into(), to, Transition::new(duration).easing(EASE), window, cx)
}

/// Where the line under the inbox tabs is, in tabs: 0.5 is between the first
/// two.
pub fn tab_line(tab: usize, window: &mut Window, cx: &mut App) -> f32 {
    follow("tab-line", tab as f32, TAB, window, cx)
}

/// How far a section of the sidebar is open, 0 to 1.
pub fn section(name: &'static str, open: bool, window: &mut Window, cx: &mut App) -> f32 {
    follow(name, f32::from(u8::from(open)), SECTION, window, cx)
}

/// How far the quote of a mail is open, 0 to 1. A new `number` starts at `open`.
pub fn quote(number: usize, open: bool, window: &mut Window, cx: &mut App) -> f32 {
    follow(("quote", number), f32::from(u8::from(open)), QUOTE, window, cx)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    // No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
    use gpui_kit::{div, Context, ParentElement, Render, TestAppContext, VisualTestContext};

    use super::{enter, follow, AnimationExt, Duration, Easing, IntoElement, Window};

    const TIME: Duration = Duration::from_millis(100);

    /// Draws one motion of each kind and notes how far they are.
    struct Motions {
        to: f32,
        seen: Rc<RefCell<Vec<(f32, f32)>>>,
    }

    impl Render for Motions {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let followed = follow("follow", self.to, TIME, window, cx);
            let seen = self.seen.clone();
            div()
                .child(enter("enter", div(), TIME, 0., 6.))
                .child(div().with_animation("t", super::play(TIME, Easing::Linear), move |d, t| {
                    seen.borrow_mut().push((t, followed));
                    d
                }))
        }
    }

    /// How far both motions are in the first frame, half way and at the end,
    /// and how many frames are asked for after that.
    fn run(cx: &mut TestAppContext) -> (Vec<(f32, f32)>, usize) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let (view, cx) = cx.add_window_view({
            let seen = seen.clone();
            |_, _| Motions { to: 0., seen }
        });
        view.update(cx, |v, cx| {
            v.to = 1.;
            cx.notify();
        });
        cx.run_until_parked();
        let frame = |ms: u64, cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(ms));
            let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
            asked
        };
        let mut at = vec![*seen.borrow().last().unwrap()];
        frame(50, cx);
        at.push(*seen.borrow().last().unwrap());
        frame(60, cx);
        at.push(*seen.borrow().last().unwrap());
        frame(10, cx);
        (at, frame(10, cx))
    }

    #[gpui_kit::test]
    fn a_motion_runs_to_its_end_and_then_asks_for_no_frame(cx: &mut TestAppContext) {
        let (at, asked) = run(cx);
        let [start, middle, end] = at[..] else { unreachable!() };
        assert!(start.0 < 0.1 && start.1 < 0.1, "{start:?}");
        assert!((0.4..0.6).contains(&middle.0), "{middle:?}");
        // The curve is fast at first.
        assert!(middle.1 > 0.7 && middle.1 < 1., "{middle:?}");
        assert_eq!((end, asked), ((1., 1.), 0));
    }

    #[gpui_kit::test]
    fn without_motion_the_first_frame_is_the_final_one(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (at, asked) = run(cx);
        assert_eq!((at, asked), (vec![(1., 1.); 3], 0));
    }
}
