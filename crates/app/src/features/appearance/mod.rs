//! The Appearance overlay (`Overlay::Appearance`): System / Light / Dark, one
//! colour choice per mode (preset colours, a built-in theme or the custom
//! accent), the accent itself (12 swatches, a hue slider, two switches, a
//! contrast readout), and on the Fonts tab the fonts and their switches.
//!
//! Every change applies at once: a pick for the other mode shows that mode.
//! Nothing is saved until Done. Esc or Cancel puts back what was there when it
//! opened. No dimmed backdrop: the panel sits at the right so the app shows
//! each change.

use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{prelude::FluentBuilder, *};

use crate::{
    actions::OpenThread,
    fonts::{FontInfo, Fonts, CODE_FONTS, UI_FONTS},
    settings::{ColorChoice, Settings, ThemePref, TEXT_SIZES},
    state::{AppState, Overlay},
    theme::{
        self, colors,
        derive::{self, Accent, Chroma, SWATCHES},
        Colors, Palette, ThemeId,
    },
    ui,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Colours,
    Fonts,
}

pub struct Appearance {
    state: Entity<AppState>,
    /// Settings when it opened; Cancel puts them back.
    original: Settings,
    draft: Settings,
    /// The mode on screen; the accent's controls change it.
    editing_dark: bool,
    tab: Tab,
    /// The overlay this view belongs to.
    overlay: Overlay,
    hue: Entity<SliderState>,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl Appearance {
    pub fn new(
        state: Entity<AppState>,
        fonts_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = state.read(cx).settings.clone();
        let hue = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(359.)
                .step(1.)
                .default_value(f32::from(original.accent.hue))
        });
        let sub = cx.subscribe_in(&hue, window, |this, _, ev: &SliderEvent, window, cx| {
            if let SliderEvent::Change(v) = ev {
                let hue = (v.start().round() as u16).min(359);
                this.edit_accent(|a| a.hue = hue, window, cx);
            }
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            editing_dark: theme::is_dark(original.theme, window.appearance()),
            state,
            draft: original.clone(),
            original,
            tab: if fonts_tab { Tab::Fonts } else { Tab::Colours },
            overlay: Overlay::Appearance { fonts: fonts_tab },
            hue,
            focus,
            _subscription: sub,
        }
    }

    pub fn overlay(&self) -> Overlay {
        self.overlay.clone()
    }

    /// Show the draft in the edited mode; the state holds it unsaved.
    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        theme::apply_mode(&self.draft, self.editing_dark, window, cx);
        let draft = self.draft.clone();
        self.state
            .update(cx, |s, cx| s.set_settings(draft, false, cx));
        window.refresh();
        cx.notify();
    }

    fn edit(&mut self, f: impl FnOnce(&mut Settings), window: &mut Window, cx: &mut Context<Self>) {
        f(&mut self.draft);
        self.preview(window, cx);
    }

    fn set_mode(&mut self, pref: ThemePref, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_dark = theme::is_dark(pref, window.appearance());
        self.edit(|s| s.theme = pref, window, cx);
    }

    fn choice(&self, dark: bool) -> ColorChoice {
        if dark {
            self.draft.colors_dark
        } else {
            self.draft.colors_light
        }
    }

    /// The colours of one mode; the app shows it.
    fn pick(&mut self, dark: bool, choice: ColorChoice, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_dark = dark;
        self.edit(
            |s| match dark {
                true => s.colors_dark = choice,
                false => s.colors_light = choice,
            },
            window,
            cx,
        );
    }

    /// Change the accent; the mode on screen switches to it too.
    fn edit_accent(&mut self, f: impl FnOnce(&mut Accent), window: &mut Window, cx: &mut Context<Self>) {
        f(&mut self.draft.accent);
        self.pick(self.editing_dark, ColorChoice::Accent, window, cx);
    }

    fn close(&self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |s, cx| s.close_overlay(&self.overlay, cx));
    }

    /// Put back the settings from when it opened.
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        theme::apply(&self.original, window, cx);
        let original = self.original.clone();
        self.state
            .update(cx, |s, cx| s.set_settings(original, false, cx));
        window.refresh();
        self.close(cx);
    }

    /// Keep and save the draft; show the saved mode.
    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        theme::apply(&self.draft, window, cx);
        let draft = self.draft.clone();
        self.state.update(cx, |s, cx| s.set_settings(draft, true, cx));
        window.refresh();
        self.close(cx);
    }

    /// A choice for one mode: a small picture of the app in `p`, then its name.
    fn card(
        &self,
        dark: bool,
        ix: usize,
        title: SharedString,
        p: &Palette,
        choice: ColorChoice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let on = self.choice(dark) == choice;
        let id = if dark { "appearance-dark" } else { "appearance-light" };
        // A bare cell around the card, as for the font chips.
        let card = div()
            .id((id, ix))
            .debug_selector(move || format!("{id}-{ix}"))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.))
            .cursor_pointer()
            .text_size(ui::rem(ui::TEXT_SM))
            .map(|d| match on {
                true => d.text_color(c.fg).font_weight(FontWeight::SEMIBOLD),
                false => d.text_color(c.muted_fg).hover(|s| s.text_color(c.fg)),
            })
            .on_click(cx.listener(move |this, _, window, cx| this.pick(dark, choice, window, cx)))
            .child(
                div()
                    .relative()
                    .child(picture(&Colors::new(p, dark), c.line))
                    .when(on, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset(px(-4.))
                                .rounded(px(PICTURE_RADIUS + 4.))
                                .border_2()
                                .border_color(c.accent),
                        )
                    }),
            )
            .child(div().truncate().child(title));
        div().flex_1().min_w_0().child(card).into_any_element()
    }

    fn colours_tab(&self, cx: &mut Context<Self>) -> Div {
        let c = *colors(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(ui::section("In dark mode", &c).child(grid(self.theme_cards(true, cx), 4)))
            .child(ui::section("In light mode", &c).child(grid(self.theme_cards(false, cx), 4)))
            .child(
                ui::section("Custom accent", &c)
                    .child(self.swatches(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(format!("Any colour (hue {}°)", self.draft.accent.hue))
                            .child(Slider::new(&self.hue).accessibility_label("Accent hue")),
                    )
                    .child(self.accent_switches(cx)),
            )
    }

    /// The layout's own colours, the built-in themes and the custom accent, for
    /// one mode.
    fn theme_cards(&self, dark: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let spec = self.draft.preset.spec();
        let preset = if dark { spec.dark } else { spec.light };
        let name = format!("{} colours", self.draft.preset.name());
        let mut cards = vec![self.card(dark, 0, name.into(), &preset, ColorChoice::Preset, cx)];
        for id in ThemeId::ALL.into_iter().filter(|t| t.is_dark() == dark) {
            let choice = ColorChoice::Theme { name: id };
            cards.push(self.card(dark, cards.len(), id.title().into(), &id.palette(), choice, cx));
        }
        let accent = derive::derive(self.draft.accent, dark);
        let choice = ColorChoice::Accent;
        cards.push(self.card(dark, cards.len(), "Custom accent".into(), &accent, choice, cx));
        cards
    }

    fn swatches(&self, cx: &mut Context<Self>) -> Div {
        let c = *colors(cx);
        let accent = self.draft.accent;
        let accent_on = self.choice(self.editing_dark) == ColorChoice::Accent;
        div()
            .flex()
            .gap(px(6.))
            .children(SWATCHES.iter().enumerate().map(|(ix, &(name, hue))| {
                let on = accent_on && accent.hue == hue;
                div()
                    .id(("appearance-swatch", ix))
                    .flex_1()
                    .h(ui::rem(26.))
                    .rounded(px(ui::RADIUS))
                    .bg(rgb(derive::swatch(hue)))
                    .border_2()
                    .border_color(if on { c.fg } else { c.fg.opacity(0.) })
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.hue
                            .update(cx, |s, cx| s.set_value(f32::from(hue), window, cx));
                        this.edit_accent(|a| a.hue = hue, window, cx);
                    }))
            }))
    }

    fn accent_switches(&self, cx: &mut Context<Self>) -> Div {
        let accent = self.draft.accent;
        div()
            .flex()
            .gap(px(24.))
            .child(
                Switch::new("appearance-muted")
                    .checked(accent.chroma == Chroma::Muted)
                    .label("Muted colours")
                    .on_click(cx.listener(|this, on: &bool, w, cx| {
                        let chroma = if *on { Chroma::Muted } else { Chroma::Normal };
                        this.edit_accent(|a| a.chroma = chroma, w, cx)
                    })),
            )
            .child(
                Switch::new("appearance-tint")
                    .checked(accent.tint)
                    .label("Tint backgrounds")
                    .on_click(cx.listener(|this, on: &bool, w, cx| {
                        let on = *on;
                        this.edit_accent(|a| a.tint = on, w, cx)
                    })),
            )
    }

    /// Contrast of the text, the muted text and the accent on screen.
    fn readout(&self) -> String {
        let p = theme::palette(&self.draft, self.editing_dark);
        let ratio = |a: u32| format!("{:.1}:1", theme::contrast(a, p.bg));
        format!(
            "Text {} · muted text {} · accent {}",
            ratio(p.fg),
            ratio(p.muted_fg),
            ratio(p.accent)
        )
    }

    fn fonts_tab(&self, cx: &mut Context<Self>) -> Div {
        // Each chip draws in its own font: register them all (once).
        crate::fonts::register_all(cx);
        let c = *colors(cx);
        let f = Fonts::from_settings(&self.draft);
        let size = self.draft.text_size;
        let text_size = segments(
            TEXT_SIZES.map(|n| (SharedString::from(format!("{n} %")), n == size)),
            "appearance-text-size",
            &c,
            cx,
            |this, ix, w, cx| this.edit(|s| s.text_size = TEXT_SIZES[ix], w, cx),
        );
        let ui_chips = Self::font_chips("appearance-ui-font", &UI_FONTS, f.ui, |s, id| {
            s.ui_font = id.to_owned()
        }, cx);
        let code_chips = Self::font_chips("appearance-code-font", &CODE_FONTS, f.mono, |s, id| {
            s.mono_font = id.to_owned()
        }, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(ui::section("Text size", &c).child(text_size))
            .child(ui::section("Interface font", &c).child(ui_chips))
            .child(ui::section("Code font", &c).child(code_chips))
            .child(self.font_switches(&f, cx))
            .child(ui::section("Sample", &c).child(sample(&f, &c)))
    }

    /// A chip per font of `list`, in that font; `set` writes the pick.
    fn font_chips(
        id: &'static str,
        list: &'static [FontInfo],
        chosen: &'static FontInfo,
        set: fn(&mut Settings, &'static str),
        cx: &mut Context<Self>,
    ) -> Div {
        let c = *colors(cx);
        let chips = list.iter().enumerate().map(|(ix, font)| {
            // Not by address: a `const` list can have more than one.
            let on = font.id == chosen.id;
            // A bare cell, like `grid`'s fillers: padding inside it
            // would widen the cell in a short last row.
            let chip = div()
                .id((id, ix))
                .w_full()
                .h(ui::rem(30.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(ui::RADIUS))
                .border_1()
                .border_color(if on { c.accent } else { c.line })
                .when(on, |d| d.bg(c.selection))
                .when(!on, |d| d.hover(|s| s.bg(c.hover)))
                .cursor_pointer()
                .font_family(font.family)
                .on_click(cx.listener(move |this, _, w, cx| this.edit(|s| set(s, font.id), w, cx)))
                .child(div().min_w_0().truncate().child(font.title));
            div().flex_1().min_w_0().child(chip).into_any_element()
        });
        grid(chips.collect(), 3)
    }

    fn font_switches(&self, f: &Fonts, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                Switch::new("appearance-plain-mono")
                    .checked(self.draft.plain_text_mono)
                    .label("Show plain-text mail in the code font")
                    .on_click(cx.listener(|this, on: &bool, w, cx| {
                        let on = *on;
                        this.edit(|s| s.plain_text_mono = on, w, cx)
                    })),
            )
            .when(f.can_mask(), |d| {
                d.child(
                    Switch::new("appearance-mask")
                        .checked(f.mask_secrets)
                        .label("Hide secrets in code")
                        .on_click(cx.listener(|this, on: &bool, w, cx| {
                            let on = *on;
                            this.edit(|s| s.mask_secrets = on, w, cx)
                        })),
                )
            })
    }

    /// The title, the mode and the tabs.
    fn head(&self, cx: &mut Context<Self>) -> Div {
        let c = *colors(cx);
        let (tab, pref) = (self.tab, self.draft.theme);
        let modes = segments(
            [
                ("System", pref == ThemePref::System),
                ("Light", pref == ThemePref::Light),
                ("Dark", pref == ThemePref::Dark),
            ],
            "appearance-mode",
            &c,
            cx,
            |this, ix, w, cx| {
                let pref = [ThemePref::System, ThemePref::Light, ThemePref::Dark][ix];
                this.set_mode(pref, w, cx)
            },
        );
        let tabs = segments(
            [("Colours", tab == Tab::Colours), ("Fonts", tab == Tab::Fonts)],
            "appearance-tab",
            &c,
            cx,
            |this, ix, _, cx| {
                this.tab = if ix == 0 { Tab::Colours } else { Tab::Fonts };
                cx.notify();
            },
        );
        div()
            .px(px(ui::PANEL_PAD))
            .pt(px(18.))
            .pb(px(14.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::panel_title("Appearance"))
                    .child(modes.w(ui::rem(210.))),
            )
            .child(tabs)
    }

    /// `note`, Cancel and Done.
    fn foot(note: String, cx: &mut Context<Self>) -> Div {
        let c = *colors(cx);
        ui::panel_foot()
            .child(
                div()
                    .id("appearance-note")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui::rem(ui::TEXT_SM))
                    .text_color(c.muted_fg)
                    .child(note),
            )
            .child(
                ui::button("appearance-cancel", "Cancel", false, &c)
                    .on_click(cx.listener(|this, _, w, cx| this.cancel(w, cx))),
            )
            .child(
                ui::button("appearance-done", "Done", true, &c)
                    .on_click(cx.listener(|this, _, w, cx| this.done(w, cx))),
            )
    }
}

/// Corners of a [`picture`], in px.
const PICTURE_RADIUS: f32 = 9.;

/// A small picture of the app in the colours `k`: the navigation, three rows
/// (the second one is open) and the mail on its sheet. `edge` is drawn around it.
fn picture(k: &Colors, edge: Hsla) -> Div {
    let part = |x: f32, y: f32, h: f32, colour: Hsla| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .h(px(h))
            .rounded(px(2.))
            .bg(colour)
    };
    let nav = k.muted_fg.opacity(0.7);
    // High contrast shows its sheet with a line.
    let line = |d: Div| d.when(k.sheet_is_window(), |d| d.border_1().border_color(k.line));
    div()
        .relative()
        .h(px(60.))
        .overflow_hidden()
        .rounded(px(PICTURE_RADIUS))
        .border_1()
        .border_color(edge)
        .bg(k.window)
        .child(part(7., 8., 8., k.accent).w(px(26.)).rounded(px(3.)))
        .child(part(7., 22., 3., nav).w(px(20.)))
        .child(part(7., 30., 3., nav).w(px(16.)))
        .child(line(part(40., 20., 16., k.sheet).w(px(40.)).rounded(px(0.)).rounded_l(px(4.))))
        .child(line(part(76., 6., 46., k.sheet).right(px(6.)).rounded(px(5.))))
        .child(part(45., 11., 3., k.muted_fg).w(px(22.)))
        .child(part(45., 26., 3., k.fg).w(px(26.)))
        .child(part(45., 43., 3., k.muted_fg).w(px(20.)))
        .child(part(84., 14., 5., k.fg).w(px(30.)))
        .child(part(84., 26., 3., k.muted_fg).right(px(14.)))
        .child(part(84., 33., 3., k.muted_fg).right(px(22.)))
}

/// `items` in rows of `n`, padded so every cell has the same width.
fn grid(mut items: Vec<AnyElement>, n: usize) -> Div {
    while !items.len().is_multiple_of(n) {
        items.push(div().flex_1().min_w_0().into_any_element());
    }
    let mut rows = div().flex().flex_col().gap(px(10.));
    let mut items = items.into_iter();
    loop {
        let row: Vec<AnyElement> = items.by_ref().take(n).collect();
        if row.is_empty() {
            break rows;
        }
        rows = rows.child(div().flex().gap(px(12.)).children(row));
    }
}

/// A segmented control; `on_pick` gets the index.
fn segments<const N: usize>(
    items: [(impl Into<SharedString>, bool); N],
    id: &'static str,
    c: &Colors,
    cx: &mut Context<Appearance>,
    on_pick: fn(&mut Appearance, usize, &mut Window, &mut Context<Appearance>),
) -> Div {
    div()
        .flex()
        .p(px(3.))
        .rounded(px(ui::RADIUS + 3.))
        .bg(c.window)
        .when(c.sheet_is_window(), |d| d.border_1().border_color(c.line))
        .children(items.into_iter().enumerate().map(|(ix, (label, on))| {
            div()
                .id((id, ix))
                .debug_selector(move || format!("{id}-{ix}"))
                .flex_1()
                .h(ui::rem(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(ui::RADIUS))
                .text_size(ui::rem(ui::TEXT_SM))
                .cursor_pointer()
                .map(|d| match on {
                    true => d.bg(c.lightest).shadow_sm().font_weight(FontWeight::SEMIBOLD),
                    false => d.text_color(c.muted_fg).hover(|s| s.text_color(c.fg)),
                })
                .on_click(cx.listener(move |this, _, w, cx| on_pick(this, ix, w, cx)))
                .child(label.into())
        }))
}

/// A list row, a subject line and a plain-text line in the chosen fonts.
fn sample(f: &Fonts, c: &Colors) -> impl IntoElement {
    let token = "export ANTHROPIC_API_KEY=sk-ant-api03-x7Kq2mN9pR4tW8vY3zB6cD1fH5jL0sA2";
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(10.))
        .rounded(px(ui::RADIUS_LG))
        .bg(c.window)
        .when(c.sheet_is_window(), |d| d.border_1().border_color(c.line))
        .child(
            div()
                .h(ui::rem(56.))
                .px(px(12.))
                .flex()
                .gap(px(10.))
                .items_center()
                .rounded(px(ui::RADIUS))
                .bg(c.sheet)
                .child(ui::dot(Some(c.accent), 8.))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.fg)
                                .truncate()
                                .child("Anna Weber"),
                        )
                        .child(
                            div()
                                .text_size(ui::rem(ui::TEXT_SM))
                                .text_color(c.muted_fg)
                                .truncate()
                                .child("Re: Werkstudent interview on Thursday · room 2.14"),
                        ),
                ),
        )
        .child(
            div()
                .text_size(ui::rem(ui::TEXT_XL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.fg)
                .child("Your order #40412 has shipped"),
        )
        .child(
            div()
                .px(px(8.))
                .py(px(6.))
                .rounded(px(ui::RADIUS))
                .bg(c.sheet)
                .font_family(f.code().family)
                .text_size(ui::rem(ui::TEXT_SM))
                .text_color(c.fg)
                .whitespace_nowrap()
                .overflow_hidden()
                .child(token),
        )
}

impl Render for Appearance {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *colors(cx);
        let (body, note) = match self.tab {
            Tab::Colours => (self.colours_tab(cx), self.readout()),
            Tab::Fonts => (
                self.fonts_tab(cx),
                "Fonts: SIL Open Font License 1.1".to_owned(),
            ),
        };
        let panel = ui::panel("appearance", &c)
            .key_context("TidemailAppearance")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenThread, w, cx| this.done(w, cx)))
            .w(ui::rem(592.))
            .max_w_full()
            .child(self.head(cx))
            .child(
                div()
                    .id("appearance-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(ui::PANEL_PAD))
                    // Room for the frame around the pictures of the first row.
                    .pt(px(4.))
                    .child(body),
            )
            .child(Self::foot(note, cx));
        ui::side_layer("appearance-layer", panel)
    }
}
