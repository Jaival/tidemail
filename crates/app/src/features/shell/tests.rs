//! Headless tests of the shell: overlays and focus, and j / k / Enter in the
//! list, the search results and Drafts. No frame is presented in a test, so
//! the reader never starts its WebView2 host.

use std::{cell::Cell, rc::Rc, time::Duration};

use chrono::{Days, Local};
// No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
use gpui_kit::{
    px, size, App, AppContext, Entity, EntityId, Modifiers, TestAppContext, VisualTestContext,
};
use tidemail_db::{
    read,
    types::{
        AccountSync, AccountSyncState, Backfill, InboxGroup, OutgoingMail, ReplyRef, RunningSend, SyncStatus,
        ThreadSender, UnreadCount, View,
    },
};

use super::{Open, Shell};
use crate::{
    actions, data,
    features::{drafts::DRAFT, status::{Download, Fix}},
    motion,
    preset::Preset,
    settings::{ColorChoice, Settings, ThemePref, TEXT_SIZES},
    state::{self, Nav, Overlay, Section, StateEvent},
    theme::{self, ThemeId},
    ui,
};

/// The mail of `shell`: threads 4 to 1 in Main, newest first. A search for
/// "zebra" finds 3, 2 and 1.
const MAIL: &str = "
    INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'a@x.io', '#1', 0);
    INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                         message_count, unread_count, has_attachment, is_starred)
    VALUES (1, 1, 't1', 1, 'Zebra', '', 'Bob', 1, 0, 0, 0),
           (2, 1, 't2', 2, 'Zebra', '', 'Bob', 1, 0, 0, 0),
           (3, 1, 't3', 3, 'Zebra', '', 'Bob', 1, 0, 0, 0),
           (4, 1, 't4', 4, 'Lion', '', 'Bob', 1, 0, 0, 0);
    INSERT INTO thread_labels (label_key, last_date, thread_id, account_id)
    SELECT 'INBOX/main', last_date, id, account_id FROM threads;
    INSERT INTO messages (id, account_id, gmail_id, thread_id, from_name, from_email, to_text,
                          subject, snippet, internal_date, is_unread, is_starred, has_attachment,
                          body_state)
    SELECT id, 1, 'm' || id, id, 'Bob', 'b@x.io', '', subject, '', last_date, 0, 0, 0, 0 FROM threads;
    INSERT INTO messages_fts (rowid, from_name, from_email, to_text, subject, body_text)
    SELECT id, from_name, from_email, to_text, subject, '' FROM messages;";

fn shell_with<'a>(
    preset: Preset,
    mail: &str,
    drafts: usize,
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    crate::spell::disable_for_tests();
    cx.update(|cx| {
        gpui_kit::init(cx);
        // The tests look at where things end. Those of a motion turn it on.
        cx.set_reduce_motion(true);
        actions::bind_keys(cx);
    });
    let (mut state, _dir) = state::for_test();
    state.db.with(|c| c.execute_batch(mail)).unwrap();
    for n in 0..drafts {
        let draft = OutgoingMail {
            account_id: 1,
            subject: format!("Draft {n}"),
            draft_key: format!("d{n}"),
            draft_rev: 1,
            ..Default::default()
        };
        state.engine.save_draft(&draft).unwrap();
    }
    state.accounts = state.db.with(read::list_accounts).unwrap();
    state.settings.preset = preset;
    let first = state
        .db
        .with(|c| read::list_threads(c, &data::inbox(), None, data::PAGE))
        .unwrap();
    let state = cx.new(|_| state);
    let (shell, cx) = cx.add_window_view(|window, cx| {
        theme::apply(&Settings::default(), window, cx);
        Shell::new(state, first, window, cx)
    });
    // Only an active window sends focus events: without them the shell would
    // not know that the search input has the focus.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (shell, cx)
}

fn shell(preset: Preset, cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
    shell_with(preset, MAIL, 0, cx)
}

fn push(shell: &Entity<Shell>, overlay: Overlay, cx: &mut VisualTestContext) {
    shell.update(cx, |s, cx| s.push_overlay(overlay, cx));
    cx.run_until_parked();
}

/// The overlay whose view the shell draws.
fn shown(shell: &Entity<Shell>, cx: &VisualTestContext) -> Option<Overlay> {
    shell.read_with(cx, |s, cx| s.open.as_ref().map(|open| open.overlay(cx)))
}

fn appearance(s: &Shell) -> Option<EntityId> {
    match &s.open {
        Some(Open::Appearance(a)) => Some(a.entity_id()),
        _ => None,
    }
}

fn shell_focused(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    shell.update_in(cx, |s, window, _| s.focus.is_focused(window))
}

/// Gaps around the sheet: left, right and bottom, in px.
fn sheet_gaps(cx: &mut VisualTestContext) -> (f32, f32, f32) {
    let window = cx.update(|window, _| window.viewport_size());
    let sheet = cx.debug_bounds("sheet").expect("sheet drawn");
    (
        sheet.left().into(),
        (window.width - sheet.right()).into(),
        (window.height - sheet.bottom()).into(),
    )
}

#[gpui_kit::test]
fn the_sheet_stands_free_of_the_window_edges(cx: &mut TestAppContext) {
    let (_, cx) = shell(Preset::Tide, cx);
    // The empty state, an open thread and a new message share it.
    let (_, right, bottom) = sheet_gaps(cx);
    assert_eq!((right, bottom), (8., 8.));
    for key in ["j", "c"] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        let (_, right, bottom) = sheet_gaps(cx);
        assert_eq!((right, bottom), (8., 8.), "after {key}");
    }
}

#[gpui_kit::test]
fn command_reads_on_a_sheet_above_the_hint_bar(cx: &mut TestAppContext) {
    let (_, cx) = shell(Preset::Command, cx);
    assert!(cx.debug_bounds("sheet").is_none(), "the list has no sheet");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let (left, right, bottom) = sheet_gaps(cx);
    assert_eq!((left, bottom), (right, 30.));
    let sheet = cx.debug_bounds("sheet").expect("sheet drawn");
    assert_eq!(f32::from(sheet.size.width), super::SHEET_MAX);
    // A window narrower than that keeps the gaps.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(700.), gpui_kit::px(640.)));
    cx.run_until_parked();
    assert_eq!(sheet_gaps(cx), (8., 8., 30.));
}

#[gpui_kit::test]
fn a_tide_row_meets_the_sheet(cx: &mut TestAppContext) {
    let (_, cx) = shell(Preset::Tide, cx);
    let row = cx.debug_bounds("row-4").expect("row drawn");
    let sheet = cx.debug_bounds("sheet").expect("sheet drawn");
    assert_eq!(row.right(), sheet.left());
    assert_eq!(f32::from(row.size.height), 62.);
}

/// One overlay of each kind of view, and pickers with and without a thread.
fn overlays() -> Vec<Overlay> {
    let (thread_id, account_id) = (3, 1);
    vec![
        Overlay::Palette,
        Overlay::LabelPicker { thread_id, account_id },
        Overlay::MovePicker { thread_id, account_id },
        Overlay::ProjectPicker { thread_id, account_id },
        Overlay::GroupPicker(ThreadSender {
            email: "b@x.io".into(),
            sender_choice: None,
            domain_choice: None,
        }),
        Overlay::GoProjectPicker,
        Overlay::GoPicker,
        Overlay::LabelRename {
            account_id,
            label_key: "u:1".into(),
            name: "Work".into(),
        },
        Overlay::Appearance { fonts: false },
        Overlay::Appearance { fonts: true },
        Overlay::Accounts,
    ]
}

#[gpui_kit::test]
fn esc_closes_each_overlay_and_focus_returns_to_the_shell(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    assert!(shell_focused(&shell, cx));
    for overlay in overlays() {
        push(&shell, overlay.clone(), cx);
        assert_eq!(shown(&shell, cx), Some(overlay.clone()));
        assert!(shell.read_with(cx, |s, _| s.open.is_some()), "{overlay:?}");
        assert!(!shell_focused(&shell, cx), "{overlay:?}");
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&shell, cx), None, "{overlay:?}");
        assert!(!shell.read_with(cx, |s, _| s.open.is_some()), "{overlay:?}");
        assert!(shell_focused(&shell, cx), "{overlay:?}");
    }
}

#[gpui_kit::test]
fn focus_returns_to_the_compose_field(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_keystrokes("c");
    let focused = |cx: &mut VisualTestContext| cx.update(|window, cx| window.focused(cx));
    let field = focused(cx);
    assert!(field.is_some() && !shell_focused(&shell, cx));
    for overlay in overlays() {
        push(&shell, overlay.clone(), cx);
        assert!(focused(cx) != field, "{overlay:?}");
        cx.simulate_keystrokes("escape");
        assert!(focused(cx) == field, "{overlay:?}");
    }
    // The form closed meanwhile: the shell gets the focus.
    push(&shell, Overlay::Palette, cx);
    shell.update_in(cx, |s, window, cx| s.close_compose(window, cx));
    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, cx| s.close_overlay(&Overlay::Palette, cx))
    });
    cx.run_until_parked();
    assert_eq!(shown(&shell, cx), None);
    assert!(shell_focused(&shell, cx));
}

#[gpui_kit::test]
fn the_top_overlay_is_shown(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    for (below, top) in [
        (Overlay::Palette, Overlay::GoPicker),
        (Overlay::Accounts, Overlay::Palette),
        (Overlay::GoPicker, Overlay::Appearance { fonts: false }),
    ] {
        push(&shell, below.clone(), cx);
        push(&shell, top.clone(), cx);
        assert_eq!(shown(&shell, cx), Some(top));
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&shell, cx), Some(below));
        assert!(!shell_focused(&shell, cx));
        cx.simulate_keystrokes("escape");
        assert_eq!(shown(&shell, cx), None);
        assert!(shell_focused(&shell, cx));
    }
}

/// The Activity panel is on screen.
fn activity(cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds("activity").is_some()
}

#[gpui_kit::test]
fn activity_leaves_the_keys_to_the_list(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_keystrokes("ctrl-j");
    assert!(activity(cx) && shell_focused(&shell, cx));
    cx.simulate_keystrokes("j");
    assert_eq!(current(&shell, cx), (Some(4), true));
    assert!(activity(cx));
    // Esc is for Activity, then for the reader.
    cx.simulate_keystrokes("escape");
    assert!(!activity(cx));
    assert_eq!(current(&shell, cx), (Some(4), true));
    cx.simulate_keystrokes("escape");
    assert_eq!(current(&shell, cx), (Some(4), false));
    cx.simulate_keystrokes("ctrl-j ctrl-j");
    assert!(!activity(cx));
}

#[gpui_kit::test]
fn esc_closes_an_overlay_then_activity_then_compose(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_keystrokes("c");
    let field = cx.update(|window, cx| window.focused(cx));
    cx.simulate_keystrokes("ctrl-j");
    push(&shell, Overlay::Palette, cx);
    assert!(activity(cx));
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(&shell, cx), None);
    assert!(activity(cx));
    assert!(cx.update(|window, cx| window.focused(cx)) == field);
    cx.simulate_keystrokes("escape");
    assert!(!activity(cx) && shell.read_with(cx, |s, _| s.compose.is_some()));
    cx.simulate_keystrokes("escape");
    assert!(shell.read_with(cx, |s, _| s.compose.is_none()));
}

#[gpui_kit::test]
fn a_click_on_the_status_line_opens_activity_and_one_beside_it_closes_it(cx: &mut TestAppContext) {
    for preset in [Preset::Tide, Preset::Command] {
        let mut cx = cx.clone();
        let (_, cx) = shell(preset, &mut cx);
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.simulate_keystrokes("c");
        let field = cx.update(|window, cx| window.focused(cx));
        click_on("status-line", cx);
        assert!(activity(cx), "{preset:?}");
        // On the panel itself nothing happens.
        let panel = cx.debug_bounds("activity").unwrap();
        cx.simulate_click(panel.origin + gpui_kit::point(px(30.), px(20.)), Modifiers::none());
        assert!(activity(cx), "{preset:?}");
        click_on("status-line", cx);
        assert!(!activity(cx), "{preset:?}");
        cx.simulate_keystrokes("ctrl-j");
        assert!(activity(cx), "{preset:?}");
        cx.simulate_click(gpui_kit::point(px(600.), px(100.)), Modifiers::none());
        assert!(!activity(cx), "{preset:?}");
        assert!(cx.update(|window, cx| window.focused(cx)) == field, "{preset:?}");
    }
}

/// The reader's webview lies above everything that GPUI draws.
#[gpui_kit::test]
fn activity_keeps_clear_of_the_reader(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    for (width, text) in [(1200., 100), (900., 100), (900., 150)] {
        cx.simulate_resize(size(px(width), px(640.)));
        shell.update_in(cx, |s, window, cx| {
            s.state.update(cx, |s, cx| {
                s.set_text_size(text, window, cx);
                s.activity_open = false;
                s.toggle_activity(cx);
                assert!(!s.reader_covered());
            })
        });
        assert!(activity(cx));
        let (panel, sheet) = (cx.debug_bounds("activity").unwrap(), cx.debug_bounds("sheet").unwrap());
        assert!(panel.right() < sheet.left(), "{width} {text}: {panel:?} {sheet:?}");
        let line = cx.debug_bounds("status-line").unwrap();
        assert!(panel.bottom() < line.top(), "{width} {text}: {panel:?} {line:?}");
        assert!(panel.top() > px(0.));
    }
    // In Command it lies over the mail: the webview has to go.
    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, _| {
            s.settings.preset = Preset::Command;
            assert!(s.reader_covered());
        })
    });
}

#[gpui_kit::test]
fn activity_takes_the_undo_of_a_toast(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    let send = RunningSend {
        id: 3,
        account_id: 1,
        subject: "Saturday".into(),
        to: "Ann".into(),
        due: tidemail_db::now_ms() + 600_000,
        retrying: false,
        can_undo: true,
        percent: None,
    };
    let sync = AccountSync { account_id: 1, state: AccountSyncState::Idle, ..Default::default() };
    let status = SyncStatus { accounts: vec![sync], sends: vec![send], ..Default::default() };
    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, cx| {
            s.on_status(status, cx);
            cx.emit(StateEvent::SendQueued { outbox_id: 3 });
        })
    });
    cx.run_until_parked();
    let toast = |cx: &mut VisualTestContext| {
        shell.update(cx, |s, cx| s.toast_view(true, |t| t, cx).is_some())
    };
    assert!(toast(cx));
    cx.simulate_keystrokes("ctrl-j");
    assert!(activity(cx) && !toast(cx));
    // The message comes back to compose: Activity makes room.
    click_on("Undo", cx);
    assert!(!activity(cx));
}

/// Turn motion on.
fn moving(cx: &mut VisualTestContext) {
    cx.update(|_, cx| cx.set_reduce_motion(false));
}

/// Draw the frame that comes after `ms`. False: nothing asked for one.
fn frame(ms: u64, cx: &mut VisualTestContext) -> bool {
    cx.executor().advance_clock(Duration::from_millis(ms));
    let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    asked > 0
}

/// Every motion of the shell, then an idle window.
#[gpui_kit::test]
fn an_idle_window_draws_nothing(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    moving(cx);
    let state = shell.read_with(cx, |s, _| s.state.clone());
    state.update(cx, |s, cx| s.toggle_section(Section::Accounts, cx));
    cx.simulate_keystrokes("j s 2 1 ctrl-k escape ctrl-j");
    go_drafts(&shell, cx);
    send(&shell, None, cx);
    assert!(frame(16, cx));
    // The toast goes, too.
    frame(20_000, cx);
    frame(200, cx);
    frame(16, cx);
    assert!(shell.read_with(cx, |s, _| s.toast.is_none() && s.leaving.is_none()));
    assert!(activity(cx) && !frame(16, cx));
}

#[gpui_kit::test]
fn a_panel_rises_to_its_place_and_goes_at_once(cx: &mut TestAppContext) {
    let (_shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_keystrokes("ctrl-j");
    let place = cx.debug_bounds("activity").unwrap();
    cx.simulate_keystrokes("ctrl-j");
    moving(cx);
    cx.simulate_keystrokes("ctrl-j");
    let start = cx.debug_bounds("activity").unwrap();
    assert_eq!((start.top() - place.top(), start.size), (px(6.), place.size));
    frame(130, cx);
    assert_eq!(cx.debug_bounds("activity"), Some(place));
    cx.simulate_keystrokes("ctrl-j");
    assert_eq!(cx.debug_bounds("activity"), None);
}

#[gpui_kit::test]
fn a_closed_toast_fades_and_its_undo_works_once(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    moving(cx);
    let archived = |id: i64, cx: &mut VisualTestContext| {
        shell.update(cx, |s, cx| {
            s.state.update(cx, |_, cx| {
                let text = "Archived".into();
                cx.emit(StateEvent::ActionDone { text, action_ids: vec![id], offer: None });
            })
        });
        cx.run_until_parked();
    };
    let shown = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, _| (s.toast.is_some(), s.leaving.is_some()))
    };
    archived(7, cx);
    assert_eq!(shown(cx), (true, false));
    shell.update(cx, |s, cx| assert!(s.close_toast(cx).is_some()));
    assert_eq!(shown(cx), (false, true));
    // The button of a toast that fades does nothing.
    shell.update(cx, |s, cx| assert!(s.close_toast(cx).is_none()));
    // A new one takes its place at once.
    archived(8, cx);
    assert_eq!(shown(cx), (true, false));
    shell.update(cx, |s, cx| s.close_toast(cx));
    frame(130, cx);
    assert_eq!(shown(cx), (false, false));
}

/// Open a message (a reply with `thread`) and send it.
fn send(shell: &Entity<Shell>, thread: Option<i64>, cx: &mut VisualTestContext) {
    let mail = OutgoingMail {
        to: "ann@example.test".into(),
        body: "Yes.".into(),
        reply: thread.map(|thread_id| ReplyRef { thread_id, ..Default::default() }),
        ..Default::default()
    };
    shell.update_in(cx, |s, window, cx| s.open_compose(mail, window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-enter");
}

#[gpui_kit::test]
fn a_sent_message_leaves_while_the_keys_work(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_keystrokes("j");
    let leaves = |cx: &mut VisualTestContext| {
        let form = shell.read_with(cx, |s, _| s.sent.is_some());
        // Nothing waits for the form: the message is closed and sent.
        assert!(shell.read_with(cx, |s, cx| s.compose.is_none() && !s.state.read(cx).composing));
        assert!(shell_focused(&shell, cx));
        form
    };
    // Without motion it goes at once.
    send(&shell, None, cx);
    assert!(!leaves(cx));

    moving(cx);
    for thread in [None, Some(current(&shell, cx).0.unwrap())] {
        send(&shell, thread, cx);
        assert!(leaves(cx));
        let time = if thread.is_some() { motion::SENT_FORM } else { motion::SENT };
        frame(time.as_millis() as u64 - 10, cx);
        assert!(leaves(cx));
        frame(20, cx);
        assert!(!leaves(cx));
    }

    // The next mail, or the next message, ends it.
    send(&shell, None, cx);
    assert!(leaves(cx));
    cx.simulate_keystrokes("j");
    assert!(!leaves(cx));
    send(&shell, None, cx);
    cx.simulate_keystrokes("c");
    assert!(shell.read_with(cx, |s, _| s.compose.is_some() && s.sent.is_none()));
    frame(300, cx);
    assert!(shell.read_with(cx, |s, _| s.compose.is_some()));
}

#[gpui_kit::test]
fn a_sent_message_does_not_cover_the_mail_opened_next(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Command, cx);
    moving(cx);
    cx.simulate_keystrokes("j");
    send(&shell, None, cx);
    assert!(shell.read_with(cx, |s, _| s.sent.is_some()));
    cx.simulate_keystrokes("enter");
    assert!(current(&shell, cx).1 && shell.read_with(cx, |s, _| s.sent.is_none()));
}

/// The wave of a job runs while Activity shows it, and only then.
#[gpui_kit::test]
fn the_sync_wave_flows_until_the_mail_is_here(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    moving(cx);
    let state = shell.read_with(cx, |s, _| s.state.clone());
    state.update(cx, |s, cx| {
        let account = AccountSync {
            account_id: 1,
            state: AccountSyncState::Syncing,
            backfill: Some(Backfill { percent: 40, older: false }),
            ..Default::default()
        };
        s.status.accounts = vec![account];
        s.refresh_activity(cx);
        assert!(s.activity.jobs.iter().any(|j| j.water));
    });
    cx.simulate_keystrokes("ctrl-j");
    frame(200, cx);
    for _ in 0..5 {
        assert!(frame(400, cx));
    }
    cx.simulate_keystrokes("ctrl-j");
    frame(16, cx);
    assert!(!frame(16, cx));
}

/// Other work than new mail has the wave too, once it has a percentage.
#[gpui_kit::test]
fn a_download_has_the_wave_once_bytes_arrive(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    moving(cx);
    let state = shell.read_with(cx, |s, _| s.state.clone());
    state.update_in(cx, |s, window, cx| s.set_text_size(150, window, cx));
    let mut download = Download { id: 1, name: "a.pdf".into(), size: 100, ..Download::default() };
    let mut heights = Vec::new();
    for (received, flows) in [(0, false), (50, true)] {
        download.received = received;
        state.update(cx, |s, cx| {
            s.status.accounts = vec![AccountSync { account_id: 1, ..Default::default() }];
            s.downloads = vec![download.clone()];
            s.refresh_activity(cx);
            assert!(matches!(&s.activity.jobs[..], [job] if !job.water));
        });
        cx.simulate_keystrokes("ctrl-j");
        frame(200, cx);
        frame(16, cx);
        assert_eq!(frame(400, cx), flows, "{received}");
        heights.push(cx.debug_bounds("activity").unwrap().size.height);
        cx.simulate_keystrokes("ctrl-j");
        frame(16, cx);
    }
    // The row does not grow when the wave comes, at any text size.
    assert_eq!(heights[0], heights[1]);
}

#[gpui_kit::test]
fn a_star_is_new_for_a_moment(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    let new = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| s.state.read(cx).is_new_star(4))
    };
    cx.simulate_keystrokes("j");
    assert!(!new(cx));
    cx.simulate_keystrokes("s");
    assert!(new(cx));
    frame(1100, cx);
    assert!(!new(cx));
}

/// Press `keys`, and the list shows what that did to `threads`.
fn act(shell: &Entity<Shell>, keys: &str, threads: &[i64], cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    changed(shell, threads, cx);
}

/// The engine tells that `threads` came into Main or left it.
fn changed(shell: &Entity<Shell>, threads: &[i64], cx: &mut VisualTestContext) {
    let state = shell.read_with(cx, |s, _| s.state.clone());
    state.update(cx, |s, cx| s.on_data_changed(threads.to_vec(), vec!["INBOX/main".into()], cx));
    frame(16, cx);
}

/// Top of each of these rows; `None` if it is not drawn.
fn tops<const N: usize>(rows: [&'static str; N], cx: &mut VisualTestContext) -> [Option<f32>; N] {
    rows.map(|row| cx.debug_bounds(row).map(|b| b.top().into()))
}

/// The label behind "Main", which undo gives back to the mails.
const IN_INBOX: &str = "
    INSERT INTO labels (id, account_id, gmail_id, label_key, name, is_system)
    VALUES (1, 1, 'INBOX', 'INBOX', 'Inbox', 1);
    INSERT INTO message_labels SELECT id, 1 FROM messages;";

/// [`shell`] with mail that undo can put back. Thread 3 is unread: it is marked
/// read when it opens in place of 4.
fn shell_with_undo(preset: Preset, cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
    let unread = "UPDATE threads SET unread_count = 1 WHERE id = 3;";
    shell_with(preset, &format!("{MAIL}{IN_INBOX}{unread}"), 0, cx)
}

/// `count` mails of now in Main; the newest is thread `count`.
fn many(count: i64) -> String {
    let now = tidemail_db::now_ms();
    let rows: Vec<String> = (1..=count)
        .map(|id| format!("({id}, 1, 't{id}', {now} + {id}, 'Zebra', '', 'Bob', 1, 0, 0, 0)"))
        .collect();
    format!(
        "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'a@x.io', '#1', 0);
         INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                              message_count, unread_count, has_attachment, is_starred)
         VALUES {};
         INSERT INTO thread_labels (label_key, last_date, thread_id, account_id)
         SELECT 'INBOX/main', last_date, id, account_id FROM threads;
         INSERT INTO messages (id, account_id, gmail_id, thread_id, from_name, from_email, to_text,
                               subject, snippet, internal_date, is_unread, is_starred,
                               has_attachment, body_state)
         SELECT id, 1, 'm' || id, id, 'Bob', 'b@x.io', '', subject, '', last_date, 0, 0, 0, 0
         FROM threads;
         {IN_INBOX}",
        rows.join(",")
    )
}

#[gpui_kit::test]
fn an_archived_row_leaves_and_the_rows_close_the_gap(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_keystrokes("j");
    moving(cx);
    let rest = tops(["row-4", "row-3", "row-2"], cx);
    let left = cx.debug_bounds("row-4").unwrap().left();
    act(&shell, "e", &[4], cx);
    // The next mail is open already, and the list looks as before.
    assert_eq!(current(&shell, cx).0, Some(3));
    assert_eq!(tops(["row-4", "row-3", "row-2"], cx), rest);
    frame(50, cx);
    assert!(cx.debug_bounds("row-4").unwrap().left() < left - px(18.));
    assert_eq!(tops(["row-3"], cx), [rest[1]]);
    frame(60, cx);
    let [gone, next] = tops(["row-4", "row-3"], cx);
    assert_eq!(gone, None);
    assert!(next < rest[1] && next > rest[0], "{next:?}");
    frame(120, cx);
    assert_eq!(tops(["row-3", "row-2"], cx), [rest[0], rest[1]]);
    assert!(!frame(16, cx));
}

#[gpui_kit::test]
fn quick_presses_start_from_where_the_rows_are(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_keystrokes("j");
    moving(cx);
    let [end, mut last] = tops(["row-4", "row-1"], cx);
    for id in [4, 3, 2] {
        act(&shell, "e", &[id], cx);
        // No jump of a row: only what it glides in the 16 ms of `act`.
        let [now] = tops(["row-1"], cx);
        assert!(now <= last && last.unwrap() - now.unwrap() < 20., "{id}: {now:?} {last:?}");
        frame(75, cx);
        let [now] = tops(["row-1"], cx);
        assert!(now < last, "{id}: {now:?} {last:?}");
        last = now;
    }
    assert_eq!(current(&shell, cx).0, Some(1));
    frame(200, cx);
    assert_eq!(tops(["row-1", "row-2"], cx), [end, None]);
}

#[gpui_kit::test]
fn undo_opens_the_gap_and_the_row_comes_back(cx: &mut TestAppContext) {
    for preset in [Preset::Tide, Preset::Command] {
        let mut cx = cx.clone();
        let (shell, cx) = shell_with_undo(preset, &mut cx);
        cx.simulate_keystrokes("j");
        let rest = tops(["row-4", "row-3"], cx);
        let left = cx.debug_bounds("row-4").unwrap().left();
        act(&shell, "e", &[4], cx);
        assert_eq!(tops(["row-4", "row-3"], cx), [None, rest[0]], "{preset:?}");
        moving(cx);
        act(&shell, "ctrl-z", &[4], cx);
        assert_eq!(tops(["row-3"], cx), [rest[0]], "{preset:?}");
        frame(40, cx);
        let [back, next] = tops(["row-4", "row-3"], cx);
        assert_eq!(back, rest[0], "{preset:?}");
        assert!(next > rest[0] && next < rest[1], "{preset:?}: {next:?}");
        let x = cx.debug_bounds("row-4").unwrap().left();
        assert!(x < left && x > left - px(20.), "{preset:?}: {x:?}");
        frame(130, cx);
        assert_eq!(tops(["row-4", "row-3"], cx), rest, "{preset:?}");
        assert_eq!(cx.debug_bounds("row-4").unwrap().left(), left, "{preset:?}");
        assert!(!frame(16, cx), "{preset:?}");
    }
}

#[gpui_kit::test]
fn undo_takes_back_a_row_that_still_leaves(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with_undo(Preset::Tide, cx);
    cx.simulate_keystrokes("j");
    moving(cx);
    act(&shell, "e", &[4], cx);
    frame(20, cx);
    let at = cx.debug_bounds("row-4").unwrap().origin;
    act(&shell, "ctrl-z", &[4], cx);
    let back = cx.debug_bounds("row-4").unwrap().origin;
    assert_eq!(back.y, at.y);
    // `act` lets 16 ms pass: it went on a little, and then it turned.
    assert!(back.x < at.x && back.x > at.x - px(12.), "{back:?} {at:?}");
    frame(60, cx);
    assert!(cx.debug_bounds("row-4").unwrap().left() > at.x);
}

/// Sync, an action on many mails and "Animation effects" off.
#[gpui_kit::test]
fn only_one_mail_of_the_user_moves_the_rows(cx: &mut TestAppContext) {
    for case in ["sync", "many", "off"] {
        let mut cx = cx.clone();
        let (shell, cx) = shell(Preset::Tide, &mut cx);
        cx.simulate_keystrokes("j");
        let [first] = tops(["row-4"], cx);
        let state = shell.read_with(cx, |s, _| s.state.clone());
        let next = match case {
            "off" => {
                act(&shell, "e", &[4], cx);
                "row-3"
            }
            "many" => {
                moving(cx);
                state.update(cx, |s, cx| s.archive_all(vec![4, 3], "Archived".into(), cx));
                cx.run_until_parked();
                changed(&shell, &[4, 3], cx);
                "row-2"
            }
            _ => {
                moving(cx);
                let sql = "DELETE FROM thread_labels WHERE thread_id = 4";
                state.read_with(cx, |s, _| s.db.with(|c| c.execute_batch(sql)).unwrap());
                changed(&shell, &[4], cx);
                "row-3"
            }
        };
        assert_eq!(tops(["row-4", next], cx), [None, first], "{case}");
    }
}

#[gpui_kit::test]
fn the_last_row_of_a_day_takes_its_heading_with_it(cx: &mut TestAppContext) {
    let now = tidemail_db::now_ms();
    let mail = format!("{MAIL} UPDATE threads SET last_date = {now} WHERE id = 4;
                        UPDATE thread_labels SET last_date = {now} WHERE thread_id = 4;");
    let (shell, cx) = shell_with(Preset::Tide, &mail, 0, cx);
    cx.simulate_keystrokes("j");
    moving(cx);
    let names = ["heading-Today", "row-4", "heading-January 1970", "row-3"];
    let rest = tops(names, cx);
    act(&shell, "e", &[4], cx);
    assert_eq!(tops(names, cx), rest);
    frame(300, cx);
    assert_eq!(tops(names, cx), [None, None, rest[0], rest[1]]);
}

#[gpui_kit::test]
fn rows_move_at_the_end_of_a_long_list(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Tide, &many(30), 0, cx);
    cx.simulate_resize(size(px(1000.), px(600.)));
    let list = shell.read_with(cx, |s, _| s.list.clone());
    // At the top, undo pushes a row out of the window: it is drawn until then.
    cx.simulate_keystrokes("j");
    act(&shell, "e", &[30], cx);
    let bottom = list.read_with(cx, |l, _| l.scroll().bounds().bottom());
    let last: &'static str = (1..30)
        .map(|id| &*Box::leak(format!("row-{id}").into_boxed_str()))
        .find(|row| cx.debug_bounds(row).is_some_and(|b| b.top() < bottom))
        .unwrap();
    moving(cx);
    let [before] = tops([last], cx);
    act(&shell, "ctrl-z", &[30], cx);
    assert_eq!(tops([last], cx), [before]);
    frame(300, cx);
    let [after] = tops([last], cx);
    assert!(after.is_none_or(|top| px(top) >= bottom), "{after:?} {bottom:?}");
    // The next mail comes into view with its heading: the rows glide there.
    let scroll_to = |top: f32, cx: &mut VisualTestContext| {
        list.update(cx, |l, cx| {
            l.scroll().set_offset(gpui_kit::point(px(0.), px(-top)));
            cx.notify();
        });
        frame(16, cx);
    };
    cx.simulate_keystrokes("k");
    scroll_to(16., cx);
    let rest = tops(["row-30", "row-29", "row-28"], cx);
    act(&shell, "e", &[30], cx);
    assert_eq!(tops(["row-30", "row-29", "row-28"], cx), rest);
    frame(300, cx);
    assert_eq!(tops(["row-29"], cx), [rest[0].map(|top| top + 16.)]);
    // Far from it, the list goes back at once.
    scroll_to(700., cx);
    act(&shell, "e", &[29], cx);
    assert_eq!(tops(["row-28"], cx), [rest[0].map(|top| top + 16.)]);
    // At the end the list gets shorter: the rows above come down.
    list.update(cx, |l, cx| l.open_index(27, cx));
    frame(16, cx);
    let rest = tops(["row-1", "row-2", "row-3"], cx);
    act(&shell, "e", &[1], cx);
    assert_eq!(tops(["row-1", "row-2", "row-3"], cx), rest);
    frame(300, cx);
    assert_eq!(tops(["row-1", "row-2", "row-3"], cx), [None, rest[0], rest[1]]);
}

#[gpui_kit::test]
fn a_section_folds_to_its_active_row(cx: &mut TestAppContext) {
    let labels = "
        INSERT INTO labels (id, account_id, gmail_id, label_key, name, is_system)
        VALUES (1, 1, 'A', 'u:1:A', 'Alpha', 0), (2, 1, 'B', 'u:1:B', 'Beta', 0),
               (3, 1, 'C', 'u:1:C', 'Gamma', 0);";
    let (shell, cx) = shell_with(Preset::Tide, &format!("{MAIL}{labels}"), 0, cx);
    let state = shell.read_with(cx, |s, _| s.state.clone());
    state.update(cx, |s, cx| {
        s.labels = s.db.with(|c| read::list_labels(c, None)).unwrap();
        cx.notify();
    });
    cx.run_until_parked();
    let rows = |cx: &mut VisualTestContext| {
        ["nav-u:1:A-1", "nav-u:1:B-1", "nav-u:1:C-1"].map(|row| cx.debug_bounds(row).map(|b| b.top()))
    };
    let [Some(alpha), Some(beta), Some(gamma)] = rows(cx) else { panic!("{:?}", rows(cx)) };
    click_on("nav-u:1:B-1", cx);
    moving(cx);
    cx.run_until_parked();
    state.update(cx, |s, cx| s.toggle_section(Section::Labels, cx));
    cx.run_until_parked();
    assert_eq!(rows(cx), [Some(alpha), Some(beta), Some(gamma)]);
    frame(30, cx);
    let half = rows(cx)[1].unwrap();
    assert!(alpha < half && half < beta, "{alpha} {half} {beta}");
    frame(160, cx);
    assert_eq!(rows(cx), [None, Some(alpha), None]);
}

#[gpui_kit::test]
fn a_toast_goes_when_activity_used_its_undo(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    shell.update(cx, |s, cx| {
        s.state.update(cx, |_, cx| {
            let text = "Archived".into();
            cx.emit(StateEvent::ActionDone { text, action_ids: vec![7], offer: None });
        })
    });
    // The undo of another job leaves it.
    for (id, stays) in [(8, true), (7, false)] {
        shell.update(cx, |s, cx| s.state.update(cx, |s, cx| s.run_fix(Fix::Undo(vec![id]), cx)));
        // Before the engine answers: it does not know these actions.
        assert_eq!(shell.read_with(cx, |s, _| s.toast.is_some()), stays);
    }
}

#[gpui_kit::test]
fn appearance_keeps_its_view_on_top_and_esc_puts_the_settings_back(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    push(&shell, Overlay::Appearance { fonts: false }, cx);
    let view = shell.read_with(cx, |s, _| appearance(s));
    assert!(view.is_some());
    // Another Appearance overlay over it: the same view, with its draft.
    push(&shell, Overlay::Appearance { fonts: true }, cx);
    assert_eq!(shell.read_with(cx, |s, _| appearance(s)), view);
    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, cx| {
            s.close_overlay(&Overlay::Appearance { fonts: true }, cx);
            let changed = Settings { text_size: 150, ..s.settings.clone() };
            s.set_settings(changed, false, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(shell.read_with(cx, |s, _| appearance(s)), view);
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(&shell, cx), None);
    let size = shell.read_with(cx, |s, cx| s.state.read(cx).settings.text_size);
    assert_eq!(size, 100);
}

#[gpui_kit::test]
fn accounts_saves_a_typed_signature_when_it_closes(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    let signature = |cx: &VisualTestContext| {
        shell.read_with(cx, |s, cx| s.state.read(cx).accounts[0].signature.clone())
    };
    // Esc, then another overlay over it.
    for (text, over) in [("Ann", None), ("Bob ", Some(Overlay::Palette))] {
        push(&shell, Overlay::Accounts, cx);
        let before = signature(cx);
        shell.update_in(cx, |s, window, cx| {
            let Some(Open::Accounts(panel)) = &s.open else {
                panic!("Accounts is not open")
            };
            panel.update(cx, |p, cx| p.focus_signature(1, window, cx));
        });
        cx.simulate_input(text);
        // Not yet: the save waits for a pause in the typing.
        assert_eq!(signature(cx), before);
        match over {
            Some(overlay) => push(&shell, overlay, cx),
            None => cx.simulate_keystrokes("escape"),
        }
        assert_eq!(signature(cx), format!("{text}{before}").trim_end());
    }
}

/// Which of these buttons the accounts panel shows for account 1.
fn account_buttons(cx: &mut VisualTestContext) -> Vec<&'static str> {
    ["accounts-1-sign-in", "accounts-1-1 year", "accounts-1-2 years", "accounts-1-All mail"]
        .into_iter()
        .filter(|s| cx.debug_bounds(s).is_some())
        .map(|s| s.trim_start_matches("accounts-1-"))
        .collect()
}

#[gpui_kit::test]
fn accounts_offers_only_what_reaches_further_back(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_resize(size(px(1200.), px(900.)));
    push(&shell, Overlay::Accounts, cx);
    let now = tidemail_db::now_ms();
    let day = |n: i64| Some(now - n * 86_400_000);
    // No sync yet.
    assert_eq!(account_buttons(cx), Vec::<&str>::new());
    for (sync_from, signed_out, want) in [
        (day(180), false, vec!["1 year", "2 years", "All mail"]),
        (day(360), false, vec!["2 years", "All mail"]),
        (day(800), false, vec!["All mail"]),
        (None, false, vec![]),
        (day(180), true, vec!["sign-in"]),
    ] {
        shell.update(cx, |s, cx| {
            s.state.update(cx, |s, cx| {
                s.accounts[0].signed_out = signed_out;
                s.status.accounts =
                    vec![AccountSync { account_id: 1, sync_from, ..Default::default() }];
                cx.emit(StateEvent::StatusChanged);
            })
        });
        cx.run_until_parked();
        assert_eq!(account_buttons(cx), want, "{sync_from:?} {signed_out}");
    }
    click_on("accounts-done", cx);
    assert_eq!(shown(&shell, cx), None);
}

fn click_on(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Modifiers::none());
}

#[gpui_kit::test]
fn appearance_shows_a_pick_and_keeps_it_on_done(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    cx.simulate_resize(size(px(1200.), px(900.)));
    let settings =
        |cx: &VisualTestContext| shell.read_with(cx, |s, cx| s.state.read(cx).settings.clone());
    let before = settings(cx);
    push(&shell, Overlay::Appearance { fonts: false }, cx);
    // Its first dark theme after the layout's own colours, then the fonts.
    click_on("appearance-mode-2", cx);
    click_on("appearance-dark-1", cx);
    click_on("appearance-tab-1", cx);
    click_on("appearance-text-size-4", cx);
    let picked = Settings {
        theme: ThemePref::Dark,
        colors_dark: ColorChoice::Theme {
            name: ThemeId::ALL.into_iter().find(|t| t.is_dark()).unwrap(),
        },
        text_size: TEXT_SIZES[4],
        ..before.clone()
    };
    assert_eq!(settings(cx), picked);
    // The larger text can push the button out of the window.
    cx.simulate_resize(size(px(1800.), px(1400.)));
    click_on("appearance-cancel", cx);
    assert_eq!((settings(cx), shown(&shell, cx)), (before, None));

    push(&shell, Overlay::Appearance { fonts: false }, cx);
    click_on("appearance-mode-2", cx);
    // A pick for the light mode, while dark stays the choice.
    click_on("appearance-light-1", cx);
    click_on("appearance-done", cx);
    assert_eq!(shown(&shell, cx), None);
    let kept = settings(cx);
    assert_eq!((kept.theme, kept.colors_dark), (ThemePref::Dark, ColorChoice::Preset));
    assert!(matches!(kept.colors_light, ColorChoice::Theme { name } if !name.is_dark()));
}

/// The current thread, and whether the reader is on screen.
fn current(shell: &Entity<Shell>, cx: &VisualTestContext) -> (Option<i64>, bool) {
    shell.read_with(cx, |s, cx| {
        let s = s.state.read(cx);
        (s.selected, s.reading)
    })
}

/// Press each key and compare the current thread after it.
fn walk(shell: &Entity<Shell>, steps: &[(&str, i64, bool)], cx: &mut VisualTestContext) {
    for (i, (key, id, reading)) in steps.iter().enumerate() {
        cx.simulate_keystrokes(key);
        assert_eq!(current(shell, cx), (Some(*id), *reading), "step {i}: {key}");
    }
}

fn clear(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    shell.update(cx, |s, cx| s.state.update(cx, |s, cx| s.clear_selection(cx)));
    cx.run_until_parked();
    assert_eq!(current(shell, cx), (None, false));
}

#[gpui_kit::test]
fn list_keys_open_threads_in_tide(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    assert_eq!(current(&shell, cx), (None, false));
    walk(
        &shell,
        &[
            ("j", 4, true),
            ("k", 4, true),
            ("j", 3, true),
            ("j", 2, true),
            ("j", 1, true),
            ("j", 1, true),
            ("k", 2, true),
            ("enter", 2, true),
        ],
        cx,
    );
    // Nothing selected: each key takes the first thread.
    for key in ["j", "k", "enter"] {
        clear(&shell, cx);
        walk(&shell, &[(key, 4, true)], cx);
    }
}

#[gpui_kit::test]
fn list_keys_open_only_while_reading_in_command(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Command, cx);
    walk(
        &shell,
        &[
            ("k", 4, false),
            ("j", 3, false),
            ("enter", 3, true),
            ("j", 2, true),
            ("escape", 2, false),
            ("j", 1, false),
            ("j", 1, false),
            ("k", 2, false),
        ],
        cx,
    );
    for (key, reading) in [("j", false), ("k", false), ("enter", true)] {
        clear(&shell, cx);
        walk(&shell, &[(key, 4, reading)], cx);
    }
}

/// `e` goes to the next mail, and opens it only if a mail was open.
#[gpui_kit::test]
fn archive_stays_on_the_list_in_command(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Command, cx);
    moving(cx);
    cx.simulate_keystrokes("j");
    let rest = tops(["row-4", "row-3"], cx);
    act(&shell, "e", &[4], cx);
    assert_eq!(current(&shell, cx), (Some(3), false));
    // The row leaves in view.
    assert_eq!(tops(["row-4", "row-3"], cx), rest);
    frame(300, cx);
    assert_eq!(tops(["row-4", "row-3"], cx), [None, rest[0]]);
    cx.simulate_keystrokes("enter");
    act(&shell, "e", &[3], cx);
    assert_eq!(current(&shell, cx), (Some(2), true));
}

/// Threads in Main: `today` of today and `yesterday` of the day before. Ids go
/// up with the date.
fn two_days(today: i64, yesterday: i64) -> String {
    let noon = |back| {
        let day = Local::now().date_naive() - Days::new(back);
        let noon = day.and_hms_opt(12, 0, 0).unwrap().and_local_timezone(Local);
        noon.unwrap().timestamp_millis()
    };
    let mut mail = MAIL.split("INSERT INTO threads").next().unwrap().to_string();
    for id in 1..=today + yesterday {
        let date = id + if id > yesterday { noon(0) } else { noon(1) };
        mail += &format!(
            "INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                                  message_count, unread_count, has_attachment, is_starred)
             VALUES ({id}, 1, 't{id}', {date}, 'Zebra', '', 'Bob', 1, 0, 0, 0);"
        );
    }
    mail + &MAIL[MAIL.find("INSERT INTO thread_labels").unwrap()..]
}

fn top_and_bottom(selector: &'static str, cx: &mut VisualTestContext) -> Option<(f32, f32)> {
    let b = cx.debug_bounds(selector)?;
    Some((b.top().into(), b.bottom().into()))
}

#[gpui_kit::test]
fn day_headings_stand_over_the_rows_of_tide_only(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Tide, &two_days(13, 1), 0, cx);
    cx.update(|window, _| {
        window.set_rem_size(px(ui::REM));
        window.refresh();
    });
    cx.simulate_resize(size(px(1200.), px(1200.)));
    cx.run_until_parked();
    let top = |s, cx: &mut VisualTestContext| top_and_bottom(s, cx).map(|b| b.0);
    let bottom = |s, cx: &mut VisualTestContext| top_and_bottom(s, cx).map(|b| b.1);
    assert!(bottom("heading-Today", cx).is_some());
    assert_eq!(bottom("heading-Today", cx), top("row-14", cx));
    assert_eq!(bottom("row-14", cx), top("row-13", cx));
    assert_eq!(bottom("row-2", cx), top("heading-Yesterday", cx));
    assert_eq!(bottom("heading-Yesterday", cx), top("row-1", cx));

    // The only mail of a day leaves with its heading, and the next one opens.
    click(1, cx);
    cx.simulate_keystrokes("e");
    // As the engine reports it.
    shell.update(cx, |s, cx| {
        s.state.update(cx, |_, cx| {
            cx.emit(StateEvent::DataChanged { thread_ids: vec![1], label_keys: vec![] })
        })
    });
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();
    assert_eq!(top("heading-Yesterday", cx), None);
    assert_eq!(current(&shell, cx), (Some(2), true));

    // The results are in the order of the search, and Command has short rows.
    search(&shell, cx);
    assert!(top("row-14", cx).is_some());
    assert_eq!(top("heading-Today", cx), None);
    cx.simulate_keystrokes("escape");
    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, cx| {
            s.settings.preset = Preset::Command;
            cx.emit(StateEvent::SettingsChanged);
            s.close_reader(cx);
        })
    });
    cx.run_until_parked();
    assert!(top("row-14", cx).is_some());
    assert_eq!(top("heading-Today", cx), None);
}

/// Down over two pages and up again: the row is in sight, and so is the heading
/// of the first row of a day.
#[gpui_kit::test]
fn j_and_k_keep_the_row_and_its_heading_in_sight(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Tide, &two_days(13, 97), 0, cx);
    cx.update(|window, _| window.set_rem_size(px(ui::REM)));
    cx.simulate_resize(size(px(1200.), px(700.)));
    cx.run_until_parked();
    let list = shell.read_with(cx, |s, cx| s.list.read(cx).scroll().bounds());
    assert!(list.size.height > px(400.));
    let check = |id: i64, cx: &mut VisualTestContext| {
        assert_eq!(current(&shell, cx), (Some(id), true));
        let sight = |b: Option<gpui_kit::Bounds<gpui_kit::Pixels>>| {
            b.is_some_and(|b| b.top() >= list.top() - px(0.1) && b.bottom() <= list.bottom() + px(0.1))
        };
        let row: &'static str = Box::leak(format!("row-{id}").into_boxed_str());
        assert!(sight(cx.debug_bounds(row)), "{row}");
        match id {
            110 => assert!(sight(cx.debug_bounds("heading-Today"))),
            97 => assert!(sight(cx.debug_bounds("heading-Yesterday"))),
            _ => {}
        }
    };
    for id in (1..=110).rev() {
        cx.simulate_keystrokes("j");
        check(id, cx);
    }
    for id in 2..=110 {
        cx.simulate_keystrokes("k");
        check(id, cx);
    }
}

/// Command does not draw the list while a mail is open; the list still follows.
#[gpui_kit::test]
fn the_list_follows_the_keys_after_a_switch_to_command(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Tide, &two_days(13, 97), 0, cx);
    cx.simulate_resize(size(px(1200.), px(700.)));
    cx.simulate_keystrokes("j");
    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, cx| {
            s.settings.preset = Preset::Command;
            cx.emit(StateEvent::SettingsChanged);
        })
    });
    cx.run_until_parked();
    for _ in 0..60 {
        cx.simulate_keystrokes("j");
    }
    assert_eq!(current(&shell, cx), (Some(50), true));
    assert!(cx.debug_bounds("row-50").is_none());
    cx.simulate_keystrokes("escape");
    assert_eq!(current(&shell, cx), (Some(50), false));
    let list = shell.read_with(cx, |s, cx| s.list.read(cx).scroll().bounds());
    let row = cx.debug_bounds("row-50").expect("row drawn");
    assert!(row.top() >= list.top() && row.bottom() <= list.bottom() + px(0.1));
}

/// Search for "zebra" and put the focus back on the shell, as a click does.
fn search(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("/");
    cx.simulate_input("zebra");
    cx.run_until_parked();
    shell.update_in(cx, |s, window, cx| s.focus.focus(window, cx));
    cx.run_until_parked();
    assert!(shell.read_with(cx, |s, cx| s.results(cx).is_some()));
}

#[gpui_kit::test]
fn result_keys_open_threads_in_tide(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    // Thread 4 is no result: the keys start at the first one.
    walk(&shell, &[("j", 4, true)], cx);
    search(&shell, cx);
    walk(
        &shell,
        &[
            ("j", 3, true),
            ("k", 3, true),
            ("j", 2, true),
            ("j", 1, true),
            ("j", 1, true),
            ("k", 2, true),
            ("enter", 2, true),
        ],
        cx,
    );
    for key in ["j", "k", "enter"] {
        clear(&shell, cx);
        walk(&shell, &[(key, 3, true)], cx);
    }
}

#[gpui_kit::test]
fn result_keys_open_only_while_reading_in_command(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Command, cx);
    search(&shell, cx);
    walk(
        &shell,
        &[
            ("k", 3, false),
            ("j", 2, false),
            ("enter", 2, true),
            ("j", 1, true),
            ("j", 1, true),
        ],
        cx,
    );
    for (key, reading) in [("j", false), ("k", false), ("enter", true)] {
        clear(&shell, cx);
        walk(&shell, &[(key, 3, reading)], cx);
    }
}

/// Command draws no reader before a result opens: the mail and the words of the
/// search reach it in one frame.
#[gpui_kit::test]
fn a_result_opens_at_its_top_with_the_quote_that_has_the_word(cx: &mut TestAppContext) {
    let text = format!("{}On Tuesday, Ann wrote:\n> A zebra?", "Noon works.\n".repeat(200));
    let mail = format!(
        "{MAIL} INSERT INTO bodies (message_id, text, sanitizer_version) VALUES (3, '{text}', 1);"
    );
    let (shell, cx) = shell_with(Preset::Command, &mail, 0, cx);
    search(&shell, cx);
    walk(&shell, &[("j", 3, false), ("enter", 3, true)], cx);
    shell.read_with(cx, |s, cx| {
        let text = s.reader.read(cx).text();
        assert!(text.quote().is_some_and(|(_, open)| open));
        assert_eq!(text.top(cx), px(0.));
    });
}

fn go_drafts(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    let nav = Nav {
        view: View { label_key: DRAFT.into(), account_id: None },
        title: "Drafts".into(),
    };
    shell.update(cx, |s, cx| s.state.update(cx, |s, cx| s.navigate(nav, cx)));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn draft_keys_select_and_enter_opens_compose(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Tide, MAIL, 3, cx);
    let ids: Vec<i64> = shell.read_with(cx, |s, cx| {
        let rows = s.state.read(cx).db.with(|c| read::list_drafts(c, None)).unwrap();
        rows.into_iter().map(|r| r.id).collect()
    });
    let [a, b, c] = ids[..] else { panic!("{ids:?}") };
    let selected = |cx: &VisualTestContext| {
        shell.read_with(cx, |s, cx: &App| s.drafts.read(cx).current())
    };
    go_drafts(&shell, cx);
    assert_eq!(selected(cx), None);
    for (key, id) in [("k", a), ("k", a), ("j", b), ("j", c), ("j", c), ("k", b)] {
        cx.simulate_keystrokes(key);
        assert_eq!(selected(cx), Some(id), "{key}");
    }
    // j and k do not open a draft, nor touch the thread list.
    assert!(shell.read_with(cx, |s, _| s.compose().is_none()));
    assert_eq!(current(&shell, cx), (None, false));
    let key_of = |id: i64, cx: &VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            s.state.read(cx).engine.open_draft(id).unwrap().unwrap().draft_key
        })
    };
    let open = |cx: &VisualTestContext| {
        shell.read_with(cx, |s, cx| s.compose().map(|c| c.read(cx).draft_key().to_owned()))
    };
    cx.simulate_keystrokes("enter");
    assert_eq!(open(cx), Some(key_of(b, cx)));
}

#[gpui_kit::test]
fn enter_opens_the_first_draft_when_none_is_selected(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Command, MAIL, 2, cx);
    go_drafts(&shell, cx);
    cx.simulate_keystrokes("enter");
    let first = shell.read_with(cx, |s, cx| {
        let s = s.state.read(cx);
        let rows = s.db.with(|c| read::list_drafts(c, None)).unwrap();
        s.engine.open_draft(rows[0].id).unwrap().unwrap().draft_key
    });
    let open = shell.read_with(cx, |s, cx| s.compose().map(|c| c.read(cx).draft_key().to_owned()));
    assert_eq!(open, Some(first));
}

#[gpui_kit::test]
fn list_keys_do_nothing_in_an_empty_list(cx: &mut TestAppContext) {
    let account = "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'a@x.io', '#1', 0);";
    let (shell, cx) = shell_with(Preset::Tide, account, 0, cx);
    for drafts in [false, true] {
        if drafts {
            go_drafts(&shell, cx);
        }
        cx.simulate_keystrokes("j k enter");
        assert_eq!(current(&shell, cx), (None, false));
        assert!(shell.read_with(cx, |s, _| s.compose().is_none()));
    }
}

/// The engine's report on the account; `synced`: its first sync is done.
fn report(shell: &Entity<Shell>, synced: bool, cx: &mut VisualTestContext) {
    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, cx| {
            s.status.accounts = vec![AccountSync {
                account_id: 1,
                last_sync_at: synced.then_some(1),
                ..Default::default()
            }];
            cx.emit(StateEvent::StatusChanged);
        })
    });
    cx.run_until_parked();
}

/// The mail of [`MAIL`] with no thread in Main.
fn clear_main() -> &'static str {
    MAIL.split("INSERT INTO thread_labels").next().unwrap()
}

#[gpui_kit::test]
fn an_empty_inbox_is_calm_and_leads_to_the_next_unread_group(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Tide, clear_main(), 0, cx);
    let label = |cx: &VisualTestContext| {
        shell.read_with(cx, |s, cx| s.state.read(cx).nav.view.label_key.clone())
    };
    // Nothing is clear before the mail is here.
    assert!(cx.debug_bounds("calm").is_none());
    report(&shell, false, cx);
    assert!(cx.debug_bounds("calm").is_none());
    report(&shell, true, cx);
    assert!(cx.debug_bounds("calm").is_some());
    assert!(cx.debug_bounds("calm-next").is_none(), "no group has unread mail");

    shell.update(cx, |s, cx| {
        s.state.update(cx, |s, cx| {
            s.unread = vec![UnreadCount {
                label_key: InboxGroup::Bulk.key().into(),
                account_id: 1,
                count: 2,
            }];
            cx.emit(StateEvent::SidebarChanged);
        })
    });
    cx.run_until_parked();
    click_on("calm-next", cx);
    cx.run_until_parked();
    assert_eq!(label(cx), InboxGroup::Bulk.key());

    // It settles once.
    moving(cx);
    cx.simulate_keystrokes("1");
    for _ in 0..3 {
        assert!(frame(400, cx));
    }
    frame(400, cx);
    assert!(!frame(16, cx));

    // An empty list that is no inbox group keeps its plain text.
    go_drafts(&shell, cx);
    assert!(cx.debug_bounds("calm").is_none());
    assert_eq!(shell.read_with(cx, |s, cx| s.sheet_text(cx)), "Nothing here");
}

/// Command does not draw the list meanwhile; new mail still brings it back.
#[gpui_kit::test]
fn new_mail_ends_the_calm(cx: &mut TestAppContext) {
    for preset in [Preset::Tide, Preset::Command] {
        let (shell, cx) = shell_with(preset, clear_main(), 0, cx);
        report(&shell, true, cx);
        assert!(cx.debug_bounds("calm").is_some());
        shell.update(cx, |s, cx| {
            s.state.update(cx, |s, cx| {
                let label = "INSERT INTO thread_labels (label_key, last_date, thread_id, account_id)
                             VALUES ('INBOX/main', 4, 4, 1);";
                s.db.with(|c| c.execute_batch(label)).unwrap();
                cx.emit(StateEvent::DataChanged { thread_ids: vec![], label_keys: vec![] });
            })
        });
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
        assert!(cx.debug_bounds("calm").is_none(), "{preset:?}");
        assert!(cx.debug_bounds("row-4").is_some(), "{preset:?}");
    }
}

#[gpui_kit::test]
fn the_sheet_says_what_to_do_in_a_search(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    let text = |cx: &VisualTestContext| shell.read_with(cx, |s, cx| s.sheet_text(cx));
    assert_eq!(text(cx), "Select a thread");
    search(&shell, cx);
    assert_eq!(text(cx), "Pick a result");
    cx.simulate_keystrokes("/");
    cx.simulate_input("quagga");
    cx.run_until_parked();
    assert_eq!(text(cx), "No mail matches");
}

/// Click the row of a thread (or a draft).
fn click(id: i64, cx: &mut VisualTestContext) {
    let selector: &'static str = format!("row-{id}").leak();
    let bounds = cx.debug_bounds(selector).expect("row drawn");
    cx.simulate_click(bounds.center(), Modifiers::none());
}

#[gpui_kit::test]
fn a_click_opens_the_thread_of_the_row(cx: &mut TestAppContext) {
    let (shell, cx) = shell(Preset::Tide, cx);
    click(2, cx);
    assert_eq!(current(&shell, cx), (Some(2), true));
    search(&shell, cx);
    click(3, cx);
    assert_eq!(current(&shell, cx), (Some(3), true));
}

#[gpui_kit::test]
fn a_click_downloads_the_attachment(cx: &mut TestAppContext) {
    // The engine answers from its own thread, with an error: no account here.
    cx.executor().allow_parking();
    let mail = format!(
        "{MAIL}
        UPDATE messages SET has_attachment = 1 WHERE id = 4;
        INSERT INTO attachments (id, message_id, part_id, filename, mime_type, size, is_inline)
        VALUES (7, 4, '1', 'plan.pdf', 'application/pdf', 3, 0),
               (8, 4, '2', 'logo.png', 'image/png', 3, 1);"
    );
    let (shell, cx) = shell_with(Preset::Tide, &mail, 0, cx);
    click(4, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("attachment-8").is_none(), "part of the mail's text");
    assert!(cx.debug_bounds("download").is_none());
    // Not after the click: the engine can answer before the next frame.
    let state = shell.read_with(cx, |s, _| s.state.clone());
    let downloads = |list: Vec<Download>, cx: &mut VisualTestContext| {
        state.update(cx, |s, cx| {
            let sync = AccountSync { account_id: 1, ..Default::default() };
            s.downloads = list;
            s.on_status(SyncStatus { accounts: vec![sync], ..Default::default() }, cx);
        });
        cx.run_until_parked();
        cx.debug_bounds("download").is_some()
    };
    assert!(downloads(vec![Download { id: 7, ..Default::default() }], cx));
    assert!(!downloads(Vec::new(), cx));
    let started = Rc::new(Cell::new(false));
    let seen = started.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&state, move |state, _, cx| {
            seen.set(seen.get() || state.read(cx).downloads.iter().any(|d| d.id == 7));
        })
    });
    let card = cx.debug_bounds("attachment-7").expect("attachment drawn");
    cx.simulate_click(card.center(), Modifiers::none());
    assert!(started.get());
}

#[gpui_kit::test]
fn a_click_opens_the_draft_of_the_row(cx: &mut TestAppContext) {
    let (shell, cx) = shell_with(Preset::Tide, MAIL, 2, cx);
    go_drafts(&shell, cx);
    let id = shell.read_with(cx, |s, cx| {
        s.state.read(cx).db.with(|c| read::list_drafts(c, None)).unwrap()[1].id
    });
    click(id, cx);
    let selected = shell.read_with(cx, |s, cx: &App| s.drafts.read(cx).current());
    assert_eq!(selected, Some(id));
    assert!(shell.read_with(cx, |s, _| s.compose().is_some()));
}
