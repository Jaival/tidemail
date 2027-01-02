//! Every motion of the app: what moves, how far and for how long. The rest of
//! the code names a motion and never a duration or a curve.
//!
//! With "Animation effects" off in Windows the first frame is the final one.
//! `gpui_kit::init` reads that setting into `App::reduce_motion`, and GPUI's
//! animations and transitions obey it.

use std::time::Duration;

use gpui_kit::base::motion::{transition, Easing, Interpolate, Transition};
use gpui_kit::{
    px, size, Animation, AnimationElement, AnimationExt, App, ElementId, IntoElement, Styled, Svg,
    Transformation, Window,
};
use tidemail_db::types::InboxGroup;

/// Fast at first, then it settles.
const EASE: Easing = Easing::CubicBezier { x1: 0.22, y1: 0.8, x2: 0.3, y2: 1. };
/// Of Material 3 Expressive, for the sync wave.
const STANDARD: Easing = Easing::CubicBezier { x1: 0.2, y1: 0., x2: 0., y2: 1. };
const ACCELERATE: Easing = Easing::CubicBezier { x1: 0.3, y1: 0., x2: 0.8, y2: 0.15 };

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
const WATER: Duration = Duration::from_millis(250);
const CALM: Duration = Duration::from_millis(1500);
/// The form of a sent message leaves in this time.
pub const SENT_FORM: Duration = Duration::from_millis(120);
/// The mail behind it starts to come after this time, and needs as long.
const SENT_WAIT: Duration = Duration::from_millis(90);
/// Until the mail is back.
pub const SENT: Duration = SENT_WAIT.saturating_add(SENT_FORM);
/// The list can show what an action did for this long after it. What changes
/// later comes from sync and has no motion.
pub const ACTED: Duration = Duration::from_secs(1);
const ROW_OUT: Duration = Duration::from_millis(100);
/// The gap of a row that left shows for this long, then the rows close it.
pub const GAP: Duration = Duration::from_millis(60);
const ROW_MOVE: Duration = Duration::from_millis(140);
/// A row is back in the list, and all rows are at rest.
pub const ROW_BACK: Duration = Duration::from_millis(160);
/// The height of the sync wave changes, or its percentage.
const WAVE: Duration = Duration::from_millis(500);
/// One round of the two pieces of a wave without a percentage.
const WAVE_ROUND: f32 = 1750.;
/// Delay and time in ms of the tail and the head of each piece.
const WAVE_PIECES: [[(f32, f32); 2]; 2] = [[(250., 1000.), (0., 1000.)], [(900., 850.), (650., 850.)]];
/// Whole seconds and whole rounds: the wave has no seam.
const WAVE_LOOP: Duration = Duration::from_secs(7);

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

/// What is on screen, and how far its motion is.
#[derive(Clone, PartialEq)]
struct Shown<K> {
    what: K,
    t: f32,
}

impl<K: Clone + PartialEq> Interpolate for Shown<K> {
    fn interpolate(&self, to: &Self, t: f32) -> Self {
        let t = if self.what == to.what { to.t } else { t };
        Self { what: to.what.clone(), t }
    }
}

/// How far the motion is that started when `what` came, 0 to 1. What is there
/// at first has none. Call it in every frame, also while nothing shows it.
fn since<K: Clone + PartialEq + 'static>(
    id: &'static str,
    what: K,
    duration: Duration,
    easing: Easing,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let policy = Transition::new(duration).easing(easing);
    transition(id, Shown { what, t: 1. }, policy, window, cx).t
}

/// The value at `t` on the straight lines through `stops` of (t, value).
fn along(stops: &[(f32, f32)], t: f32) -> f32 {
    let at = stops.partition_point(|(x, _)| *x <= t).clamp(1, stops.len() - 1);
    let ((x0, y0), (x1, y1)) = (stops[at - 1], stops[at]);
    y0 + (y1 - y0) * (t - x0) / (x1 - x0)
}

/// How far below its place the water in the icon of `folder` is, in px of the
/// icon's drawing. It rises a little too far, then it settles.
pub fn water<K: Clone + PartialEq + 'static>(folder: K, window: &mut Window, cx: &mut App) -> f32 {
    let t = since("water", folder, WATER, Easing::EaseOut, window, cx);
    along(&[(0., 8.), (0.7, -1.2), (1., 0.)], t)
}

/// The empty inbox on its way to rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calm {
    /// Of both layers of the sea: px to the right, and part of its depth that
    /// is added.
    pub waves: [(f32, f32); 2],
    /// Of the envelope: px down, and degrees to the right.
    pub down: f32,
    pub turn: f32,
    /// Opacity of the words.
    pub words: f32,
}

impl Calm {
    fn at(t: f32) -> Self {
        let left = 1. - EASE.sample(t);
        let rock = Easing::EaseInOut.sample(t);
        let words = (t * CALM.as_secs_f32() - 0.15) / 0.3;
        Self {
            waves: [(-90. * left, 0.09 * left), (80. * left, 0.12 * left)],
            down: along(&[(0., -16.), (0.35, 5.), (0.65, -3.), (1., 0.)], rock),
            turn: along(&[(0., -9.), (0.35, 5.), (0.65, -3.), (1., 0.)], rock),
            words: EASE.sample(words),
        }
    }
}

/// `empty` is the inbox group that has no mail left.
pub fn calm(empty: Option<InboxGroup>, window: &mut Window, cx: &mut App) -> Calm {
    Calm::at(since("calm", empty, CALM, Easing::Linear, window, cx))
}

/// The form of a sent message leaves, in [`SENT_FORM`].
pub fn sent_form<E: Styled + IntoElement + 'static>(form: E) -> AnimationElement<E> {
    form.with_animation("sent-form", play(SENT_FORM, EASE), |e, t| {
        e.opacity(1. - t).mt(px(-48. * t)).mb(px(48. * t))
    })
}

/// Opacity of the mail behind the form of message `number`, in [`SENT`].
pub fn sent_mail(number: usize, window: &mut Window, cx: &mut App) -> f32 {
    let t = since("sent-mail", number, SENT, Easing::Linear, window, cx);
    EASE.sample((t * SENT.as_secs_f32() - SENT_WAIT.as_secs_f32()) / SENT_FORM.as_secs_f32())
}

/// Where a row of the mail list is drawn, beside its place: px to the right and
/// down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
}

impl Place {
    pub const REST: Self = Self { x: 0., y: 0., opacity: 1. };
    /// A row that comes back into the list starts here.
    pub const NEW: Self = Self { x: -20., y: 0., opacity: 0. };
}

/// How far a motion of this `length` is, 0 to 1.
fn eased(since: Duration, length: Duration) -> f32 {
    EASE.sample((since.as_secs_f32() / length.as_secs_f32()).min(1.))
}

/// A row that left the list this long ago, from where it was. `None`: it is out.
pub fn row_leaves(from: Place, since: Duration) -> Option<Place> {
    let t = eased(since, ROW_OUT);
    let place = Place { x: from.x - 36. * t, opacity: from.opacity * (1. - t), ..from };
    (since < ROW_OUT).then_some(place)
}

/// A row on its way to its place, from where it was this long ago.
pub fn row_settles(from: Place, since: Duration) -> Place {
    let (back, moved) = (eased(since, ROW_BACK), eased(since, ROW_MOVE));
    Place {
        x: from.x * (1. - back),
        y: from.y * (1. - moved),
        opacity: from.opacity + (1. - from.opacity) * back,
    }
}

/// Runs for as long as `element` is on screen; `draw` gets the seconds for
/// [`wave`].
pub fn flow<E: IntoElement + 'static>(
    element: E,
    draw: impl Fn(E, f32) -> E + 'static,
) -> AnimationElement<E> {
    let animation = Animation::new(WAVE_LOOP).repeat();
    element.with_animation("flow", animation, move |e, t| draw(e, t * WAVE_LOOP.as_secs_f32()))
}

/// The sync wave of Material 3 Expressive, in one frame.
#[derive(Debug, PartialEq)]
pub struct Wave {
    /// Parts of the line that are a wave: from and to, 0 to 1.
    pub pieces: Vec<(f32, f32)>,
    /// Of its full height, 0 to 1.
    pub height: f32,
    /// How far it flowed, in wavelengths.
    pub phase: f32,
}

/// The wave of a job that is done to `part`; without one it only runs. Without
/// motion it stands still.
pub fn wave(part: Option<f32>, seconds: f32, window: &mut Window, cx: &mut App) -> Wave {
    let pieces = match part {
        Some(part) => vec![(0., follow("wave-part", part, WAVE, window, cx))],
        None if cx.reduce_motion() => vec![(0., 1.)],
        None => wave_pieces(seconds),
    };
    let flat = part.is_some() && !(0.1..0.95).contains(&pieces[0].1);
    let (height, easing) = if flat { (0., ACCELERATE) } else { (1., STANDARD) };
    let height = transition("wave-height", height, Transition::new(WAVE).easing(easing), window, cx);
    Wave { pieces, height, phase: seconds.fract() }
}

/// Where the pieces of a wave without a percentage are, from left to right.
fn wave_pieces(seconds: f32) -> Vec<(f32, f32)> {
    let ms = seconds * 1000. % WAVE_ROUND;
    let pieces = WAVE_PIECES.map(|ends| {
        let [tail, head] = ends.map(|(delay, time)| ACCELERATE.sample((ms - delay) / time));
        (tail, head)
    });
    // The second one starts behind the first.
    pieces.into_iter().rev().filter(|(tail, head)| head > tail).collect()
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    // No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
    use gpui_kit::{div, Context, ParentElement, Render, TestAppContext, VisualTestContext};

    use super::{
        along, enter, follow, wave_pieces, AnimationExt, Calm, Duration, Easing, IntoElement, Window,
    };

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

    #[test]
    fn stops_are_joined_by_straight_lines() {
        let stops = [(0., 8.), (0.5, -2.), (1., 0.)];
        let at = [0., 0.25, 0.5, 0.75, 1.].map(|t| along(&stops, t));
        assert_eq!(at, [8., 3., -2., -1., 0.]);
    }

    #[test]
    fn the_empty_inbox_ends_at_rest() {
        let rest = Calm { waves: [(0., 0.); 2], down: 0., turn: 0., words: 1. };
        assert_eq!(Calm::at(1.), rest);
        let start = Calm { waves: [(-90., 0.09), (80., 0.12)], down: -16., turn: -9., words: 0. };
        assert_eq!(Calm::at(0.), start);
    }

    #[test]
    fn two_pieces_run_through_the_wave() {
        // Each round starts with none, and the next round is the same.
        assert_eq!((wave_pieces(0.), wave_pieces(1.75)), (vec![], vec![]));
        let mut most = 0;
        for ms in 0..1750 {
            let pieces = wave_pieces(ms as f32 / 1000.);
            most = most.max(pieces.len());
            let ends: Vec<f32> = pieces.iter().flat_map(|(a, b)| [*a, *b]).collect();
            assert!(ends.is_sorted() && ends.iter().all(|x| (0. ..=1.).contains(x)), "{ms}: {ends:?}");
        }
        assert_eq!(most, 2);
    }
}
