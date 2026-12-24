//! Ctrl+K palette, label / move / go pickers and toasts. Keys live in
//! `crate::actions`; overlays use `AppState::push_overlay`. The four pickers
//! share one list widget ([`Picker`]): filter input, up/down/enter, mouse.

mod filter;
pub mod toast;

use std::{collections::HashSet, rc::Rc};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{own_domain, project_key, ActionKind, InboxGroup, ThreadSender};

use crate::{
    actions::{self, *},
    features::shell::nav,
    format,
    preset::Preset,
    settings::{ThemePref, PREFETCH_CHOICES},
    state::{rule_who, AppState, Nav, Overlay, RuleInfo},
    theme::colors,
    ui,
};

type Run = Rc<dyn Fn(&mut Window, &mut App)>;
/// An entry made from the typed text ("Create label …"), after the matches.
type Typed = Rc<dyn Fn(&str) -> Option<Item>>;

/// Space above a picker.
const TOP: f32 = 72.;
const ROW_HEIGHT: f32 = 32.;
/// Rows shown before the list scrolls; the half row shows there is more.
const VISIBLE_ROWS: f32 = 10.5;

/// One row of a picker.
pub struct Item {
    label: SharedString,
    /// Muted text at the right, also searched.
    detail: Option<SharedString>,
    keys: Vec<&'static str>,
    /// Current value (theme, layout, label already on the thread).
    checked: bool,
    dot: Option<Hsla>,
    run: Run,
}

impl Item {
    fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            detail: None,
            keys: Vec::new(),
            checked: false,
            dot: None,
            run: Rc::new(run),
        }
    }

    fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    fn dot(mut self, color: Option<Hsla>) -> Self {
        self.dot = color;
        self
    }

    fn detail(mut self, text: impl Into<SharedString>) -> Self {
        self.detail = Some(text.into());
        self
    }

    fn keys(mut self, keys: Vec<&'static str>) -> Self {
        self.keys = keys;
        self
    }
}

pub struct Picker {
    state: Entity<AppState>,
    overlay: Overlay,
    input: Entity<InputState>,
    /// What the choices do, under them.
    note: Option<&'static str>,
    items: Vec<Item>,
    /// Indices into `items` that match the filter, best first.
    filtered: Vec<usize>,
    /// Index into `filtered`.
    selected: usize,
    scroll: ScrollHandle,
    typed: Option<Typed>,
    /// The last entry of `items` came from `typed`.
    typed_on: bool,
    _subscription: Subscription,
}

impl Picker {
    fn new(
        overlay: Overlay,
        placeholder: SharedString,
        note: Option<&'static str>,
        items: Vec<Item>,
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |i, cx| i.focus(window, cx));
        let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(cx);
            }
        });
        let mut picker = Self {
            state,
            overlay,
            input,
            note,
            items,
            filtered: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            typed: None,
            typed_on: false,
            _subscription: sub,
        };
        picker.refilter(cx);
        picker
    }

    /// Replace the entries (the label picker learns the thread's labels late).
    fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.items = items;
        self.typed_on = false;
        self.refilter(cx);
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        if self.typed_on {
            self.items.pop();
            self.typed_on = false;
        }
        let query = self.input.read(cx).value();
        let haystacks: Vec<String> = self
            .items
            .iter()
            .map(|i| format!("{} {}", i.label, i.detail.as_deref().unwrap_or("")))
            .collect();
        self.filtered = filter::rank(&query, haystacks.iter().map(String::as_str));
        if let Some(item) = self.typed.as_ref().and_then(|typed| typed(query.trim())) {
            self.filtered.push(self.items.len());
            self.items.push(item);
            self.typed_on = true;
        }
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn close(&self, cx: &mut Context<Self>) {
        let overlay = self.overlay.clone();
        self.state.update(cx, |s, cx| s.close_overlay(&overlay, cx));
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let last = self.filtered.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    /// Close, then run the entry (so focus is back on the shell first).
    fn run(&mut self, filtered_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&i) = self.filtered.get(filtered_ix) else {
            return;
        };
        let run = self.items[i].run.clone();
        self.close(cx);
        run(window, cx);
    }

    fn render_item(&self, ix: usize, item: &Item, cx: &Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .id(("pick", ix as u64))
            .h(ui::rem(ROW_HEIGHT))
            .flex_none()
            .mx_1()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(ui::RADIUS))
            .cursor_pointer()
            .when(ix == self.selected, |d| d.bg(c.selection))
            .hover(|d| d.bg(c.hover))
            .child(div().size(ui::rem(14.)).flex_none().when(item.checked, |d| {
                d.child(ui::icon("icons/tide-check.svg", 14., c.accent))
            }))
            .when_some(item.dot, |d, color| d.child(ui::dot(Some(color), 8.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(item.label.clone()),
            )
            .when_some(item.detail.clone(), |d, text| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(ui::rem(ui::TEXT_XS))
                        .text_color(c.muted_fg)
                        .child(text),
                )
            })
            .when(!item.keys.is_empty(), |d| {
                d.child(ui::key_hint(&item.keys, "", cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.run(ix, window, cx)))
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let rem = window.rem_size();
        // Large text in a low window: keep room for the input and the note.
        let list_max = ui::rem(ROW_HEIGHT * VISIBLE_ROWS + 8.)
            .to_pixels(rem)
            .min(window.viewport_size().height - px(TOP) - ui::rem(100.).to_pixels(rem));
        let rows: Vec<_> = self
            .filtered
            .iter()
            .enumerate()
            .map(|(ix, &i)| self.render_item(ix, &self.items[i], cx))
            .collect();
        let panel = div()
            .id("picker")
            .w(ui::rem(560.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(ui::RADIUS_LG))
            .border_1()
            .border_color(c.border)
            .bg(c.bg)
            .shadow_lg()
            .text_color(c.fg)
            // Clicks inside must not reach the backdrop, which closes.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(c.border)
                    .child(Input::new(&self.input).appearance(false).prefix(ui::icon(
                        "icons/tide-search.svg",
                        14.,
                        c.muted_fg,
                    ))),
            )
            .child(
                div()
                    .id("picker-items")
                    // The list itself is capped: a `max_h` on the panel did not
                    // limit it, and the last row drew past the panel's edge.
                    .max_h(list_max)
                    .py_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .when(self.filtered.is_empty() && self.typed.is_none(), |d| {
                        d.child(
                            div()
                                .px_4()
                                .py_3()
                                .text_color(c.muted_fg)
                                .child("No matches"),
                        )
                    }),
            )
            .when_some(self.note, |d, note| {
                d.child(
                    div()
                        .px_4()
                        .py_2()
                        .border_t_1()
                        .border_color(c.border)
                        .text_size(ui::rem(ui::TEXT_SM))
                        .text_color(c.muted_fg)
                        .child(note),
                )
            });
        deferred(
            div()
                .id("picker-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                // Not stretched: the panel is as tall as its items.
                .items_start()
                .pt(px(TOP))
                .bg(black().opacity(0.25))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close(cx)),
                )
                .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(1, cx)))
                .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.move_selection(-1, cx)))
                .on_action(cx.listener(|this, _: &OpenThread, window, cx| {
                    this.run(this.selected, window, cx)
                }))
                .child(panel),
        )
    }
}

/// The action a `SHORTCUTS` entry runs, by its key text.
fn shortcut_action(keys: &str) -> Option<Box<dyn Action>> {
    Some(match keys {
        "j" => Box::new(SelectNext),
        "k" => Box::new(SelectPrev),
        "Enter" => Box::new(OpenThread),
        "e" => Box::new(Archive),
        "#" => Box::new(Trash),
        "s" => Box::new(ToggleStar),
        "u" => Box::new(ToggleRead),
        "Shift+U" => Box::new(MarkAllRead),
        "Shift+E" => Box::new(ArchiveAll),
        "l" => Box::new(PickLabel),
        "v" => Box::new(PickMove),
        "p" => Box::new(PickProject),
        "/" => Box::new(FocusSearch),
        "Ctrl+K" => Box::new(CommandPalette),
        "t" => Box::new(PickGroup),
        "g i" => Box::new(GoInbox),
        "g a" => Box::new(GoArchive),
        "1" => Box::new(GoMain),
        "2" => Box::new(GoUpdates),
        "3" => Box::new(GoBulk),
        "g p" => Box::new(GoProject),
        "g l" => Box::new(GoLabel),
        "c" => Box::new(ComposeNew),
        "r" => Box::new(Reply),
        "a" => Box::new(ReplyAll),
        "f" => Box::new(Forward),
        "Ctrl+Shift+D" => Box::new(DiscardDraft),
        "F7" => Box::new(NextMisspelling),
        "Ctrl+Shift+A" => Box::new(AttachFile),
        "Ctrl+B" => Box::new(FormatBold),
        "Ctrl+I" => Box::new(FormatItalic),
        "Esc" => Box::new(CloseReader),
        "Ctrl+Z" => Box::new(Undo),
        "F5" => Box::new(SyncNow),
        "Ctrl+=" => Box::new(TextLarger),
        "Ctrl+-" => Box::new(TextSmaller),
        "Ctrl+0" => Box::new(TextReset),
        _ => return None,
    })
}

fn palette_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let settings = &state.read(cx).settings;
    let in_archive = state.read(cx).in_archive();
    let mut items: Vec<Item> = actions::SHORTCUTS
        .iter()
        .filter_map(|&(keys, text)| {
            let action = shortcut_action(keys)?;
            let text = if keys == "e" && in_archive { "Move to Inbox" } else { text };
            Some(
                Item::new(text, move |window, cx| {
                    window.dispatch_action(action.boxed_clone(), cx)
                })
                .keys(keys.split(['+', ' ']).collect()),
            )
        })
        .collect();
    for (text, run) in nav_commands(state, cx) {
        items.push(Item { run, ..Item::new(text, |_, _| {}) });
    }
    if let Some(thread_id) = state.read(cx).selected {
        let state = state.clone();
        items.push(Item::new("Project rules for this sender…", move |_, cx| {
            state.update(cx, |s, cx| s.pick_rule(thread_id, cx))
        }));
    }
    // Ended projects leave the sidebar and pickers; Ctrl+K opens them again.
    let st = state.read(cx);
    for p in st.projects().into_iter().filter(|p| p.ended) {
        let state = state.clone();
        let target = nav::nav(&p.key, None, p.name.clone());
        let active = st.nav.view.label_key == p.key;
        items.push(
            Item::new(format!("Project: {}", p.name), move |_, cx| {
                let target = target.clone();
                state.update(cx, |s, cx| s.navigate(target, cx))
            })
            .detail("Ended")
            .checked(active),
        );
    }
    for (pref, name) in [
        (ThemePref::System, "System"),
        (ThemePref::Light, "Light"),
        (ThemePref::Dark, "Dark"),
    ] {
        let state = state.clone();
        items.push(
            Item::new(format!("Theme: {name}"), move |window, cx| {
                state.update(cx, |s, cx| s.set_theme(pref, window, cx))
            })
            .checked(settings.theme == pref),
        );
    }
    for (label, fonts) in [
        ("Theme…", false),
        ("Accent colour…", false),
        ("Fonts…", true),
    ] {
        let state = state.clone();
        items.push(Item::new(label, move |_, cx| {
            state.update(cx, |s, cx| s.push_overlay(Overlay::Appearance { fonts }, cx))
        }));
    }
    {
        let state = state.clone();
        let accounts = state.clone();
        items.push(Item::new("Accounts and sync…", move |_, cx| {
            accounts.update(cx, |s, cx| s.push_overlay(Overlay::Accounts, cx))
        }));
        let details = state.clone();
        items.push(Item::new("Sync details…", move |_, cx| {
            details.update(cx, |s, cx| s.push_overlay(Overlay::SyncDetails, cx))
        }));
        let signatures = state.clone();
        items.push(Item::new("Signatures…", move |_, cx| {
            signatures.update(cx, |s, cx| s.push_overlay(Overlay::Accounts, cx))
        }));
        let spell = state.clone();
        items.push(Item::new("Spell check language…", move |_, cx| {
            spell.update(cx, |s, cx| s.push_overlay(Overlay::SpellLanguagePicker, cx))
        }));
        items.push(Item::new("Add account…", move |_, cx| {
            state.update(cx, |s, cx| s.add_account(cx))
        }));
    }
    let st = state.read(cx);
    for a in &st.accounts {
        let (id, email) = (a.id, a.email.clone());
        let dot = Some(format::parse_color(&a.color));
        // A refused token offers both: sign in again, or sign out.
        if st.needs_sign_in(a) {
            let state = state.clone();
            items.push(
                Item::new(format!("Sign in: {}", a.email), move |_, cx| {
                    state.update(cx, |s, cx| s.add_account(cx))
                })
                .dot(dot),
            );
        }
        if !a.signed_out {
            let state = state.clone();
            items.push(
                Item::new(format!("Sign out: {}", a.email), move |_, cx| {
                    let email = email.clone();
                    state.update(cx, |s, cx| s.confirm_sign_out(id, email, cx))
                })
                .dot(dot),
            );
        }
    }
    {
        let (state, on) = (state.clone(), settings.notifications);
        items.push(
            Item::new("New mail notifications", move |_, cx| {
                state.update(cx, |s, cx| s.set_notifications(!on, cx))
            })
            .checked(on),
        );
    }
    for n in PREFETCH_CHOICES {
        let state = state.clone();
        items.push(
            Item::new(format!("Prefetch: {n}"), move |_, cx| {
                state.update(cx, |s, cx| s.set_prefetch(n, cx))
            })
            .checked(settings.prefetch == n),
        );
    }
    for (preset, name) in [
        (Preset::Tide, "Tide"),
        (Preset::Command, "Command"),
    ] {
        let state = state.clone();
        items.push(
            Item::new(format!("Layout: {name}"), move |window, cx| {
                state.update(cx, |s, cx| s.set_preset(preset, window, cx))
            })
            .checked(settings.preset == preset),
        );
    }
    items
}

/// Cancel first (the picker selects item 0, so a double Enter keeps the
/// account), then keep the mail, then delete it with what that deletes.
fn sign_out_items(
    state: &Entity<AppState>,
    account_id: i64,
    drafts: i64,
    unsent: i64,
    files: i64,
) -> Vec<Item> {
    let (keep, delete) = (state.clone(), state.clone());
    vec![
        Item::new("Cancel", |_, _| {}),
        Item::new("Sign out, keep the mail on this PC", move |_, cx| {
            keep.update(cx, |s, cx| s.sign_out(account_id, true, cx))
        }),
        Item::new(delete_label(drafts, unsent, files), move |_, cx| {
            delete.update(cx, |s, cx| s.sign_out(account_id, false, cx))
        }),
    ]
}

/// "Archive all": the old threads first, then all. A choice with none is left out.
fn archive_items(state: &Entity<AppState>, old: &[i64], all: &[i64]) -> Vec<Item> {
    [("Older than 30 days", old), ("All", all)]
        .into_iter()
        .filter(|(_, ids)| !ids.is_empty())
        .map(|(name, ids)| {
            let (state, ids, n) = (state.clone(), ids.to_vec(), threads(ids.len()));
            Item::new(format!("{name} · {n}"), move |_, cx| {
                let text = format!("Archived {n}").into();
                state.update(cx, |s, cx| s.archive_all(ids.clone(), text, cx))
            })
        })
        .collect()
}

/// "1 thread", "4,980 threads".
pub(crate) fn threads(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    format!("{out} thread{}", if n == 1 { "" } else { "s" })
}

/// "Sign out and delete the mail on this PC", with the drafts, unsent
/// messages and downloaded attachments that go with it.
fn delete_label(drafts: i64, unsent: i64, files: i64) -> String {
    let plural = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let losses: Vec<String> = [
        (drafts, "draft", "drafts"),
        (unsent, "unsent message", "unsent messages"),
        (files, "downloaded attachment", "downloaded attachments"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| plural(n, one, many))
    .collect();
    match losses.as_slice() {
        [] => "Sign out and delete the mail on this PC".to_string(),
        [one] => format!("Sign out and delete the mail on this PC, with {one}"),
        [rest @ .., last] => format!(
            "Sign out and delete the mail on this PC, with {} and {last}",
            rest.join(", ")
        ),
    }
}

/// Installed spell check languages; the open compose's one is checked.
fn spell_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let current = state.read(cx).spell_language.clone();
    let installed = crate::spell::installed();
    if installed.is_empty() {
        return vec![Item::new("No spell check languages installed in Windows", |_, _| {})];
    }
    installed
        .iter()
        .map(|tag| {
            let (state, t) = (state.clone(), tag.clone());
            Item::new(crate::spell::display_name(tag), move |_, cx| {
                let t = t.clone();
                state.update(cx, |s, cx| s.set_spell_language(t, cx))
            })
            .detail(tag.clone())
            .checked(current.as_deref() == Some(tag.as_str()))
        })
        .collect()
}

/// User labels of the thread's account; those in `on` are on the thread now.
fn label_items(
    state: &Entity<AppState>,
    thread_id: i64,
    account_id: i64,
    on: &HashSet<String>,
    cx: &App,
) -> Vec<Item> {
    let s = state.read(cx);
    s.labels
        .iter()
        .filter(|l| !l.is_system && l.account_id == account_id && l.project_name().is_none())
        .map(|l| {
            let has = on.contains(&l.label_key);
            let (kind, text) = if has {
                (
                    ActionKind::RemoveLabel {
                        label_key: l.label_key.clone(),
                    },
                    format!("Removed label {}", l.name),
                )
            } else {
                (
                    ActionKind::AddLabel {
                        label_key: l.label_key.clone(),
                    },
                    format!("Added label {}", l.name),
                )
            };
            let state = state.clone();
            Item::new(l.name.clone(), move |_, cx| {
                state.update(cx, |s, cx| {
                    s.apply(kind.clone(), vec![thread_id], Some(text.clone().into()), cx)
                })
            })
            .checked(has)
            .dot(l.color.as_deref().map(format::parse_color))
        })
        .collect()
}

/// `Create label "<name>"` when no label of the account has the typed name;
/// it creates the label and puts the thread in it.
fn create_label_item(state: &Entity<AppState>, thread_id: i64, account_id: i64, cx: &App) -> Typed {
    let names = account_label_names(state, account_id, None, cx);
    let state = state.clone();
    Rc::new(move |typed: &str| {
        if typed.is_empty() || names.contains(&typed.to_lowercase()) {
            return None;
        }
        let (state, name) = (state.clone(), typed.to_owned());
        Some(Item::new(format!("Create label \"{typed}\""), move |_, cx| {
            let name = name.clone();
            state.update(cx, |s, cx| s.create_label(thread_id, account_id, name, cx))
        }))
    })
}

/// Lower-case names of the account's labels, but `except`'s.
fn account_label_names(state: &Entity<AppState>, account_id: i64, except: Option<&str>, cx: &App) -> Vec<String> {
    state
        .read(cx)
        .labels
        .iter()
        .filter(|l| l.account_id == account_id && Some(l.label_key.as_str()) != except)
        .map(|l| l.name.to_lowercase())
        .collect()
}

/// `Rename to "<name>"`; a name another label has is marked (the engine
/// refuses it).
fn rename_item(state: &Entity<AppState>, account_id: i64, label_key: &str, cx: &App) -> Typed {
    let names = account_label_names(state, account_id, Some(label_key), cx);
    let (state, key) = (state.clone(), label_key.to_owned());
    Rc::new(move |typed: &str| {
        if typed.is_empty() {
            return None;
        }
        let (state, key, name) = (state.clone(), key.clone(), typed.to_owned());
        let item = Item::new(format!("Rename to \"{typed}\""), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.rename_label(account_id, key, name, cx))
        });
        Some(if names.contains(&typed.to_lowercase()) {
            item.detail("A label has this name")
        } else {
            item
        })
    })
}

/// Cancel first (a double Enter keeps the label), then delete.
fn delete_label_items(state: &Entity<AppState>, account_id: i64, label_key: &str, name: &str, n: usize) -> Vec<Item> {
    let (state, key, name) = (state.clone(), label_key.to_owned(), name.to_owned());
    vec![
        Item::new("Cancel", |_, _| {}),
        Item::new(format!("Delete label {name} · {}", threads(n)), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.delete_label(account_id, key, name, cx))
        }),
    ]
}

/// Commands for the open user label or project (Ctrl+K and sidebar menu).
pub fn nav_commands(state: &Entity<AppState>, cx: &App) -> Vec<(String, Run)> {
    let mut out = project_commands(state, cx);
    if out.is_empty() {
        out = label_commands(state, cx);
    }
    out
}

/// Rename, hide or show, convert to project, delete: for the open regular
/// user label (Ctrl+K) and the sidebar's right-click menu.
pub fn label_commands(state: &Entity<AppState>, cx: &App) -> Vec<(String, Run)> {
    let s = state.read(cx);
    let key = &s.nav.view.label_key;
    let Some(l) = s
        .labels
        .iter()
        .find(|l| &l.label_key == key && !l.is_system && l.project_name().is_none())
    else {
        return Vec::new();
    };
    let (account_id, hidden) = (l.account_id, l.hidden);
    let mut out: Vec<(String, Run)> = Vec::new();
    let (st, k) = (state.clone(), l.label_key.clone());
    let name = l.name.clone();
    out.push((
        format!("Rename label {name}…"),
        Rc::new(move |_, cx| {
            let overlay = Overlay::LabelRename { account_id, label_key: k.clone(), name: name.clone() };
            st.update(cx, |s, cx| s.push_overlay(overlay, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), l.label_key.clone(), l.name.clone());
    out.push((
        if hidden {
            format!("Show label {name} in the sidebar")
        } else {
            format!("Hide label {name} from the sidebar")
        },
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.set_label_hidden(account_id, k, name, !hidden, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), l.label_key.clone(), l.name.clone());
    out.push((
        format!("Make {name} a project"),
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.make_label_project(account_id, k, name, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), l.label_key.clone(), l.name.clone());
    out.push((
        format!("Delete label {name}…"),
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.confirm_delete_label(account_id, k, name, cx))
        }),
    ));
    out
}

/// Rename, end or reopen, delete: for the open project (Ctrl+K) and the
/// sidebar's right-click menu.
pub fn project_commands(state: &Entity<AppState>, cx: &App) -> Vec<(String, Run)> {
    let Some(p) = state.read(cx).open_project() else {
        return Vec::new();
    };
    let mut out: Vec<(String, Run)> = Vec::new();
    let (st, k, name) = (state.clone(), p.key.clone(), p.name.clone());
    out.push((
        format!("Rename project {name}…"),
        Rc::new(move |_, cx| {
            let overlay = Overlay::ProjectRename {
                project_key: k.clone(),
                name: name.clone(),
            };
            st.update(cx, |s, cx| s.push_overlay(overlay, cx))
        }),
    ));
    let (st, k, name, ended) = (state.clone(), p.key.clone(), p.name.clone(), p.ended);
    out.push((
        if ended {
            format!("Reopen project {name}")
        } else {
            format!("End project {name}")
        },
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.set_project_ended(k, name, !ended, cx))
        }),
    ));
    let (st, k, name) = (state.clone(), p.key.clone(), p.name.clone());
    out.push((
        format!("Delete project {name}…"),
        Rc::new(move |_, cx| {
            let (k, name) = (k.clone(), name.clone());
            st.update(cx, |s, cx| s.confirm_delete_project(k, name, cx))
        }),
    ));
    out
}

/// Active projects (plus any project currently on the thread, so it can be
/// removed) for the `p` picker.
/// `suggested` (a project key, `rules::suggestion`) comes first, so `p`
/// `Enter` accepts it.
fn project_items(
    state: &Entity<AppState>,
    thread_id: i64,
    account_id: i64,
    on: &HashSet<String>,
    suggested: Option<&str>,
    cx: &App,
) -> Vec<Item> {
    let s = state.read(cx);
    let mut projects = s.projects();
    if let Some(i) = projects.iter().position(|p| Some(p.key.as_str()) == suggested) {
        let p = projects.remove(i);
        projects.insert(0, p);
    }
    projects
        .into_iter()
        .filter(|p| !p.ended || on.contains(&p.key))
        .map(|p| {
            let has = on.contains(&p.key);
            let state = state.clone();
            let name = p.name.clone();
            let remove_key = s
                .labels
                .iter()
                .find(|l| {
                    l.account_id == account_id
                        && l.project_key().as_deref() == Some(p.key.as_str())
                })
                .map(|l| l.label_key.clone());
            let item = Item::new(p.name.clone(), move |_, cx| {
                let name = name.clone();
                let remove_key = remove_key.clone();
                state.update(cx, |s, cx| {
                    if has {
                        match remove_key {
                            Some(label_key) => s.apply(
                                ActionKind::RemoveLabel { label_key },
                                vec![thread_id],
                                Some(format!("Removed from project {name}").into()),
                                cx,
                            ),
                            None => s.set_project(thread_id, None, cx),
                        }
                    } else {
                        s.set_project(thread_id, Some(name), cx)
                    }
                })
            })
            .checked(has);
            if p.ended {
                item.detail("Ended")
            } else if Some(p.key.as_str()) == suggested {
                item.detail("Suggested")
            } else {
                item
            }
        })
        .collect()
}

/// `Create project "<name>"` when no project has the typed name, or
/// `Reopen project "<name>"` when an ended project already has it.
fn create_project_item(state: &Entity<AppState>, thread_id: i64, cx: &App) -> Typed {
    let projects = state.read(cx).projects();
    let state = state.clone();
    Rc::new(move |typed: &str| {
        if typed.is_empty()
            || typed.starts_with('/')
            || typed.ends_with('/')
            || typed.contains("//")
        {
            return None;
        }
        let key = project_key(typed);
        if let Some(existing) = projects.iter().find(|p| p.key == key) {
            if !existing.ended {
                return None;
            }
            let (state, key, name) = (state.clone(), existing.key.clone(), existing.name.clone());
            return Some(
                Item::new(format!("Reopen project \"{}\"", existing.name), move |_, cx| {
                    let (key, name) = (key.clone(), name.clone());
                    state.update(cx, |s, cx| s.set_project_ended(key, name, false, cx))
                })
                .detail("Ended project"),
            );
        }
        let (state, name) = (state.clone(), typed.to_owned());
        Some(Item::new(format!("Create project \"{typed}\""), move |_, cx| {
            let name = name.clone();
            state.update(cx, |s, cx| s.set_project(thread_id, Some(name), cx))
        }))
    })
}

/// Active projects for "Go to project" (`g p`) and Command's Projects tab.
fn go_project_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let s = state.read(cx);
    let active: Vec<_> = nav::items(s)
        .projects
        .into_iter()
        .filter(|i| !i.hidden)
        .collect();
    if active.is_empty() {
        return vec![Item::new("No active projects yet — press p on a thread to create one", |_, _| {})];
    }
    active
        .into_iter()
        .map(|p| {
            let state = state.clone();
            let nav = p.nav.clone();
            let item = Item::new(p.nav.title.clone(), move |_, cx| {
                let nav = nav.clone();
                state.update(cx, |s, cx| s.navigate(nav, cx))
            })
            .checked(p.active);
            if p.unread > 0 {
                item.detail(format!("{} unread", p.unread))
            } else {
                item
            }
        })
        .collect()
}

/// `Rename to "<name>"` for a project; marks a name another project already has.
fn rename_project_item(state: &Entity<AppState>, old_key: &str, cx: &App) -> Typed {
    let taken: Vec<String> = state
        .read(cx)
        .projects()
        .into_iter()
        .filter(|p| p.key != old_key)
        .map(|p| p.key)
        .collect();
    let (state, key) = (state.clone(), old_key.to_owned());
    Rc::new(move |typed: &str| {
        if typed.is_empty()
            || typed.starts_with('/')
            || typed.ends_with('/')
            || typed.contains("//")
        {
            return None;
        }
        let (state, key, name) = (state.clone(), key.clone(), typed.to_owned());
        let item = Item::new(format!("Rename to \"{typed}\""), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.rename_project(key, name, cx))
        });
        Some(if taken.contains(&project_key(typed)) {
            item.detail("A project has this name")
        } else {
            item
        })
    })
}

/// Cancel first (a double Enter keeps the project), then delete.
fn delete_project_items(
    state: &Entity<AppState>,
    project_key: &str,
    name: &str,
    n: usize,
) -> Vec<Item> {
    let (state, key, name) = (state.clone(), project_key.to_owned(), name.to_owned());
    vec![
        Item::new("Cancel", |_, _| {}),
        Item::new(format!("Delete project {name} · {}", threads(n)), move |_, cx| {
            let (key, name) = (key.clone(), name.clone());
            state.update(cx, |s, cx| s.delete_project(key, name, cx))
        }),
    ]
}

fn move_items(state: &Entity<AppState>, thread_id: i64, account_id: i64, cx: &App) -> Vec<Item> {
    let s = state.read(cx);
    s.labels
        .iter()
        .filter(|l| !l.is_system && l.account_id == account_id && l.project_name().is_none())
        .map(|l| {
            let (key, text) = (l.label_key.clone(), format!("Moved to {}", l.name));
            let state = state.clone();
            Item::new(l.name.clone(), move |_, cx| {
                state.update(cx, |s, cx| {
                    let kind = ActionKind::Move {
                        label_key: key.clone(),
                    };
                    s.apply(kind, vec![thread_id], Some(text.clone().into()), cx)
                })
            })
            .dot(l.color.as_deref().map(format::parse_color))
        })
        .collect()
}

/// The inbox groups for a sender, then for everyone at their domain. A choice
/// in force is checked and can be cleared.
fn group_items(state: &Entity<AppState>, sender: &ThreadSender) -> Vec<Item> {
    let mut patterns = vec![(sender.email.as_str(), sender.email.clone(), sender.sender_choice)];
    if let Some(domain) = own_domain(&sender.email) {
        patterns.push((domain, rule_who(domain), sender.domain_choice));
    }
    let mut items = Vec::new();
    for (pattern, who, choice) in patterns {
        let groups = InboxGroup::ALL.map(|g| (g.name(), Some(g)));
        let clear = choice.map(|_| ("Automatic", None));
        for (name, group) in groups.into_iter().chain(clear) {
            let (state, pattern) = (state.clone(), pattern.to_owned());
            items.push(
                Item::new(name, move |_, cx| {
                    state.update(cx, |s, cx| s.set_group(pattern.clone(), group, true, cx))
                })
                .detail(who.clone())
                .checked(group.is_some() && group == choice),
            );
        }
    }
    items
}

/// "Always add mail from …" to the thread's project, for the sender and the
/// domain, and "Stop adding …" for the rules in force.
fn rule_items(state: &Entity<AppState>, info: &RuleInfo) -> Vec<Item> {
    let mut patterns = vec![(info.email.clone(), info.sender_rule.clone())];
    if let Some(d) = &info.domain {
        patterns.push((d.clone(), info.domain_rule.clone()));
    }
    let mut items = Vec::new();
    for (pattern, rule) in patterns {
        let who = rule_who(&pattern);
        let same = |p: &String| rule.as_ref().is_some_and(|r| project_key(r) == project_key(p));
        if let Some(project) = info.project.clone().filter(|p| !same(p)) {
            let (state, pattern) = (state.clone(), pattern.clone());
            items.push(Item::new(format!("Always add mail from {who} to {project}"), move |_, cx| {
                let (pattern, project) = (pattern.clone(), project.clone());
                state.update(cx, |s, cx| s.offer_rule(pattern, project, cx))
            }));
        }
        if let Some(r) = rule {
            let state = state.clone();
            items.push(
                Item::new(format!("Stop adding mail from {who} to {r}"), move |_, cx| {
                    let pattern = pattern.clone();
                    state.update(cx, |s, cx| s.stop_rule(pattern, cx))
                })
                .checked(true),
            );
        }
    }
    if items.is_empty() {
        items.push(Item::new("Put this thread in a project first (p)", |_, _| {}));
    }
    items
}

/// Save the rule and add the counted threads, or cancel.
fn rule_confirm_items(
    state: &Entity<AppState>,
    pattern: &str,
    project: &str,
    thread_ids: &[i64],
) -> Vec<Item> {
    let text = format!(
        "Always add mail from {} to {project} · adds {}",
        rule_who(pattern),
        threads(thread_ids.len())
    );
    let (state, pattern, project, ids) =
        (state.clone(), pattern.to_owned(), project.to_owned(), thread_ids.to_vec());
    vec![
        Item::new(text, move |_, cx| {
            let (pattern, project, ids) = (pattern.clone(), project.clone(), ids.clone());
            state.update(cx, |s, cx| s.save_rule(pattern, project, ids, cx))
        }),
        Item::new("Cancel", |_, _| {}),
    ]
}

/// Every mailbox and label, unified entries first as in the navigation.
fn go_items(state: &Entity<AppState>, cx: &App) -> Vec<Item> {
    let s = state.read(cx);
    let all = nav::items(s);
    let go = |nav: Nav, label: String, active: bool, dot: Option<Hsla>| {
        let state = state.clone();
        Item::new(label, move |_, cx| {
            state.update(cx, |s, cx| s.navigate(nav.clone(), cx))
        })
        .checked(active)
        .dot(dot)
    };
    let mut items: Vec<Item> = all
        .mailboxes
        .into_iter()
        .map(|i| go(i.nav.clone(), i.nav.title.to_string(), i.active, None))
        .collect();
    for (key, title) in [("TRASH", "Trash"), ("SPAM", "Spam")] {
        if s.labels.iter().any(|l| l.label_key == key) {
            let nav = nav::nav(key, None, title);
            let active = s.nav == nav;
            items.push(go(nav, title.into(), active, None));
        }
    }
    for a in all.accounts {
        items.push(go(
            a.item.nav.clone(),
            format!("Inbox: {}", a.item.nav.title),
            a.item.active,
            a.item.color,
        ));
    }
    for l in all.labels {
        let account = l
            .nav
            .view
            .account_id
            .and_then(|id| s.account(id))
            .map(|a| a.email.clone());
        let item = go(l.nav.clone(), l.nav.title.to_string(), l.active, l.color);
        items.push(match account {
            Some(email) => item.detail(email),
            None => item,
        });
    }
    items
}

/// Build the picker for an overlay; `None` for overlays that are not pickers.
pub fn open(
    overlay: &Overlay,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<Picker>> {
    let mut note = None;
    let mut typed = None;
    let (placeholder, items): (SharedString, _) = match overlay {
        Overlay::Palette => ("Type a command…".into(), palette_items(state, cx)),
        Overlay::LabelPicker {
            thread_id,
            account_id,
        } => {
            typed = Some(create_label_item(state, *thread_id, *account_id, cx));
            (
                "Label this thread…".into(),
                label_items(state, *thread_id, *account_id, &HashSet::new(), cx),
            )
        }
        Overlay::MovePicker {
            thread_id,
            account_id,
        } => ("Move to…".into(), move_items(state, *thread_id, *account_id, cx)),
        Overlay::ProjectPicker {
            thread_id,
            account_id,
        } => {
            typed = Some(create_project_item(state, *thread_id, cx));
            let suggested = state.read(cx).suggested.clone();
            let suggested = suggested.filter(|(t, _)| t == thread_id).map(|(_, k)| k);
            (
                "Project for this thread…".into(),
                project_items(state, *thread_id, *account_id, &HashSet::new(), suggested.as_deref(), cx),
            )
        }
        Overlay::GroupPicker(sender) => {
            ("Inbox group for mail from…".into(), group_items(state, sender))
        }
        Overlay::RulePicker(info) => {
            note = Some("A rule puts new mail in the project. A thread already in a project stays.");
            ("Project rules for mail from…".into(), rule_items(state, info))
        }
        Overlay::RuleConfirm { pattern, project, threads: ids } => {
            note = Some("Stored threads in no project join it now. New mail follows.");
            (
                format!("Always add mail from {} to {project}?", rule_who(pattern)).into(),
                rule_confirm_items(state, pattern, project, ids),
            )
        }
        Overlay::GoProjectPicker => ("Go to project…".into(), go_project_items(state, cx)),
        Overlay::GoPicker => ("Go to label…".into(), go_items(state, cx)),
        Overlay::SpellLanguagePicker => ("Spell check language…".into(), spell_items(state, cx)),
        Overlay::SignOutConfirm { account_id, drafts, unsent, files, .. } => {
            note = Some("This ends Tidemail's access at Google, on your other PCs too.");
            ("Sign out?".into(), sign_out_items(state, *account_id, *drafts, *unsent, *files))
        }
        Overlay::ArchiveConfirm { title, starred, old, all } => {
            note = Some(if *starred {
                "They leave the inbox here and in Gmail. Nothing is deleted. Starred threads stay."
            } else {
                "They leave the inbox here and in Gmail. Nothing is deleted."
            });
            (title.clone().into(), archive_items(state, old, all))
        }
        Overlay::LabelRename { account_id, label_key, name } => {
            note = Some("Gmail gets the new name too.");
            typed = Some(rename_item(state, *account_id, label_key, cx));
            (format!("New name for {name}…").into(), Vec::new())
        }
        Overlay::LabelDeleteConfirm { account_id, label_key, name, threads } => {
            note = Some("Gmail deletes the label too. The mail stays: the threads lose only this label.");
            (
                format!("Delete label {name}?").into(),
                delete_label_items(state, *account_id, label_key, name, *threads),
            )
        }
        Overlay::ProjectRename { project_key, name } => {
            note = Some("Gmail gets the new name too.");
            typed = Some(rename_project_item(state, project_key, cx));
            (format!("New name for project {name}…").into(), Vec::new())
        }
        Overlay::ProjectDeleteConfirm { project_key, name, threads } => {
            note = Some("Gmail deletes the label too. The mail stays: the threads lose only this project.");
            (
                format!("Delete project {name}?").into(),
                delete_project_items(state, project_key, name, *threads),
            )
        }
        Overlay::Toast
        | Overlay::Appearance { .. }
        | Overlay::Accounts
        | Overlay::SyncDetails => return None,
    };
    let picker = cx.new(|cx| {
        let mut picker =
            Picker::new(overlay.clone(), placeholder, note, items, state.clone(), window, cx);
        if typed.is_some() {
            picker.typed = typed;
            picker.refilter(cx);
        }
        picker
    });

    match *overlay {
        Overlay::LabelPicker {
            thread_id,
            account_id,
        }
        | Overlay::ProjectPicker {
            thread_id,
            account_id,
        } => {
            let is_project = matches!(overlay, Overlay::ProjectPicker { .. });
            // Which labels/projects are on the thread now: marks them, makes a
            // pick remove. Projects: the suggestion goes first.
            let task = state.read(cx).db.read(cx, move |conn| {
                let mut st =
                    conn.prepare_cached("SELECT label_key FROM thread_labels WHERE thread_id = ?1")?;
                let mut keys = HashSet::new();
                for key in st.query_map([thread_id], |r| r.get::<_, String>(0))? {
                    keys.insert(key?);
                }
                let suggested = match is_project {
                    true => tidemail_db::rules::suggestion(conn, thread_id)?
                        .map(|s| project_key(&s.project)),
                    false => None,
                };
                Ok((keys, suggested))
            });
            let (state, picker) = (state.clone(), picker.clone());
            cx.spawn(async move |cx| match task.await {
                Ok((on, suggested)) => {
                    picker.update(cx, |p, cx| {
                        let items = if is_project {
                            project_items(&state, thread_id, account_id, &on, suggested.as_deref(), cx)
                        } else {
                            label_items(&state, thread_id, account_id, &on, cx)
                        };
                        p.set_items(items, cx)
                    });
                }
                Err(e) => eprintln!("tidemail: reading thread labels failed: {e}"),
            })
            .detach();
        }
        _ => {}
    }
    Some(picker)
}

#[cfg(test)]
mod tests {
    use super::{
        create_label_item, create_project_item, delete_label, go_project_items, label_commands,
        palette_items, project_commands, project_items, rename_item, rename_project_item,
        rule_confirm_items, rule_items, shortcut_action, threads, HashSet, RuleInfo,
    };
    use crate::{actions::SHORTCUTS, features::shell::nav, state};
    use gpui_kit::{AppContext, TestAppContext};

    fn label(key: &str, name: &str, hidden: bool) -> tidemail_db::types::Label {
        tidemail_db::types::Label {
            id: 0,
            account_id: 1,
            gmail_id: key.into(),
            label_key: format!("u:1:{key}"),
            name: name.into(),
            is_system: false,
            color: None,
            hidden,
        }
    }

    /// The label picker offers to create only a name the account does not
    /// have (case does not count); rename marks a name another label has.
    #[gpui_kit::test]
    fn typed_label_names(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![label("L1", "Work", false), label("L2", "Travel", false)];
        let state = cx.new(|_| s);
        cx.update(|cx| {
            let create = create_label_item(&state, 7, 1, cx);
            assert!(create("").is_none());
            assert!(create("work").is_none());
            assert_eq!(create("Jobs").unwrap().label.as_ref(), "Create label \"Jobs\"");

            let rename = rename_item(&state, 1, "u:1:L1", cx);
            assert!(rename("").is_none());
            assert!(rename("WORK").unwrap().detail.is_none(), "its own name, other case");
            let taken = rename("travel").unwrap();
            assert_eq!(taken.detail.as_deref(), Some("A label has this name"));
        });
    }

    /// Rename, hide or show, delete: only in a user label's view.
    #[gpui_kit::test]
    fn label_commands_follow_the_open_label(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![label("L1", "Work", false), label("L2", "Old", true)];
        let state = cx.new(|_| s);
        let texts = |cx: &mut TestAppContext| {
            cx.update(|cx| label_commands(&state, cx).into_iter().map(|(t, _)| t).collect::<Vec<_>>())
        };
        assert!(texts(cx).is_empty());
        state.update(cx, |s, cx| s.navigate(nav::nav("u:1:L1", Some(1), "Work"), cx));
        assert_eq!(
            texts(cx),
            [
                "Rename label Work…",
                "Hide label Work from the sidebar",
                "Make Work a project",
                "Delete label Work…",
            ]
        );
        state.update(cx, |s, cx| s.navigate(nav::nav("u:1:L2", Some(1), "Old"), cx));
        assert_eq!(texts(cx)[1], "Show label Old in the sidebar");
    }

    /// Project pickers, commands, and Ctrl+K reopening of ended projects.
    #[gpui_kit::test]
    fn project_pickers_and_commands(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![
            label("L1", "Projects/House", false),
            label("L2", "Projects/Tax", true),
            label("L3", "Work", false),
        ];
        let state = cx.new(|_| s);
        cx.update(|cx| {
            // `g p` lists only active projects; Ctrl+K lists ended projects so they can be reopened.
            let go: Vec<_> = go_project_items(&state, cx).into_iter().map(|i| i.label).collect();
            assert_eq!(go, [gpui_kit::SharedString::from("House")]);
            let ended_in_palette: Vec<_> = palette_items(&state, cx)
                .into_iter()
                .filter(|i| i.detail.as_deref() == Some("Ended"))
                .map(|i| i.label)
                .collect();
            assert_eq!(ended_in_palette, [gpui_kit::SharedString::from("Project: Tax")]);

            // Typed project names in `p`: new offered, active skipped, ended offers reopen.
            let create = create_project_item(&state, 7, cx);
            assert!(create("").is_none());
            assert!(create("house").is_none());
            assert!(create("/bad").is_none());
            assert_eq!(create("Trip").unwrap().label.as_ref(), "Create project \"Trip\"");
            let ended = create("tax").unwrap();
            assert_eq!(ended.label.as_ref(), "Reopen project \"Tax\"");
            assert_eq!(ended.detail.as_deref(), Some("Ended project"));

            // Rename marks taken names across active and ended projects, allows case change.
            let rename = rename_project_item(&state, "p:house", cx);
            assert!(rename("HOUSE").unwrap().detail.is_none());
            assert_eq!(rename("tax").unwrap().detail.as_deref(), Some("A project has this name"));
        });

        let p_texts = |cx: &mut TestAppContext| {
            cx.update(|cx| project_commands(&state, cx).into_iter().map(|(t, _)| t).collect::<Vec<_>>())
        };
        assert!(p_texts(cx).is_empty());
        state.update(cx, |s, cx| s.navigate(nav::nav("p:house", None, "House"), cx));
        assert_eq!(
            p_texts(cx),
            ["Rename project House…", "End project House", "Delete project House…"]
        );
        state.update(cx, |s, cx| s.navigate(nav::nav("p:tax", None, "Tax"), cx));
        assert_eq!(p_texts(cx)[1], "Reopen project Tax");
    }

    /// Rules offer the thread's project for the sender and the domain, stop
    /// the rules in force, and the `p` picker lists the suggestion first.
    #[gpui_kit::test]
    fn rule_items_and_suggested_project(cx: &mut TestAppContext) {
        let (mut s, _dir) = state::for_test();
        s.labels = vec![
            label("L1", "Projects/House", false),
            label("L4", "Projects/Trip", false),
        ];
        let state = cx.new(|_| s);
        cx.update(|cx| {
            let texts = |info: &RuleInfo| -> Vec<String> {
                rule_items(&state, info).into_iter().map(|i| i.label.to_string()).collect()
            };
            let info = RuleInfo {
                email: "ann@y.io".into(),
                domain: Some("@y.io".into()),
                project: Some("House".into()),
                sender_rule: Some("house".into()),
                domain_rule: Some("Trip".into()),
            };
            assert_eq!(
                texts(&info),
                [
                    "Stop adding mail from ann@y.io to house",
                    "Always add mail from everyone at y.io to House",
                    "Stop adding mail from everyone at y.io to Trip",
                ]
            );
            let none = RuleInfo { project: None, sender_rule: None, domain_rule: None, ..info };
            assert_eq!(texts(&none), ["Put this thread in a project first (p)"]);

            let confirm = rule_confirm_items(&state, "@y.io", "House", &[1, 2]);
            assert_eq!(
                confirm[0].label.as_ref(),
                "Always add mail from everyone at y.io to House · adds 2 threads"
            );

            let on = HashSet::new();
            let picked = project_items(&state, 7, 1, &on, Some("p:trip"), cx);
            assert_eq!(picked[0].label.as_ref(), "Trip");
            assert_eq!(picked[0].detail.as_deref(), Some("Suggested"));
            assert_eq!(project_items(&state, 7, 1, &on, None, cx)[0].label.as_ref(), "House");
        });
    }

    #[test]
    fn delete_label_names_only_what_is_lost() {
        assert_eq!(delete_label(0, 0, 0), "Sign out and delete the mail on this PC");
        assert_eq!(
            delete_label(1, 0, 0),
            "Sign out and delete the mail on this PC, with 1 draft"
        );
        assert_eq!(
            delete_label(2, 1, 3),
            "Sign out and delete the mail on this PC, with 2 drafts, 1 unsent message and 3 downloaded attachments"
        );
    }

    #[test]
    fn thread_counts_have_separators() {
        let text = [1, 999, 1000, 12_345, 1_234_567].map(threads);
        let want = ["1 thread", "999 threads", "1,000 threads", "12,345 threads", "1,234,567 threads"];
        assert_eq!(text, want);
    }

    #[test]
    fn every_shortcut_has_an_action() {
        for (keys, _) in SHORTCUTS {
            assert!(shortcut_action(keys).is_some(), "no action for {keys}");
        }
    }
}
