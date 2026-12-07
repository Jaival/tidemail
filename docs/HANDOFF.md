# Tidemail handoff

## Phase 0 status

- Rust workspace, SQLite schema/migrations and indexed read queries are in place. Migrations refuse a database newer than the build.
- `fakegen` creates a reproducible 3-account mailbox with 50,000 messages and hostile HTML fixtures.
- Tauri 2 app shell, tauri-specta command/event registration, tray, hide-on-close, single-instance handling and first-paint reveal are wired.
- The main window is built in `setup` with `on_navigation` / `on_new_window`: non-app URLs are cancelled and `http`/`https`/`mailto` open in the default app.
- The `tidemail-cid` scheme is registered and serves `inline_blobs` at `http://tidemail-cid.localhost/<message_id>/<percent-encoded cid>` (`tidemail_render::CID_ORIGIN`). The app CSP allows it, `https:` images and `data:` fonts, because the reader's srcdoc iframe inherits the app CSP.
- DB commands run off the main thread (`#[tauri::command(async)]`).
- React/Vite/Tailwind skeleton in `src/features/{shell,list,theme}` and `src/lib`; `reader` and `search` folders are reserved. System-following dark/light theme on `:root`. The list pages through the inbox with keyset cursors (100 rows per call).
- `bun run bench` runs both parts: the Rust bench and the E2E bench (`e2e/bench.ts`).
- The CLI accepts `--db <path>`; default is `%LOCALAPPDATA%\Tidemail\mail.db`.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `bun run lint`, `bun run typecheck` (`tsc -b`), `bun run build` pass.

### Bench (bench.db, 2026-11-02)

| Metric | Result | Budget |
|---|---|---|
| open db + first inbox page (Rust) | 4.0 ms | 100 ms |
| list page p95 (Rust) | 0.18 ms | 10 ms |
| thread open + body p95 (Rust) | 0.16 ms | 15 ms |
| search, action write | SKIP (Phase 1) | |
| **cold launch, worst of 3 (E2E)** | **705 ms (543–705) FAIL** | 400 ms |
| scroll dropped frames (E2E) | 0 / 600 | ≤ 2 % |
| scroll blank frames (E2E) | 0 | 0 |
| j/k open to paint | SKIP (needs reader) | 50 ms |

Cold launch breakdown: process start to page navigation start is about 390–460 ms (WebView2 environment start; the CDP debug port adds some). Navigation to first paint is about 175 ms, with about 60 ms between script load and the first `list_threads` call. Cold launch is measured from the start of `run()`, not from process creation.

## Phase 1 status (branch `phase1`, not pushed)

- Five agents built renderer, search, UI shell, Gmail sign-in/client and sync engine on `phase1-<area>` branches; all merged into `phase1` in spec order. Per-area notes: `docs/handoff/{renderer,search,shell,gmail,sync}.md`.
- Applied by the main thread: `set_sender_images` and `open_attachment` IPC commands; migration 0002 (`threads(last_date DESC, id DESC)` for search); sync saves attachments through `tidemail_render::save_attachment_in` (Mark-of-the-Web); `src-tauri/src/gmail_adapter.rs` maps `tidemail_gmail` to the sync traits (`GmailApi`, `GmailProvider`), and the engine starts with it. `config.toml` is read lazily on first sign-in/API call, so the app runs on `bench.db` without it.
- `cargo test --workspace`, clippy `-D warnings`, `bun run lint`, `bun run typecheck`, `bun run build` pass.
- Not checked: the UI in a running app by a person (only build checks and the E2E bench), Credential Manager writes (`keyring` 4.x), anything against real Gmail.

### Bench (bench.db, 2026-11-02, after the Phase 1 merge)

| Metric | Result | Budget |
|---|---|---|
| open db + first inbox page (Rust) | 32.6 ms (includes migration 0002 on first open) | 100 ms |
| list page p95 (Rust) | 0.16 ms | 10 ms |
| thread open + body p95 (Rust) | 1.08 ms | 15 ms |
| search per keystroke p95 (Rust) | 11.3 ms (max 73.5 ms) | 30 ms |
| action write p95 (Rust, local) | 0.72 ms | 16 ms |
| **cold launch, worst of 3 (E2E)** | **538 ms (433–538) FAIL** | 400 ms |
| scroll dropped / blank frames (E2E) | 0 / 600, 0 | ≤ 2 %, 0 |
| j/k open to paint p95 (E2E) | 7 ms (reader header; iframe paint not awaited) | 50 ms |

### Phase 1 gaps closed (2026-11-02)

- Prefetch: opening a thread calls `prefetch_threads` for the next N threads in the list (N = 5 / 10 / 20 / 25 / 50, default 10, set in the Ctrl+K palette, stored in `localStorage` `tidemail.prefetch`). `prefetch_threads` replaced the unused `prefetch_bodies` IPC command; engine prefetch queue is 512 ids.
- "Move to…" (`v`, also in the palette): picks a user label of the thread's account; the action adds it and removes `INBOX` in one `threads.modify`.
- Re-sanitize job: each account loop, after backfill and the body pass, refetches (`format=full`) bodies with `sanitizer_version < SANITIZER_VERSION`, newest first, 50 per batch, and stores them sanitized again (FTS refreshed). Migration 0003 indexes `bodies(sanitizer_version)`.
- Known gaps per area are listed in each `docs/handoff/<area>.md`.

## UI switch to GPUI (2026-11-06)

- Decision and startup findings: `docs/adr/0001-native-ui-with-gpui.md`. `docs/SPEC.md` is updated.
- `phase1` was fast-forwarded into local `main` (`a8cf15e`, not pushed). Work continues on branch `gpui`.
- Pins: `gpui-kit =0.9.0` (`gpui-component` 0.9.0, `gpui-pre` 0.3.11), `gpui-webview =0.9.0` (`lb-wry` 0.53.3), `tray-icon =0.26.1`.
- `vendor/gpui-pre-windows`: stock 0.3.11 plus `vendor/gpui-pre-windows-parallel-dx.patch` (DirectX devices on a thread during DirectWrite start) and `vendor/gpui-pre-windows-dcomp-not-topmost.patch` (1G-B: DirectComposition target not topmost, so the reader WebView2 child window draws above GPUI). Re-apply both on upgrade.

## Phase 1G-A status (branch `gpui`)

- Removed: `src-tauri/`, `src/`, `e2e/`, `scripts/bench.ts`, all JS tooling, `specta` derives in `tidemail-db`. `View` derives `PartialEq, Eq`.
- `crates/app` (binary `tidemail`):
  - `main.rs`: args (`--db`, `--bench <report.json>`), single instance, preload thread (DB open + accounts + labels + first inbox page + `Engine::start_with`) running while GPUI starts, window (cloaked until frame 1), hide on close, tray, event loop.
  - `single_instance.rs` (mutex + pipe, per database path), `tray.rs`, `win.rs` (HWND, cloak, show/hide, process start time), `events.rs` (`AppEvent` channel; `EventTx` is the sync `Notifier`), `data.rs` (`Db` read pool on the background executor, `Preload`), `settings.rs` (`settings.json` next to the DB: theme, prefetch), `theme.rs`, `format.rs`, `gmail_adapter.rs` (moved from `src-tauri`, opener is `tidemail_gmail::open_in_browser`).
  - `actions.rs`: every action, default keys, `SHORTCUTS` table for the palette. Key context `Tidemail` on the shell root.
  - `state.rs`: `AppState` entity + `StateEvent` (frozen for 1G-B, see below).
  - `features/shell`: title bar (search slot), sidebar (unified mailboxes, accounts with sub-mailboxes, user labels, status line), 3 panes. Handles j/k/Enter/g i/e/#/s/u.
  - `features/list`: `uniform_list`, 64 px rows, account dots in unified views, keyset paging (100 rows, loads 30 rows ahead), refresh once per burst of `DataChanged`, opens the next row when the opened thread leaves the view, prefetch of the next N threads on open.
  - `features/reader`: stub (native subject + per-message sender/date/snippet). `features/search`: title-bar slot stub. `features/status`: one-line stub. `features/palette`: empty.
  - `bench.rs`: `--bench` runs 100 j/k steps (press until `Reader::shown()` equals the opened thread), then 600 scroll frames (192 px per frame), writes JSON, quits.
- `crates/bench`: new `bench-all` bin (Rust bench, then 3 app launches on DB copies in `%TEMP%\tidemail-bench`).
- Checked by hand (scripted): window paints, j opens rows and marks them read, close hides (process stays), second launch exits in ~40 ms and shows the first window, title-bar controls render (needs `with_assets`).
- `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --release` pass.
- `#[allow(dead_code)]` on `mod actions/format/settings/state` in `main.rs`: API waiting for 1G-B. Remove when 1G-B lands.

### Bench (bench.db, 2026-11-06, two runs)

| Metric | Result | Budget |
|---|---|---|
| open db + first inbox page (Rust) | 28 ms | 100 ms |
| list page p95 (Rust) | 0.10–0.46 ms | 10 ms |
| thread open + body p95 (Rust) | 0.13–1.57 ms | 15 ms |
| search per keystroke p95 (Rust) | 11.1–14.9 ms | 30 ms |
| action write p95 (Rust, local) | 0.48–0.93 ms | 16 ms |
| **cold launch, worst of 3 (app)** | **281 / 297 ms** (256–297) | 400 ms (target 300) |
| j/k open to paint p95 (app, reader stub) | 4.4 ms | 50 ms |
| scroll dropped / blank frames (app) | 0–4 / 1800, 0 | ≤ 2 %, 0 |

The first launch after a fresh build measured 546 ms once (new exe: disk cache, Defender scan); repeated runs stay under 300 ms.

## Frozen for Phase 1G-B

- `AppState` fields: `db`, `engine`, `accounts`, `labels`, `unread`, `nav`, `selected`, `reading`, `status`, `settings`. Methods: `navigate`, `select`, `open`, `close_reader`, `clear_selection`, `spec`, `unread(view)`, `apply(kind, ids, Some(text))` (emits `ActionDone { text, action_ids }` / `ActionFailed`), `undo`, `prefetch`, `push_overlay` / `close_overlay` / `overlay_open` / `top_overlay`, `set_theme`, `set_preset(preset, window, cx)`, `set_prefetch`.
- `StateEvent`: `NavChanged`, `SelectionChanged`, `ReadingChanged`, `DataChanged`, `AccountsChanged`, `StatusChanged`, `OverlaysChanged`, `SettingsChanged`, `ActionDone`, `ActionFailed`.
- `Overlay`: `Palette`, `LabelPicker`, `MovePicker`, `GoPicker`, `Toast`.
- `actions.rs` action list and key context. `ThreadList::{rows, current, open_index, open_current, select_next, select_prev, row_height}`. `PresetSpec`, `theme::colors(cx)`, `ui.rs` primitives. `Reader::shown()` (bench contract).
- Changes to these go in a "Requests" section of this file; the main thread applies them.

## UI presets (decided 2026-11-11, built in 1G-U1)

Decision: `docs/adr/0002-layout-presets.md`. Three presets (Tide default, Command, Paper), each with dark + light palettes, chosen in the palette. `docs/SPEC.md` is updated. Mockups were shown in the planning thread only; the ADR table is the reference.

## Phase 1G-U1 (main thread, before 1G-B): done 2026-11-19

Order matters: each step builds and passes clippy on its own.

1. **Contract.** `preset.rs` (`Preset`, `PresetSpec`, the three specs). `Settings::preset` (default Tide). `AppState`: `reading`, `select`, `close_reader`, `set_preset`; `open` sets `reading`. `StateEvent::ReadingChanged`, `Overlay::GoPicker`, actions `GoLabel` (`g l`) and `CloseReader` (`Esc` while reading). `--preset <name>` in `main.rs`.
2. **Theme.** `theme.rs`: `Palette` per preset and mode, written over the `gpui-component` `Theme` global after `Theme::change`. Check first that 0.9.0 lets the colours be set; if not, read colours from our own global. Font: Segoe UI Variable, 13 px base; Paper uses Georgia for subject and list title.
3. **`ui.rs`.** Icon button, key hint, chip, avatar (initial + colour from a hash of the sender), section heading. Icons from the `gpui-component` set; drop the `▣ ☆ ↗ ◇` glyphs.
4. **Navigation.** `features/shell/nav.rs`: `items()` model. New `read::unread_counts` in `crates/db` (per `label_key`, unified and per account; check with `EXPLAIN QUERY PLAN`), reloaded once per `DataChanged` burst. Renderers: `sidebar.rs` (exists), `tabs.rs`, `rail.rs`. Remove the "Compose (Phase 3)" box.
5. **Rows.** `features/list/row.rs`: `two_line`, `one_line`, `three_line`. `ROW_HEIGHT` becomes `spec.row_height`. No row borders; selected row is a tinted, rounded fill; unread is an accent dot + bold; account colour is a 2 px rail in unified views. `select_next` / `select_prev` call `open` or `select` per the ADR.
6. **Shell.** Layout from `spec.nav` and `spec.reader`. List header (view title + unread count) in Tide and Paper. Command: hint bar, reader shown only while `reading`. Pane widths: Tide 208 / 400 / rest; Paper 44 / 320 / rest.
7. **Bench.** `--bench` honours the preset: scroll step is 3 rows of the active preset; Command presses Enter once before the j/k steps. `bench-all` loops the three presets.
8. Checks: clippy, tests, release build, `bench-all`. Watch cold launch (font and icon assets); budget has about 100 ms of margin.

Until the commands agent adds the palette entry, switch presets with `--preset` or `settings.json` (`"preset": "tide" | "command" | "paper"`).

### 1G-U1 progress (2026-11-19)

1. Contract: done. `preset.rs` (`Preset`, `PresetSpec` with pane widths, `display_font: Option`), `Settings::preset`, `AppState::{reading, spec, select, close_reader, set_preset}`, `open` sets `reading`, `navigate` / `clear_selection` close the reader. `StateEvent::ReadingChanged`, `Overlay::GoPicker`, actions `GoLabel` (`g l`, not handled until the commands agent builds the picker) and `CloseReader` (`escape` in context `Tidemail && reading`; the shell root adds `reading`). `ThreadList::open_current` (Enter). `--preset <name>` overrides the setting for the run (it is saved only if another setting changes).
2. Theme: done. `gpui-component` 0.9.0 lets every colour be set (`Theme::update` after `Theme::change`). `theme::Palette` (hex) per preset and mode lives in `PresetSpec::{dark, light}`; `theme::apply(pref, preset, window, cx)` writes it over the component theme and sets the `theme::Colors` global (selection tint, hover, `paper` / `paper_fg` for mail bodies). `set_preset` takes `window` and re-applies the theme. Font `Segoe UI Variable Text`, 13 px on the shell root (the window rem stays 16 px: `base::Root` does not set it, so `ui::TEXT_*` are px).
3. `ui.rs`: done. `icon`, `icon_button` (tooltip), `key_hint`, `chip`, `count`, `avatar` (FNV hue), `heading`, `dot`. `assets.rs` adds Lucide `archive, arrow-left, file-pen-line, folder-input, mail, send, tag, trash, x` (in `crates/app/assets/icons`, ISC licence) over the `gpui-kit` default set. Sidebar glyphs replaced by icons.

4. Navigation: done. `features/shell/nav.rs` (`items()`, `MAILBOXES`, `toggle_account` for account dots: filters the current view to one account, again to unfilter). `read::unread_counts` in `crates/db` with migration 0004 (partial index `threads(id) WHERE unread_count > 0`; `CROSS JOIN` fixes the join order, test checks the plan). Loaded in the preload and reloaded with accounts/labels once per `DataChanged` burst. Counts shown for Inbox and user labels only. `sidebar.rs` (208 px, no Compose box, status line at the bottom), `tabs.rs` (title bar: mailbox tabs, account dots, `g l` hint), `rail.rs` (44 px icons with an unread dot, account dots).
5. Rows: done. `features/list/row.rs`: `two_line` (Tide), `one_line` (Command), `three_line` (Paper, avatar, subject in Georgia). Inset rounded selection fill, no borders, accent unread dot + semibold, 2 px account rail in unified views. `ROW_HEIGHT` removed; height from the spec.
6. Shell: done. Tide: sidebar / list 400 / reader. Paper: rail / list 320 (search slot on top, status line at the bottom) / reader. Command: tabs + search in the title bar, list or reader full width, hint bar with status at the bottom. List header (title + "N unread") in Tide and Paper. `search::slot` now fills its container (title bar gives it 360 px).
7. Bench: done. `bench-all` runs 3 launches per preset with `--preset`; scroll step is 3 rows of the preset; Command opens the first thread before the j/k steps and closes the reader before scrolling.
8. Checks: clippy `-D warnings`, `cargo test --workspace`, release build, `bench-all` pass (2026-11-19, table below). Checked by screenshot: Tide dark, Command light/dark (list, reading after Enter, back after Esc), Paper light/dark.

Not done in 1G-U1: `GoLabel` / `GoPicker` (the commands agent builds the picker; until then tabs and the rail reach labels only through account filtering), `ui::icon_button` and `ui::chip` are unused until the reader agent adds the toolbar (`#[allow(dead_code)]` on each).

### Bench (bench.db, 2026-11-19, after 1G-U1, second run on the same exe)

| Metric | Tide | Command | Paper | Budget |
|---|---|---|---|---|
| cold launch, worst of 3 | 368 ms (282–368) | 327 ms (303–327) | 310 ms (296–310) | 400 ms |
| j/k open to paint p95 | 4.4 ms | 4.3 ms | 4.3 ms | 50 ms |
| scroll dropped / blank | 0 / 1800, 0 | 0 / 1800, 0 | 0 / 1800, 0 | ≤ 2 %, 0 |

Rust bench: open + first page 2.2 ms, list page p95 0.17 ms, thread open p95 0.14 ms, search p95 12.8 ms, action write p95 0.9 ms. The first run after a rebuild had one Tide launch at 525 ms (new exe, as in 1G-A). Cold-launch margin is now about 30–90 ms, not 100 ms: watch it when 1G-B adds the webview and 1G-U3 adds fonts.

## Phase 1G-B status (branch `phase1g-b`, done 2026-11-20)

- Three Sonnet agents built reader, search and commands on `phase1g-b-{reader,search,commands}` (from `f90fa48`); merged into `phase1g-b` in that order. Area notes: `docs/handoff/{reader,search,commands}-1g.md`.
- Merge fixes (main thread): one `Dismiss` handler on the shell (closes the top overlay, else clears an active search query); `Shell::current_row` gives pickers and `act` the search result row while a query is active; removed the `allow(dead_code)` on `AppState::overlay_open`.
- Reader fixes after the first release bench (Command crashed; j/k p95 103–190 ms):
  - **Crash:** WebView2 creation runs a nested message loop (`webview2_com::wait_with_pump`). Built inside an `on_next_frame` callback, it ran GPUI tasks while `App` was borrowed (`RefCell already borrowed`). `host::build` now runs in a spawned task between updates and the result is wrapped with `gpui_webview::WebView::new`. Rule: never call WebView2 creation (or anything that pumps) inside a GPUI update.
  - **Per-frame WebView2 calls:** `gpui-webview`'s element calls `put_Bounds` and `put_IsVisible` on every prepaint. The reader draws its own `canvas` that sets bounds only when they change; visibility is `Reader::sync_visibility` only.
  - **DirectComposition kept:** the reader agent had set `GPUI_DISABLE_DIRECT_COMPOSITION=1`. The real cause is `CreateTargetForHwnd(hwnd, topmost = true)` in GPUI, which covers child windows. Patched to `false` in the vendored crate; the env var is gone.
  - **j/k:** a WebView2 navigation per step costs 70–190 ms. The first document, and every change of image policy, is still a full `load_html` with the CSP meta tag. Later bodies with the same policy are swapped in with a host `ExecuteScript` (`page::swap_script`: `body.innerHTML`, scroll to top, returns the nonce). Page scripts stay off; the meta CSP stays in force after the DOM changes. `shown()` waits for the script callback (or the page-load event after a navigation). Settings changes force a full navigation (page colours live in the head).
- Checked by screenshot (Tide dark, release): j swaps the body, the `cid:` image loads after a swap.
- `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.

### Bench (bench.db, 2026-11-20, second run on the same exe)

| Metric | Tide | Command | Paper | Budget |
|---|---|---|---|---|
| cold launch, worst of 3 | 278 ms (272–278) | 276 ms (273–276) | 290 ms (271–290) | 400 ms |
| j/k open to paint p95 (incl. webview body) | 8.4 ms | 6.7 ms | 8.0 ms | 50 ms |
| scroll dropped / blank | 0 / 1800, 0 | 0 / 1800, 0 | 0 / 1800, 0 | ≤ 2 %, 0 |

Rust bench: open + first page 1.9 ms, list page p95 0.12 ms, thread open p95 0.23 ms, search p95 10.4 ms, action write p95 0.48 ms. The first run after a rebuild again had one Tide launch at 507 ms (new exe). Earlier the same day the machine was busy: the 1G-U1 exe itself measured up to 333 ms cold and dropped 600–827 scroll frames, so compare runs on a quiet machine only. A startup trace showed `main` is reached at ~25 ms and the first frame at ~280 ms, as in 1G-U1: WebView2 is not on the cold-launch path.

### Not checked after 1G-B (all checked in 1G-U2, see below)

- Overlays (palette, pickers) and toasts in 3 presets × 2 modes; that the webview hides under them; focus return after Esc.
- Search by real typing: `/` leaves no "/" in the input; Esc/Enter return focus; highlight colours.
- Reader: attachment download/open, "Load images" click, link open in the browser, Paper light.
- Ctrl+K and Ctrl+Z do nothing while the search input has focus (context `TidemailSearch` has no bindings).

## Phase 1G-U2 status (branch `phase1g-u2`, done 2026-11-20, commit b6a95dd)

Visual pass by screenshot: 3 presets × 2 modes × 17 states (list, reader, palette, Esc back, label / move / go pickers, toast, undo, search results, Ctrl+K in search, Esc from search, j after Esc, no results, Drafts via `g l`, odd query `"a*(`, Spam). Scripts: `scripts/ui-shots/` (see "Screenshot recipe" below).

Fixed:

- **Pickers typed into the shell.** While a picker's input had focus, the shell's single-key bindings still matched (`Tidemail` is an ancestor context): typing "drafts" in Go to label also starred the thread (`s`), and `e` would archive. The shell root context is now `TidemailPicker` while a picker is open, with only up / down / Enter / Esc / Ctrl+K bound (`actions::PICKER_CONTEXT`).
- **Ctrl+K in search** opens the palette (`ctrl-k` bound in `TidemailSearch`). Ctrl+Z stays unbound there on purpose: it is the input's own undo.
- **Esc peels one layer** (`CloseReader` handler): overlay, then the search query, then the reader. Before, with the reader open (always in Tide / Paper), Esc closed the reader and left the query.
- **Command: `/` while reading** closes the reader, so the results (which take the reader's place) are visible.
- **Search snippets** carried body line breaks: rows grew a third line (Tide) or overlapped the next row (Paper). `snippet::parse` collapses whitespace runs; test added.
- **Picker panel** always opened at full height (the backdrop stretched it); the last row drew past the panel edge. Backdrop `items_start`, list capped at 10.5 rows (`VISIBLE_ROWS`).
- **Reader:** header and body share one centred 760 px column (Command's full-width reader had the subject at the window edge); body has a 1 px border (paper vanished on Paper light); attachment chip had no icon (`download.svg` is not in the gpui-kit default set; Lucide `paperclip.svg` added); mail CSS `overflow-wrap:anywhere` broke table cells inside words ("Pric e", "$45. 40"), now `break-word`; `color-scheme:light` so the WebView2 scrollbar matches the paper surface when Windows is dark.
- **Focus after a click in the mail body** did not return: `SetFocus(parent)` inside WebView2's `GotFocus` is undone when WebView2 finishes the click. It now runs from a zero-delay thread timer (`host::refocus`). j works after a click (checked).
- **Paper:** status line at the bottom of the list has a top border (the cut-off last row ran into it).
- **Guard:** `assets::tests::every_icon_in_the_source_loads` fails when an `"icons/….svg"` literal in `src/` is missing from the asset source (missing icons draw nothing, with no error).

Checked and fine as is: webview hides under every overlay (the paper area shows dimmed under the backdrop); focus returns to the shell after Esc from pickers and search (j works); `/` leaves no "/" in the input; highlight colours in all presets; toasts at the bottom of the list (Tide, Paper) and in the hint bar (Command); "Load images" click hides the button and reloads the body; "View your order" opens the default browser (window "fabrikam.example") and the reader stays; attachment click without `config.toml` shows "Download failed: config: cannot read …" under the sender (the open path itself still needs real Gmail); "N actions failed · Retry · Dismiss" status in red in all presets; "No results" and empty reader ("Select a thread") states.

Checks: `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.

### Bench (bench.db, 2026-11-20, after 1G-U2, second run on the same exe)

| Metric | Tide | Command | Paper | Budget |
|---|---|---|---|---|
| cold launch, worst of 3 | 327 ms (299–327) | 343 ms (299–343) | 327 ms (305–327) | 400 ms |
| j/k open to paint p95 | 10.8 ms | 9.0 ms | 10.8 ms | 50 ms |
| scroll dropped / blank | 0 / 1800, 0 | 0 / 1800, 0 | 0 / 1800, 0 | ≤ 2 %, 0 |

Rust bench: open + first page 2.1 ms, list page p95 0.12 ms, thread open p95 0.13 ms, search p95 11.5 ms, action write p95 0.66 ms. The first run (new exe) had one Tide launch at 540 ms and 19 dropped scroll frames, as before. Cold launch is ~40–60 ms above the 1G-B numbers (278–290 ms); no change in 1G-U2 is on the startup path, and the machine sat at ~15 % CPU before the run, so treat the margin as ~55 ms until a quiet-machine rerun says otherwise.

### Screenshot recipe (1G-U2)

`scripts/ui-shots/drive.ps1` (run from the repo root, pwsh 7 works): copies `bench.db` to `%TEMP%\tidemail-shots\db` (`-Fresh`; otherwise reuses it, so actions accumulate), writes `settings.json` (preset, theme), starts the exe, resizes the window to 1440 × 900 after it settles, brings it to the front and runs `-Steps "wait:ms|send:<SendKeys>|text:<literal>|click:x,y|shot:name"`. Keys go through `SendKeys` (real input, so Ctrl+K / Ctrl+Z work); the window must stay in front, so do not use the machine while it runs, and never run two passes at once (two threads did on 2026-11-20 and their keys crossed). Shots use `PrintWindow(PW_RENDERFULLCONTENT)`. `all.ps1` is the full 17-state pass per combination; `sheet.ps1` makes a contact sheet; `crop.ps1` zooms; `titles.ps1` lists window titles (link-open check).

## Phase 1G-B plan (as briefed; done)

Additions to the briefs below, from the presets decision:

- **All:** read sizes and colours from `PresetSpec` / the theme; use `ui.rs` primitives; no hard-coded layout.
- **Reader:** `ReaderPlacement::Replace` (Command) means the view exists but is on screen only while `state.reading`; hide the webview otherwise. Body column max 760 px, centred, on the light paper surface in both modes. Toolbar (archive, trash, star, label, move) with the key in each tooltip. Older messages collapsed to one line, last one open.
- **Search:** the shell places `search::slot` (title bar in Tide, replaces the tabs in Command, top of the list in Paper). Results use the row renderer of the active preset.
- **Commands:** palette entries "Layout: Tide / Command / Paper" (`set_preset`); `GoPicker` (all labels, `g l`) sharing the list widget of the label picker; toast host at the bottom of the list pane (Tide, Paper) or in the hint bar (Command), never over the webview.


1. **Reader** (`features/reader`): `gpui-webview` host created after the first frame and kept warm; `with_javascript_disabled`, no devtools/context menu/zoom/drag-drop; `load_html` of `bodies.html_sanitized` with the CSP meta tag; `tidemail-cid` custom protocol from `tidemail_render::load_cid`; navigation and new-window handlers open `http`/`https`/`mailto` in the default app and cancel everything else; "Load images" per sender (`write::set_sender_images`); plain-text fallback; attachments (download via `engine.download_attachment`, open with the default app); hide the webview while `overlay_open()`; `focus_parent()` after clicks; `shown()` true only after the webview content loaded (bench must include the body paint).
2. **Search** (`features/search`): `gpui-component` input in the title-bar slot, `/` focuses it, per-keystroke `tidemail_search::search` on the background executor (drop stale results), results list replacing the thread list while a query is active, `<mark>` snippets rendered as highlighted runs, Escape clears.
3. **Commands** (`features/palette`, `features/status`): Ctrl+K palette (actions + `SHORTCUTS`, theme System/Light/Dark, prefetch 5/10/20/25/50), label picker (`l`) and move picker (`v`), undo toast (5 s, Ctrl+Z) from `ActionDone`, error toast from `ActionFailed`, status area ("Synced 12 s ago" / "Offline" / "3 actions pending" / "1 action failed" with Retry / Dismiss).

Then Phase 2 as before.

## Decisions (2026-11-02)

- Opening a thread marks it read (silent, no undo toast; `u` marks it unread again).
- `u` toggles read/unread.
- Spam and trash are synced (`includeSpamTrash=true`). No sidebar views for them (spec does not list them); search still includes them.

## Open decisions

- From Phase 2:
  - The OAuth app is in Testing mode: refresh tokens expire after 7 days. "In production" needs a homepage and a privacy policy URL on the consent screen. Decide before daily use.
  - The per-minute quota makes a 66k mailbox take hours. Accepted for now (background + notice).
  - 3 messages have `internal_date = 0` on the real DB. They sort last. Cause not checked.
- Phase 3 compose/editor and offline draft behavior: decided 2026-11-24, see `docs/adr/0004-compose-and-drafts.md`.
- Phase 4 projects/classification remain intentionally undesigned.
- From 1G-U2:
  - Ctrl+Z while the search input has focus is the input's undo, not the toast's undo. Keep, or bind `Undo` in `TidemailSearch`?
  - Attachment errors: done in Phase 2 (`format::user_error`).
  - Under an overlay the webview is hidden and the paper area shows blank (dimmed). A snapshot of the page would look better; WebView2 `CapturePreview` costs a capture per overlay open. Not done.
  - One unexplained stray Archive during the scripted pass (Tide light, after a run that clicked "Load images" and pressed k): not reproduced in a replay or in any later run. Cause unknown (scripted input runs through the real keyboard queue, so outside input can reach the app); watch for it.
- From 1G-U3:
  - Account dot colours are unchanged: amber `#f5a524` is 1.8:1 on Daylight / Linen (and on the light presets), violet `#6e56cf` 2.9:1 on Fjord. Each dot sits next to the account name, so not fixed; pick darker light-mode variants if it matters.
  - A red custom accent looks like danger (as in Forkline). Allowed; no warning shown.
  - Text size is not a setting yet (`theme::FONT_SIZE`).
  - The preset colour tweaks above change ADR 0002 values by a few percent of lightness; ADR 0003 notes it.

## Phase 1G-U3 status (2026-11-20, branch `phase1g-u3`)

Colour themes, custom accent and the two default fonts, per `docs/design/themes-plan.md` and ADR 0003 (amends ADR 0002). Board values as built: `docs/design/themes-canvas-values.md`.

- **Colour choice per mode** (`settings.rs`): `colorsDark` / `colorsLight` = `{"kind": "preset"}` (default), `{"kind": "theme", "name": "<theme>"}` or `{"kind": "accent"}`, plus `accent: {hue, chroma: "normal" | "muted", tint}`. Settings load field by field: an unknown value falls back to its default and keeps the rest.
- **Themes** (`theme/themes.rs`): Midnight, Graphite, Fjord, Forest, Rosé, High contrast (dark); Daylight, Linen (light). Board HSL values; the board has no danger colour, so each mode gets one. Changes from the board: Midnight text on accent is dark (white was 3.4:1); Daylight and Linen stars are darker (38 % L) to reach 3:1.
- **Custom accent** (`theme/derive.rs`): OKLCH from hue, chroma and tint; text, muted text, accent, warning and danger are moved in lightness until they pass the contrast rules (`theme/tests.rs` checks every hue in steps of 5, both chromas, tint on/off, both modes). 12 swatches plus a hue slider.
- **Preset colours tweaked to pass the same rules** (ADR 0002 values): Tide dark muted `8f9fa4`, Tide light accent `0b7f74`, Tide/Command light warning `b47a0e`, Paper light warning `a06f12` and muted `6e5f52`, Command dark muted `9090a5`, Command light danger `c23535`.
- **Fonts** (`fonts.rs`): Inter (UI) and Obel Mono (code) embedded and registered at startup; "Hide secrets in code" uses the Obel Mono Masked build (a family, because GPUI applies font features to every run below an element); "Use my font for headings too" drops the preset display font (Paper's Georgia).
- **Appearance overlay** (`features/appearance`): Ctrl+K "Theme…", "Accent colour…", "Fonts…". Colours tab (mode, which mode to edit, cards, swatches, slider, switches, contrast readout in the footer) and Fonts tab (two chips for now, switches, sample). Live preview; Esc / Cancel restores, Done / Enter saves.
- **Search field** fill is the border colour, or the pane colour with a border outline where the placeholder would not read (High contrast).
- **Scripts**: `drive.ps1 -Colors <preset | accent | theme> -Accent "hue,chroma,tint"`; `themes.ps1` (14 combinations × 3 presets × list, reader, toast, search, Appearance, after Esc); `sheet.ps1 -Match <regex>`.

Checked by screenshot (252 shots, `themes.ps1`): every theme in its mode and accents 268 / 150 muted / 25 untinted in both modes, in all three presets. Fixed: Appearance panel stayed after Esc, contrast readout below the fold, white slider fill, High contrast grey search field.

Checks: `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.

### Bench (bench.db, 2026-11-20, after 1G-U3, second run on the same exe, CPU ~7–14 %)

| Metric | Tide | Command | Paper | Budget |
|---|---|---|---|---|
| cold launch, worst of 3 | 317 ms (314–317) | 321 ms (311–321) | 321 ms (312–321) | 400 ms |
| j/k open to paint p95 | 14.2 ms | 10.0 ms | 10.5 ms | 50 ms |
| scroll dropped / blank | 0 / 1800, 0 | 0 / 1800, 0 | 0 / 1800, 0 | ≤ 2 %, 0 |

Rust bench: open + first page 2.6 ms, list page p95 0.20 ms, thread open p95 0.20 ms, search p95 12.8 ms, action write p95 1.07 ms (max 17.5 ms, over the 16 ms line; the check is on p95, as before). The pre-1G-U3 exe on the same day measured 328–373 ms worst cold launch, so the fonts cost nothing measurable; margin is ~80 ms.

## Phase 1G-U3b status (2026-11-20, branch `phase1g-u3b`)

Fonts, per `docs/design/themes-plan.md` (Fonts).

- **All 21 fonts embedded** (`fonts.rs`): 11 interface, 10 code. The nine new code fonts were copied unmodified from Forkline (`crates/fl-app/fonts`, `f1c06da`); licences checked (all OFL 1.1; Reserved Font Names "Plex", "Source", "Monaspace" apply only to modified versions) and listed in `crates/app/assets/fonts/README.md`. Exe 34.5 → 46.5 MB.
- **Embed, not load from disk.** Only the chosen two fonts are registered at startup; `include_bytes!` data costs nothing until read. Measured against the 1G-U3 exe on the same machine, same hour: medians 316 ms (old) vs 321 ms (new), worst-of-3 ranges overlap. The Fonts tab registers the other 19 when it opens (`fonts::register_all`).
- **Family names** as DirectWrite registers them: Google Sans statics are "Google Sans Text Text", Commit Mono "CommitMono 400", Monaspace Neon "Monaspace Neon Var". Tests: every family registers, every interface font has a distinct bold, every ASCII glyph of every font stays inside its line box at 11–19 px (no clipped text in fixed-height rows).
- **Fonts tab**: two 3-column chip grids, each chip in its own font; click applies live (Esc restores, Done saves).
- **Reader use of the code font**:
  - Plain-text bodies (no HTML part; native GPUI text) draw in the code font at 14 px (`ui::TEXT_MONO`), so "Hide secrets in code" (Obel Mono Masked) applies there. New setting `plainTextMono` (default on), switch "Show plain-text mail in the code font".
  - HTML mail: `code, pre, kbd, samp, tt` without their own font use the code font. The webview loads it from `http://tidemail-cid.localhost/font/<family>` (same custom protocol as `cid:` images; CORS header, CSP `font-src` adds that origin). Sender fonts still win (the Buildbot mail's outer `div` stays Consolas; its `pre` uses the chosen font). Changing the font reloads the document (SettingsChanged).
- **Scripts**: `drive.ps1 -UiFont -MonoFont -PlainMono` and a `wheel:x,y,notches` step; `fonts.ps1` (11 interface/code pairs × 3 presets × dark/light: list, plain-text mail, HTML mail with `pre`, Fonts tab, Sample); `cropsheet.ps1` tiles one region of many shots at full size (compare fonts).

Checked by screenshot (330 shots): every font in the list, plain-text reader, HTML `pre` and Fonts tab in all 3 presets, dark and light. Fixed: uneven chip widths in a short last grid row. Not exercised by screenshot: masking in the reader (no secrets in `bench.db`; covered by the unit test and the Fonts tab sample).

Checks: `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (113) pass.

### Bench (bench.db, 2026-11-20, after 1G-U3b, second run on the same exe, CPU ~26 % at start)

| Metric | Tide | Command | Paper | Budget |
|---|---|---|---|---|
| cold launch, worst of 3 | 329 ms (318–329) | 332 ms (316–332) | 330 ms (321–330) | 400 ms |
| j/k open to paint p95 | 10.8 ms | 9.0 ms | 10.1 ms | 50 ms |
| scroll dropped / blank | 0 / 1800, 0 | 0 / 1800, 0 | 0 / 1800, 0 | ≤ 2 %, 0 |

Rust bench (same session): open + first page 2.2 ms, list page p95 0.16 ms, thread open p95 0.17–0.21 ms, search p95 12.8 ms, action write p95 0.57–0.65 ms (max 15.3–16.6 ms; the check is on p95). The 1G-U3 exe right after: worst 318–361 ms, one 453 ms Tide outlier in its first run.

## Phase 2 "Connect" status (branch `phase2`, in progress, 2026-11-21)

Done:
- WebView2 user data folder: `%LOCALAPPDATA%\Tidemail\WebView2`, one folder for every DB, kept between runs (`reader/host.rs`, `WebContext`).
- Accounts in the UI: Ctrl+K "Add account…" (browser sign-in, PKCE loopback) and "Sign out: <email>" per account. Notices use a new toast kind without Undo (12 s).
- User-facing errors: `format::user_error` maps engine errors (setup, offline, sign-in, rate limit, keyring, I/O) to short sentences; raw text goes to stderr. Used by attachment download, action apply / undo and sign-in. `ApiError::Setup` names the missing `config.toml`. The provider retries reading the config after a failure.
- Real Gmail sign-in works (one account). The refresh token is in Credential Manager (`<email>.Tidemail`).
- Quota: the per-minute "Total Query Cost" limit stalled the first backfill. Fixed with batches of 10 parts, 6 retry rounds (2–60 s) and an adaptive token bucket in `gmail/quota.rs` (halve on a quota error, +0.5 units/s per s, floor 10). `TIDEMAIL_SYNC_LOG=1` logs each retry round.
- Sync window (decided 2026-11-21, replaces "Hybrid"): a new account lists only the last 6 months (`Config::sync_window`, `sync_state.sync_from`, Gmail `after:` query); bodies stay 6 months (`body_window`), older ones load on open. Migration 0007 adds `sync_from` plus an index `messages(account_id, internal_date)` and moves accounts still in their first backfill to the window (cursor reset; stored mail stays). `full_diff` lists with the same query and never deletes stored mail older than the window (1 day margin). `Engine::extend_sync` only widens. New overlay `features/accounts` ("Accounts and sync…" in Ctrl+K): per account how far back mail goes, progress, Download older mail 1 year / 2 years / All mail, and the disclaimer. `ui::button` moved from appearance into ui.rs. Tests: 3 new sync tests (window, extend, full diff keeps old mail), status text test.
- First-sync info: migration 0005 stores Gmail `messagesTotal`; `AccountSync::backfill` (percent, older) drives "First sync N %" / "Downloading older mail N %" (the account furthest behind). Window progress is by date (oldest stored mail in the window), all-mail progress is stored / total. Sign-in notice names the 6 months and the panel.
- `cargo run -p tidemail-gmail --example profile -- <email>` prints the mailbox totals (66,567 messages / 64,649 threads on the test account).
- Logo: concept B "Rising tide" (`docs/design/logo/tidemail.svg`, mockups in `mockups.html`). `scripts/logo/render.py` (Pillow) writes `crates/app/assets/logo/tidemail.ico` and PNGs; `build.rs` embeds it as resource 1 (window, taskbar, tray).

- Snippets: Gmail sends `snippet` HTML-escaped; the list showed `Don&#39;t`. The adapter decodes entities at the boundary (`unescape_snippet`); migration 0006 fixes rows already stored.
- Live Gmail checks (2026-11-21, on real mail): archive + undo within 5 s never reached Gmail (queue row removed, INBOX restored); star reached Gmail after 23 s (undo window + quota pacing) and unstar after 5 s, both confirmed on the Gmail side; a 31 KB PDF attachment downloaded to `attachments/1/75/`, size matches, opened in the system viewer.
- Fix found by the live check: archiving from search results moved the selection to the next row of the hidden inbox list, so the reader showed a thread that was not in the results and undo did not bring it back. `AppState::searching` (set by `Search::run`) stops the list's advance while a query is active.
- Live run (2026-11-21): sync restarted; status line shows "First sync 14 % · needs internet"; the window/taskbar class icon is the new logo (checked with `WM_GETICON`/`GCLP_HICON`). Bodies lag behind metadata under the quota (snapshot: 10,111 messages, 363 bodies, 7,462 waiting, 2,286 deferred).

### Bench (2026-11-21, release exe, sync running at ~0.3 % CPU)

bench.db, second run: all PASS. Cold launch worst 280 / 287 / 283 ms (Tide / Command / Paper), j/k p95 8.8 / 6.6 / 8.3 ms, 0 / 1800 dropped. Rust: open + first page 2.7 ms, search p95 11.7 ms, action write p95 0.44 ms. (First run: open + first page 496 ms because migration 0006 ran on that open.)

Real DB (SQLite backup snapshot of `mail.db`, 10,111 messages, `D:\t3\real-snap.db`), three runs:

| Metric | Run 1 | Run 2 | Run 3 | Budget |
|---|---|---|---|---|
| cold launch worst (T / C / P) | PASS | 265 / 246 / 242 ms | PASS | 400 ms |
| j/k open to paint p95 | PASS | 25.0 / 21.0 / 25.0 ms | PASS | 50 ms |
| scroll dropped (Tide) | 0 | **580 / 1800 (max 34.5 ms) FAIL** | 0 | ≤ 2 % |
| scroll dropped (Command, Paper) | 0 | 0 | 0 | ≤ 2 % |

Rust on the real DB: open + first page 1.6 ms, list p95 0.14 ms, thread open p95 0.17 ms, search p95 6.0 ms, action write p95 0.51 ms.

Scroll drops: 2 of 5 full runs today dropped frames, always in Tide (the first preset of a run), at ~34 ms per frame (half rate), never repeated in the next run. Same pattern as the busy-machine note in 1G-U1. Not fixed; the cold-launch worry from earlier (761–784 ms) does not reproduce on the release exe (232–265 ms).

### Bench after the sync window (2026-11-21, `shots/bench-*-w*.txt`)

- bench.db: run 1 failed only "open db + first inbox page" (512 ms: migration 0007 on first open); run 2 passes every budget (cold launch 281–322 ms).
- Real DB (fresh snapshot, 17.7k messages, ~3k bodies), live sync running: Paper failed j/k p95 (53.9 ms) and one cold launch per run (678 / 546 ms). Tide and Command passed.
- Real DB with the live app stopped: run 3 had the intermittent scroll drop in all presets (240–441 / 1800, frames at ~36 ms); run 4 passes every budget (cold launch ≤ 302 ms, j/k p95 ≤ 35.4 ms, 0 dropped).
- So the done-condition holds on a quiet machine. A syncing app on the same PC pushes Paper j/k over budget; worth a look before release (Paper swaps bigger bodies).

Not done yet:
- Let the first sync finish (hours, quota bound). Check the tray icon and the long sign-in notice (may wrap or clip in the toast) by eye.
- Re-sanitize: only testable by raising the sanitizer version, which re-fetches every stored body; skipped while the first sync runs.
- Enter in the search box right after typing can arrive before the results; it then opens nothing (a second Enter works). Open the first hit when the results land, if it matters.

## Phase 3 "Compose" design (2026-11-24)

- Grilling done. All decisions: `docs/adr/0004-compose-and-drafts.md`. SPEC points to it.
- Spell check is in Phase 3 (slice 6), not deferred: Windows `ISpellChecker`, squiggles from our own `InputHighlighter` (slice 0 result).
- Slice 0 (editor spike): **pass** (2026-11-24). Results in ADR 0004 "Slice 0 result". Keystroke to paint p95 ~1.3 ms at 5,000 words. Squiggles come from our own `InputHighlighter`, not editor diagnostics (invisible colour, cleared on edit). IME composition not checked (no IME installed).
- Branch `mark-all-read` (Shift+U mark all read, IMMEDIATE transactions) is committed, not pushed or merged.

## Phase 3 slice 1 status (2026-11-24, branch `phase3`, not pushed)

New message, plain text, durable send queue, 10 s "Undo send".

- **Compose** (`features/compose`): `c` (also in Ctrl+K) opens it in the reader pane; full width in Command (replaces list/reader). From (account of the current view, else the first; click cycles when there are several), To, "Cc Bcc" toggle, Subject, body in the prose-mode `Editor` (slice 0 flags; no highlighter yet). Ctrl+Enter sends, Tab / Shift+Tab move between fields; both bound as `TidemailCompose > Input` after `gpui_kit::init`, so they override the input's own newline / indent. Esc closes an empty form; with text it asks "Press Esc again" (3 s). The shell drops single-key bindings while compose has focus (`SEARCH_CONTEXT`). The reader webview hides while composing.
- **Addresses and RFC 822** (`tidemail_gmail::compose`): `parse_addresses` (commas / semicolons outside quotes and `<>`; error names the bad entry, shown inline), `PlainMessage::to_rfc822` (Date, From = account address + display name, To / Cc / Bcc, RFC 2047 subject and names, UTF-8 base64 body). `GmailClient::send_message` (`messages.send`, 100 units; retries only 401 / rate limits).
- **Send queue** (`crates/sync/src/outbox.rs`, migration 0008 `outbox`): `Engine::queue_send` stores the sent copy at once (`gmail_id` / thread `local-<outbox id>`, `SENT`, body, FTS) and the raw message; `outbox_loop` sends after `Config::send_delay` (10 s). Offline / auth errors wait 10 s / 60 s without using an attempt ("Queued (offline)"); other errors back off; after 3 attempts the row is failed. On success Gmail's ids replace the local ones (or the local copy goes if sync stored Gmail's first). `cancel_send` (Undo, and Edit after failure) works while `attempts = 0` or failed, deletes the local copy and returns the fields; compose reopens with them. `retry_send`. Full diff skips `local-%` ids.
- **UI states**: toast "Sending… Undo" stays 10 s (Ctrl+Z works). Reader chip on our message: "Sending…", "Queued (offline)", "Not sent" (`MessageMeta::send_state` from a join on `outbox`). Status line: "Sending N messages", "N messages queued (offline)", "N messages not sent" with Retry / Edit (before failed actions). Tray menu: "Quit (1 message waiting to send)" from `SyncStatus::pending_sends`.
- **Quit inside the undo window**: the row is in SQLite; the next launch's `outbox_loop` sends it (test `mail_queued_before_quit_goes_out_on_next_launch`).
- Tests: 6 engine tests (window then Gmail ids, undo, offline then send, fail then retry, bad addresses, next launch), 4 compose builder tests, status text test.
- Checked by screenshot (bench.db, `.example` accounts, so nothing reached Gmail): compose empty / filled / soft wrap (Tide dark), send toast, Ctrl+Z restores the form, Sent view chip "Sending…" then "Queued (offline)" (no token for the fake account), Esc confirm, Command light with an address error.
- **Not checked against real Gmail.** Send one message to yourself from the real account before relying on it.

### Bench (bench.db, 2026-11-24, release, second run; all PASS)

| Metric | Tide | Command | Paper | Budget |
|---|---|---|---|---|
| cold launch, worst of 3 | 302 ms | 289 ms | 288 ms | 400 ms |
| j/k open to paint p95 | 10.1 ms | 8.2 ms | 8.3 ms | 50 ms |
| **open compose to caret paint p95** (new) | 4.1 ms | 1.7 ms | 3.3 ms | 50 ms |
| scroll dropped / blank | 0 / 1800, 0 | 0 / 1800, 0 | 0 / 1800, 0 | ≤ 2 %, 0 |

First run: Tide's first launch 609 ms (first launch after the build; the other two 278–287 ms), everything else passed. Compose is measured as 20 open/close cycles after the scroll phase (`bench.rs`, `Report::compose_ms`). Keystroke-to-paint in a 5,000-word draft is not in `bench-all` yet (slice 0 spike measures it).

### Open decisions (slice 1)

- Possible duplicate send: a transport error after Gmail received the request (timeout) counts as offline and is retried; a 5xx is retried with backoff. Quit while a send is in flight resends on next launch. Rare; fix needs an idempotency check (e.g. search Sent for our Message-ID before retry). Decide if it matters.
- Auth errors show as "Queued (offline)" (spec names only offline). The account status already says "Sign-in needed".
- Gmail not set up (`config.toml` missing) fails the send after 3 attempts instead of waiting.
- ~~Esc discards (with confirm)~~: done in slice 3 (Esc = save + close; failure goes back to Drafts).
- Ctrl+Enter / Tab are not palette entries (they act on the focused field).
- Sign-out warning "N drafts and M unsent messages" not done (outbox rows are deleted with the account by cascade).

## Phase 3 slice 2 status (2026-11-24, branch `phase3`, not pushed)

Reply, reply all, forward, threading headers. Plain text only.

- **Keys**: `r` reply, `a` reply all, `f` forward on the current thread (also in Ctrl+K: `actions::SHORTCUTS`, `palette::shortcut_action`). They answer the thread's last message (our unsent copies only when nothing else is there).
- **Placement**: reply / reply all / forward open inline at the bottom of the reader (`Reader::set_compose`; the form shows only under its own thread). The thread is selected and the reader opened (`AppState::show_thread`). While it is open the message strip shrinks to 12 %, the body keeps ≥ 120 px and the HTML webview stays visible (it follows the smaller bounds). A new message (`c`) still takes the reader pane. `AppState::compose_thread` tells which.
- **One form at a time**: opening another compose replaces the open one only while it is untouched (`Compose::untouched`); otherwise the open one gets focus and a toast says "Send or discard the message you are writing first". Esc closes an untouched reply at once.
- **Fields** (`tidemail_sync::reply_mail`, builders in `tidemail_gmail::compose`): subject `Re:` / `Fwd:` never doubled (`Fw:` counts; `Re: Fwd: x` is kept, like Gmail), editable. Reply goes to `Reply-To` when present, else `From`. Reply all = From (or Reply-To) + To into To, Cc into Cc, minus the account's own address, each address once. Replying to our own message goes to its recipients. Names with `,` `;` are quoted so the field parses back (`field_text`).
- **Quote**: "On Tue, 24 Nov 2026 at 09:05, Name <email> wrote:" (local time, `format::quote_date`) plus `> ` lines, kept in `ReplyRef::quote` and sent under your text. In the editor it is collapsed behind a "…" pill; clicking moves it into the body (caret goes to the start). HTML `gmail_quote` comes with slice 5.
- **Forward**: "---------- Forwarded message ---------" block with From / Date / Subject / To / Cc and the original text, in the body (not collapsed). **Attachments of the original are not forwarded yet (slice 7).**
- **Threading**: `In-Reply-To` = original Message-ID, `References` = original References (or its In-Reply-To) + Message-ID, folded one id per line. The sent copy goes into the original's local thread (same account only), SENT on the new message only (was: whole thread via `apply_op`). `send_queued` passes the thread's Gmail id to `messages.send`. `confirm` now also handles Gmail putting a reply in a new thread (e.g. changed subject): the copy moves to that thread, the original keeps its id.
- **Headers we did not store**: migration 0009 `message_headers` (To and Cc apart, Reply-To, Message-ID, References, In-Reply-To; raw values). Metadata fetches now ask for 9 headers (+ Reply-To, Message-ID, References, In-Reply-To): **no quota cost** (`messages.get` is 5 units either way). Written on every metadata ingest (also for known messages, so history updates fill old rows) and full ingest, and for our own sent copy. A reply to a message without a row or body fetches it once (`format=full`, 5 units) before compose opens; offline it falls back to `to_text` (To and Cc joined) and no threading ids. `OutgoingMail.reply` is `#[serde(default)]`, so slice 1 outbox rows still load.
- Tests: 6 builder tests (subjects, reply / reply-all sets, references, quote / forward text, threading headers in RFC 822), 4 engine tests (reply source fetch + reply-all fields, reply into the thread with headers and `threadId`, undo keeps the original thread, Gmail's new thread moves the copy out).
- Checked by screenshot (bench.db, `.example` accounts; nothing reached Gmail): Tide dark reply all on a receipt (own address dropped) and on a 15-message thread, quote expanded, Ctrl+Enter puts the copy into the thread (16 messages, "Sending…" toast); Command light forward and reply. bench.db messages have no `message_headers` rows and no token, so these used the offline fallback (Cc empty, no threading ids).
- **Not checked against real Gmail** (threading, Reply-To, Cc). Reply to a real thread from the real account and check it lands in the same Gmail thread.
- Bench not re-run (compose open path unchanged; inline placement adds no work before first paint).

### Open decisions (slice 2)

- After sending a reply the reader keeps the previously expanded message; Gmail shows yours. Decide whether to expand the new copy.
- Expanding the quote moves the caret to the start of the body (`replace_all`); keep, or restore the caret.
- The reply's copy snippet includes the quote (Gmail does the same).
- Own addresses for reply all = the account's main address only; send-as aliases (later) must join the list.
- The fallback without headers (old rows, offline) cannot split To / Cc and sends without `In-Reply-To` / `References`; Gmail still threads by `threadId` when the subject matches.

## Phase 3 slice 3 status (2026-11-25, branch `phase3`, not pushed)

Local drafts and autosave. Commits `f43a05d` + header fix.

- **Table** (migration 0010 `drafts`): one row per compose session. `key` is made by compose when it opens (`tidemail_db::new_draft_key`), so every write is an upsert by key and needs no id round trip. `updated_at` is the revision (compose's clock, `max(now, last + 1)`): an older write never overwrites a newer one, so autosave, Esc, send and discard can finish in any order. Columns for slice 4 (`gmail_draft_id`, `gmail_message_id`, `sync_state`) are there, unused.
- **`OutgoingMail`** gets `draft_key` and `draft_rev` (`serde(default)`, old outbox rows load).
- **Compose**: saves 500 ms after the last change (`InputEvent::Change` of every field, account cycle) and on Esc. Esc = save + close with a "Draft saved" toast (the "Press Esc again" confirm is gone). A form with nothing of yours (`blank`: no text; for a new message also no recipient / subject) is not kept, and its row is deleted if one exists. An untouched reply / forward makes no row.
- **One form at a time is gone**: opening another message saves the open one and replaces it; reopening the same draft (same key) just focuses it.
- **Discard**: Ctrl+Shift+D (compose, or the selected row in Drafts; also in Ctrl+K). The row is saved as is and hidden (`discarded_at`); toast "Draft discarded · Undo" (5 s). Undo restores it, and reopens compose when it was discarded from compose. Rows past the window are deleted on the next draft write (`purge_discarded`).
- **Send**: `queue_send` upserts the draft with `outbox_id` (hidden). Gmail confirms: the draft row is deleted. Undo send: the outbox row goes, the FK sets `outbox_id` NULL, the draft shows again and compose reopens with the same key. **Failed send goes back to Drafts** (shown with "Not sent" in the reader block); opening it takes it out of the outbox (`outbox::delete_local`) first. The status line Edit / Retry still work.
- **Drafts view** (`features/drafts`): lists the `drafts` table (`read::list_drafts`, per account or unified, max 500), rows "To: …" with a red "Draft" marker, j/k select, Enter / click open in compose (a reply opens inline under its thread). The list header shows no unread count there. **Gmail drafts (DRAFT label threads) are not listed until slice 4 imports them.**
- **Thread marker**: `ThreadRow::has_draft` (an `EXISTS` on `drafts(thread_id)` in `read::THREAD_COLS`, also used by search). List rows show "Draft"; the reader shows a "Draft" block (snippet, time) at the end of the thread while no compose is open there; click opens it.
- **Events**: draft writes send `DataChanged` with label key `DRAFT`, plus the thread id only when the draft appears or goes (so typing does not reload the reader).
- Tests: 6 engine tests (newest revision wins, reply draft marks its thread, discard / undo / purge, sent draft hidden then deleted, undo send keeps the draft, failed send goes back to Drafts). Two slice 1 / 2 tests compare mail without key / revision.
- Checked by screenshot (release, bench.db): Tide dark new message, Esc → "Draft saved", Drafts view, reopen; reply "Sounds good" → Esc → list "Draft" marker + reader "Draft" block; Ctrl+Shift+D in Drafts → "Draft discarded · Undo" → Ctrl+Z restores; process killed and relaunched in Command light → both drafts listed, reply reopens inline with its "…" quote. Fixed after the first pass: the Drafts header showed the DRAFT label's unread count.
- Not checked by screenshot: a failed send in Drafts (no failing account in bench.db; engine test covers it). Bench not re-run (compose open adds 5 subscriptions and a key; no new work before first paint).
- Checks: `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.

### Open decisions (slice 3)

- Quit from the tray while typing loses at most the last 500 ms (no save on quit). Hide to tray keeps the form open.
- A reply draft whose thread is deleted keeps `reply_json` (thread id) but `drafts.thread_id` goes NULL: it opens inline under a missing thread. Rare; not handled.
- Discard from the Drafts list reads the row first (`open_draft`), which also takes a failed send out of the outbox. Fine for now; slice 4 may want a plain read.
- Sign-out warning "N drafts and M unsent messages" still not done (drafts go with the account by cascade).

## Phase 3 slice 4 status (2026-11-26, branch `phase3`, not pushed)

Gmail drafts two-way sync. Runs in each account's sync loop (`crates/sync/src/drafts.rs`, called from `AccountLoop::drafts`), so pushes and imports of one account never race.

- **Migration 0011**: `drafts.push_at` (engine clock, ms) plus indexes. `sync_state` 1 = came from Gmail (formatting simplified).
- **Push**: every local write (`save_draft`, `discard_draft`, `queue_send` for after an undo) sets `push_at` = now + 3 s (`DRAFT_PUSH_DELAY`) and wakes the account loop; the idle sleep also waits for the next draft job. Due rows (not sending, not discarded) go out with `drafts.create`, or `drafts.update` when a Gmail id exists (404 → create again). The raw message is the send builder's (`outbox::build`, now shared): your text plus the reply quote, threading headers, `threadId`. `push_at` is cleared only when no newer local write came during the call. A half-typed address (`Error::Invalid`) keeps the draft local until the next save. Offline / sign-in / rate limit stop the step (loop backoff); other errors retry in 60 s. A create that finishes after the row went (sent or deleted) deletes the new Gmail draft.
- **Send**: a draft with a Gmail id is sent with `drafts.send` (same raw, `threadId`); 404 (deleted elsewhere) falls back to `messages.send`.
- **Discard / delete**: rows with a Gmail id are not purged locally; after the 5 s undo window the loop calls `drafts.delete`, then deletes the row. `delete_draft` (compose emptied) hides such a row and lets the loop delete it at once. `restore_draft` only works inside the window now (rows with a Gmail id outlive it).
- **Import**: `drafts.list` at loop start and whenever the sync sees a message with `DRAFT`, or a change to / deletion of a draft's last saved message id. New Gmail draft → new row (`format=full`; text part, else `html_to_text`; To / Cc / Bcc / Subject; a reply when its Gmail thread is stored, `Fwd:` → forward; `simplified`). Message id differs from ours → edited elsewhere → the row is overwritten (same key), unless a newer local edit waits to be pushed (last edit wins). Gone from Gmail → the row goes (one being sent loses its Gmail id; one with unpushed local edits is created again).
- **Gmail draft messages are not mail**: `apply_remote` skips messages with `DRAFT`; the import deletes ones an older build stored (`messages` + FTS).
- **API**: `GmailApi::drafts_list / create / update / send / delete`, `ApiError::NotFound`, `RemoteMessage::bcc`. `GmailClient::list_drafts / create_draft / update_draft (PUT) / send_draft / delete_draft`; costs 5 / 10 / 15 / 100 / 10. Adapter maps 404 to `NotFound`; delete of a missing draft is OK.
- **Compose**: `OutgoingMail::simplified` (serde default); compose shows "Edited outside Tidemail; formatting simplified." under Subject. `StateEvent::ReopenCompose` boxes its mail (clippy `large_enum_variant`).
- Tests: 8 engine tests (push after idle + update in place and no duplicate import, half-typed address stays local, `drafts.send`, deleted elsewhere then `messages.send`, discard + undo + delete after window, emptied draft deleted, Gmail drafts in / edited / edited here / deleted, old DRAFT messages removed), 1 wiremock test of the five endpoints.
- Checks: `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.
- **Not checked against real Gmail**, and the compose note is not checked by screenshot (bench.db has no Gmail drafts). Check: write a draft here, see it in Gmail web after ~3 s; edit it there, reopen here; send it, see one message in Sent and no draft left.

### Open decisions (slice 4)

- An open compose is not refreshed when Gmail's edit comes in; its next save overwrites Gmail's version (last edit wins by time of write).
- Each push makes the next poll run one `drafts.list` (the sync sees our new draft message). 5 units; fine unless it shows in quota logs.
- Imported reply drafts keep the quote inline in the body (no collapsed "…"); a reply whose thread is not stored (outside the sync window) imports as a new message, and sending it loses `In-Reply-To` / `threadId`.
- Attachments of Gmail drafts are dropped on import (slice 7).
- A Gmail error other than offline / auth on `drafts.delete` still deletes the local row; the next import may bring the draft back.
- Gmail draft ids are not refetched by the full diff / backfill guard (`messages` lookup), so draft message ids are fetched again on each full diff. Cheap; not handled.

## Phase 3 slice 5 status (2026-11-27, branch `phase3`, not pushed)

Markdown to HTML and signatures.

- **Render** (`tidemail_render::outgoing`, `pulldown-cmark` 0.13, no default features + `html`): `markdown_html` renders the subset; raw HTML becomes text; a soft line break is `<br>`; headings stay as `# text` (not in the subset); links and images keep only http / https / mailto (an image becomes a link). `compose_html(body, quote)`: your text, the signature (after the last `-- ` line) in `div.gmail_signature`, a forwarded original (from the `Forwarded` marker line) as escaped text in `div.gmail_quote`, and the reply quote as Gmail's `gmail_quote` / `gmail_attr` / `blockquote` (one `> ` level removed). `markdown_markers` gives the byte ranges compose dims.
- **MIME**: `PlainMessage::html` set → `multipart/alternative` (text, then HTML; both base64; boundary `=_tidemail_<date hex>`). The text part is the Markdown source plus the plain quote, as before. Sends and Gmail draft pushes both go through `outbox::build`, so both carry HTML. The local sent copy stores the sanitized HTML (the reader shows it formatted).
- **Signatures**: migration 0012 `accounts.signature` (`Account::signature`, `write::set_signature`, `Engine::set_signature`, `AppState::set_signature`). Edited in the Accounts overlay (one prose editor per account, saved 500 ms after typing and when the panel closes); Ctrl+K "Signatures…" opens it. A new form (new, reply, reply all, forward; not a reopened draft or undo send) gets `\n\n-- \n<signature>` (above a forwarded original), caret at the top. Changing From swaps an unedited signature block. A body with only the signature counts as blank (no draft kept).
- **Editor**: `features/compose/markdown.rs`: `prose_editor` (slice 0 settings) with an `InputHighlighter` that dims markers in `muted_fg`; slice 6 adds squiggles to it.
- Tests: render 5 (subset + escaping, unsafe links, signature insert / swap, HTML with signature / forward / quote, markers), gmail 1 (multipart), sync reply test checks both parts and the stored HTML, db 1 (signature round trip).
- Checked by screenshot (Tide dark, release): signature panel and typing in it (Enter stays in the field), compose with the signature and dimmed `**` `_` `` ` `` `-` `>` `[`…`](url)`, signature still there after a restart, sent copy in the reader (bold, italic, code, list, link, `<b>` shown as text, signature).
- Checks: `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.
- **Not checked against real Gmail**: how Gmail web and other clients show the HTML part.

### Open decisions (slice 5)

- An expanded reply quote ("…" clicked) sits in the body after the signature, so the HTML puts it inside `gmail_signature` as a Markdown blockquote. Collapsed quotes (the default) are fine. Fix: insert the expanded quote as its own part, or keep a marker line.
- An edited signature block is not swapped when From changes (only an exact match is).
- The bench has no "open compose to caret paint" / 5,000-word keystroke runs yet (ADR budgets); the highlighter parses the whole text per edit (sub-ms in the unit test sizes; measure in the bench).
- Seen in the screenshot, not from this slice: the Sent header says "1072 unread" (it counts unread threads that have a sent message). Check whether Sent should show a count at all.

## Phase 3 slice 6 status (2026-11-27, branch `phase3`, not pushed)

Spell check. Commit `d646275`.

- **Engine** (`crates/app/src/spell.rs`): Windows `ISpellChecker` through the `windows` 0.62 crate (`Win32_Globalization`, `Win32_System_Com`). One worker thread (`tidemail-spell`, MTA) owns the factory and one checker per language; jobs go over a channel and answer on `oneshot`s (`check`, `suggest`, `add`, `languages`). No COM / no language installed: checks return nothing (no squiggles, no error). `CORRECTIVE_ACTION_DELETE` (repeated word) is not marked.
- **What is checked** (`masked_lines`): the body split into lines with skipped bytes blanked to spaces (same byte offsets): the forwarded original (from its marker line), quote lines (`>`), inline code / code blocks (`outgoing::code_ranges`, new), Markdown markers (so `](url)` too), URLs (`://`, `www.`, `mailto:`; `[text](url)` keeps `text`), email addresses, ALL-CAPS words (2+ letters) and words with digits. The collapsed reply quote is not in the body, so it is never checked. Your signature is checked.
- **When**: compose resolves the language on open, then checks; after each body change it waits 300 ms, sends only lines whose masked text has no cached result (so only changed paragraphs), and caches results per masked line text. The highlighter (`compose/markdown.rs`) looks lines up in that cache on every edit, so squiggles follow text moves at once; an edited line loses its squiggles until its recheck. The word under the caret when a check lands stays unmarked (`SpellMarks::held`) until the next check.
- **Squiggles**: wavy underline in the theme's danger colour from our `InputHighlighter` (merged with the dimmed markers); results land through `markdown::refresh` (reinstalls the highlighter factory: one whole-text parse).
- **Keys and menu**: F7 (`NextMisspelling`, compose context, in the palette) selects the next misspelling after the selection, wrapping. Ctrl+. (`SpellMenu`, overrides the editor's code actions) and right-click (`Editor::context_menu`) show a native menu: up to 5 suggestions (`SpellReplace`), "Add to dictionary" (Windows user dictionary; the word's squiggles go from the cache at once), "Ignore in this draft" (exact, case-sensitive text; kept while the form is open), then Cut / Copy / Paste / Select all. Off a squiggle, right-click shows only the edit items and Ctrl+. does nothing.
- **Language**: Ctrl+K "Spell check language…" (`Overlay::SpellLanguagePicker`) lists installed languages by Windows display name with the tag as detail; the open compose's language is checked. Picking switches the open compose (cache cleared, recheck) and saves `spellLanguage` in `settings.json` as the default. Default: last pick, else the Windows display language, else the user locale; an uninstalled wish falls back to an installed one with the same primary tag (`en-IN` → first `en-*`), else the first installed.
- **Shell**: when an overlay opens over a focused compose, focus goes back to that field when the last overlay closes (before: to the shell). Needed for F7 / language from Ctrl+K; also makes Ctrl+K inside compose return to the field.
- Tests: spell 4 (skip rules, offsets kept for multi-byte text, language pick + display name, real Windows check + suggestions; the last skips itself without an English checker), markdown 1 (squiggles from the cache, held and ignored), render 1 (`code_ranges`, `forward_start`).
- Checked by screenshot (release, bench.db): Tide dark: "Thsi" / "sentense" squiggled; NASA, v2, `www.teh.io` and the `>` line not; "wrod" unmarked with the caret on it, marked after the caret left. Ctrl+Home, F7 selects "Thsi"; Ctrl+. then Down Enter replaced it with "This". Command light: F7, Ctrl+., "Ignore in this draft" cleared "Teh" (lowercase "teh" stays marked); the language picker lists installed languages with en-GB checked (shot showed tags; display names added after, checked by unit test only). The native menu itself is not in the shots (`PrintWindow` captures the app window only).
- Checks: `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.

### Open decisions (slice 6)

- The language is per open form, not stored with the draft (no column); a reopened draft uses the current default. The ADR says per draft. Add a `drafts.spell_language` column if it matters.
- Right-click / Ctrl+. ask Windows for suggestions on the UI thread (blocks on the spell thread, a few ms; longer if a big check is running). Precompute per misspelling if menus feel slow.
- "Ignore in this draft" is case-sensitive and lasts while the form is open (not saved with the draft).
- Repeated words ("the the") are not marked.
- No 5,000-word keystroke bench yet; the highlighter now parses Markdown three times per edit (markers, code, masked lines). Measure with the ADR budget before slice 8.
- Not checked: IME composition with squiggles; right-click while text is selected across a squiggle.

## Phase 3 slice 7 status (2026-11-27, branch `phase3`, not pushed)

Attachments. Commits `86ecfa3`, `b3555fb`.

- **Compose**: "Attach" button and Ctrl+Shift+A (also in Ctrl+K) open the Windows file picker (several files); files dropped on the form are attached too (the form tints while dragging). Chips under the body: name, size, × to remove; then "N MB of 25 MB", or "Attaching N files…" while copies run. Send waits for running copies ("Wait until the files are attached"). Over 25 MB in total is refused before copying. Ctrl+Shift+A is also bound at `COMPOSE_INPUT` depth: the input crate binds it to select-to-line-start (Shift+Home still does that).
- **Copies** (`crates/sync/src/files.rs`): `Engine::attach_file(key, path)` copies to `<data>\outbox\<draft key>\<n>\<safe name>` (one folder per file, so equal names do not clash). `OutgoingMail::attachments` (`OutgoingAttachment`: filename, mime type, size, path; serde default). Migration 0013 `draft_attachments` (draft_id, position, …); `drafts::upsert` replaces the set only when its revision wins.
- **Sweep**: folders whose key has no `drafts` row are deleted at engine start, after a purge / delete of drafts, after Gmail confirms a send, after `delete_due` and after an import that changed rows. Keys that got files this session but have no row yet (`Inner::fresh_keys`) are kept.
- **MIME** (`tidemail_gmail::compose`): `PlainMessage::attachments` → `multipart/mixed` (body part, then each file base64, `Content-Disposition: attachment`; non-ASCII names as RFC 2231 `filename*` plus RFC 2047 `name`). `mime_for` maps extensions. `outbox::build` reads the copies (a missing copy is `Error::Invalid`: the draft stays local, the send is refused).
- **Gmail upload**: `GmailClient` sends raw messages over 4 MB (`UPLOAD_OVER`) to `/upload/gmail/v1/users/me/{messages/send, drafts, drafts/{id}, drafts/send}?uploadType=multipart` (JSON metadata, then `message/rfc822`). Smaller ones keep the JSON `raw` path. Research note: `docs/research/gmail-upload-size-limits.md`.
- **Sent copy**: `has_attachment` set; when Gmail confirms, its `body_state` goes to 0 so the body pass fetches Gmail's copy (`format=full`) and the reader lists the files. Before that, the local copy shows no file chips.
- **Forward**: `ReplyRef::source_message` (serde default). A new forward calls `Engine::forward_attachments(message, key)`: downloads (cache) the original's non-inline files and copies them into the draft. Inline images are not forwarded. An untouched forward with only its files is still "blank" (no draft kept).
- **Gmail drafts**: the import downloads a draft's non-inline files (`attachments.get` or inline data) into the draft's folder.
- Tests: gmail 2 (`multipart/mixed` with RFC 2231 names, upload URI for all four calls), sync 5 (copy, push, send, sweep, revision; 25 MB refused; discard sweep + fresh key kept; forward files; Gmail draft files). `cargo build`, clippy `-D warnings`, `cargo test --workspace` pass.
- Checked by screenshot (release, bench.db copy, Tide dark): a draft with `Q4 plan.pdf` (13 B) and `photo.jpg` (2.3 MB) reopened from Drafts shows both chips and "2.3 MB of 25 MB". Clicking "Attach" opens the Windows "Open" dialog (found by window class `#32770`). Not in shots: picking through the dialog and drag-and-drop (SendKeys into the native dialog was unreliable; the draft was seeded into the db copy).
- **Not checked against real Gmail**: upload URI, `filename*` display, Gmail's attachment list on the sent message.

### Open decisions (slice 7)

- Migration 0013 is taken: plan 005 (one folder per received attachment) must renumber its migration to 0014.
- The local sent copy shows no attachment chips until Gmail confirms and the body pass refetches it.
- `outbox::build` reads up to 25 MB of files while holding the DB lock (send and draft push). Fine on SSD; move the read out of the lock if the UI stutters on big sends.
- Each draft push re-uploads all files (Gmail has no partial update). A 20 MB draft costs 20 MB per idle pause while typing. Consider a longer push delay when files are attached.
- Files removed from a draft stay in its folder until the draft goes.
- Inline images of a forwarded original are dropped (the forward body is text).
- Drop target is the whole form; no "Drop files here" hint text, only the tint.

## Fix plans 001–003, 005, 006, 010 (2026-11-28, branch `phase3`, not pushed)

Plans in `plans/` (untracked; status in `plans/README.md`). 184 tests, clippy `-D warnings`, build pass.

- 001: AGENTS.md lint is `-- -D warnings`; `.github/workflows/ci.yml` (windows-latest: build, clippy, test). First CI run not watched yet: if `fxc.exe` is missing, set `GPUI_FXC_PATH` on the Build step.
- 002: `crates/db` test `upgrades_v5_database_with_rows` and helper `migrate_to` (extend for data-changing migrations).
- 003: Gmail HTTP client 15 s connect / 60 s read timeouts; `ApiError::MaybeSent` (send may have reached Gmail) cannot be undone.
- 005: received attachments saved under one folder per `attachment_id`; migration 0014 clears `attachments.local_path`; risky types are revealed in Explorer, not opened.
- 006: display names with control characters are RFC 2047 encoded; `In-Reply-To` is one token. `AttachmentPart::mime_type` is not sanitized (only from `mime_for` today).
- 010: sign-out opens a confirm overlay with draft and unsent counts. Not checked visually; `sign_out_losses` test covers only the empty case.
- `cargo fmt --check` fails on files untouched by these plans (e.g. `bench.rs`).
- Remaining plans: 004, 007, 008, 009, 011–014 (004, 007–009, 011 done below).

## Fix plans 004, 007, 008, 009, 011 (2026-11-29, branch `phase3`, not pushed)

189 tests, clippy `-D warnings`, build pass.

- 004: `crates/sync/src/queue.rs` holds the one loop and `backoff` for the action queue and the outbox.
- 007: batch retries use the jittered `RetryPolicy::delay` (`BATCH_BACKOFF`); a failing batch part logs its message id.
- 008: `drafts::store_remote` clears `push_at` only if the row's `updated_at` still equals the imported revision.
- 009: `html_to_text` remembers a missing closing script/style/head tag; 500 KB of unclosed tags takes ~23 ms.
- 011: with no console, stderr goes to `%LOCALAPPDATA%\Tidemail\tidemail.log`. Not checked by hand: start the release exe from Explorer, quit, look for the `---- tidemail … started` line.
- Left: 012 (Phase A needs a real Gmail account), 014 (Google console task). 013: see below.

## Plan 013: selectable plain-text body (2026-12-01, branch `phase3`, not pushed)

194 tests, clippy `-D warnings`, build pass. Spike and reasons: `docs/research/plain-text-selection.md`.

- `features/reader/text.rs`: the body is a read-only `Editor`. Its text is set only when the message or text changes, so a data-changed burst keeps the selection. The right-click menu has Copy and Select all. The editor's own search is off.
- Keys while the body has focus: Up / Down are bound again for `TidemailReaderText > Input`; `j`, `k`, `e`, Enter, Ctrl+Z and Escape reach the shell without help.
- The shell takes focus back when the focused element goes away (`on_focus_lost`), for example when an HTML message replaces a plain-text one. The test covers this with its own handler, not the real `Shell`.
- First headless GPUI tests (`#[gpui_kit::test]`). Dev-dependency: `gpui-pre` with `test-support`. Do not use `gpui-kit/test-support`: it pulls in gpui-fast, whose `taffy` pin conflicts. Update its version with gpui-kit. Do not glob-import `gpui_kit` in a module with these tests. About 40 more packages in `Cargo.lock`, none in the shipped build.
- Screenshots (fake mail): dark and light, code font and interface font, drag selection in both themes. A masked key is selected, and so copied, as the real key.
- Not checked: Ctrl+C into another app, the right-click menu, the j/k budget (first paint in the spike, old to new: 5 KB 16 to 23 ms, 200 KB 142 to 412 ms), screen readers.
- HTML mail in the webview probably cannot be copied (browser keys and menus are off). Not checked.
- Plan 014: `docs/privacy.md` is a draft, not committed or published. Found while writing it: sign-out leaves downloaded attachments on disk and does not revoke the Google grant.

## UX fixes 1-6 (2026-12-06, branch `phase3`, one commit per item, not pushed)

Plan: `C:\Users\saija\.claude\plans\t3-code-the-agent-majestic-thompson-of-6109eb53-9ac4-405f-89f3-f7b296e71886.md`. Issues: `docs/ux-fixes-handoff.md`. 225 tests, clippy `-D warnings`, build pass. Checked by screenshot in a debug build on a copy of `bench.db` (scripts in `%TEMP%\reader-shot`: `shot.ps1`; the spike as `spike-6a.patch`).

- **6A spike (not kept):** `ContextMenuRequested` (`ICoreWebView2_11`) fires only with default menus on and **only when the right-click is on selected text**. Host scripts read and select text with page scripts off.
- **1 No accounts** (08c8118): `ui::no_accounts` with "Add account" in the list and Drafts.
- **4 Collapse** (7b1ba62): ACCOUNTS / LABELS headings collapse; `accountsCollapsed`, `labelsCollapsed` in `settings.json`.
- **3a Toasts** (1efa897): icon, coloured edge, close button; notices count down only while the window is active; "Message sent" / "Message not sent" from `Notifier::send_finished`.
- **5 Formatting** (5885b4b): button row and Ctrl+B / Ctrl+I in compose (`compose/format.rs`).
- **6B Copy in HTML mail** (650e79e): Ctrl+C / Ctrl+A in the reader, native Copy / Select all menu on selected text. Checked with the real clipboard (saved and restored).
- **2 Sign-out** (0f29593): migration 0015 `accounts.signed_out`. "Keep the mail on this PC": token deleted, no sync, account muted and read-only with "Sign in" (sidebar, accounts panel, Ctrl+K). Untried unsent mail goes to Drafts; mail that may have reached Gmail is held until sign-in. "Delete" also deletes downloaded attachments and names what goes. Checked by setting the flag in a db copy (no real sign-out).
- **3b Notifications** (18da0cf): `Notifier::new_mail` from a regular poll only; `notify.rs` shows one toast per poll and account, not while the window is active; click opens the thread. Setting `notifications` (on by default), Ctrl+K "New mail notifications". Start menu shortcut with AUMID, created once (debug: `Tidemail (dev).lnk`, now on this PC). One test toast seen; the click on it was not tested.

### Open (UX fixes)

- `docs/privacy.md` (untracked draft) is updated for the new sign-out; it is not committed.
- A toast click works only while Tidemail runs (no COM activator).

## Phase 3 slice 8 status (2026-12-07, branch `phase3`)

Autocomplete.

- **Data** (`crates/app/src/contacts.rs`): when a compose form opens, one scan of `messages` (`read::for_each_address_row`: sender, `to_text`, date) on the background executor builds the candidates. Own account addresses are never suggested. People you wrote to (you are the sender) rank first by sent weight; the rest by received weight. Each message weighs `0.5^(age / 90 days)`. The newest non-empty name wins. Bcc of sent mail is not stored, so it does not count.
- **Match**: the typed part is the text after the last `,` / `;` before the caret; it matches the start of the address, of the name, or of a name word (case-insensitive). Addresses already in the field are left out. Six at most.
- **Keys**: the field's wrapper gets key context `TidemailSuggest` while the list shows; Up / Down move, Enter and Tab pick, Esc closes only the list (a second Esc closes the form). Mouse down on a row picks it. A pick replaces only the typed part (keeps the field's scroll and undo) and adds ", ".
- Tests: contacts 6 (ranking, recency, own addresses, matching, token, pick), compose 2 (type, Down, Enter, Tab; Esc), db 1.
- Checked by screenshot (debug, bench.db copy, Tide light): "fr" lists six Freyas; Down + Enter, then "br" + Tab, then "qu"; the long To field keeps the caret in view; Esc closes only the list.
- Not measured: the scan time on a large real mailbox (bench.db, 50k messages: the list was ready within 1.5 s of opening the form).

## Plan 012 Phase B: a retried send is not delivered twice (2026-12-07, branch `phase3`)

- Every queued message gets its own `Message-ID: <{draft-key-style id}@tidemail.invalid>` (`outbox::new_message_id`, written by `PlainMessage::to_rfc822` after Date). Drafts saved to Gmail get none (Gmail adds one).
- `send_queued`: when the row had an attempt before (`attempts > 0`, e.g. after `MaybeSent`), it first runs `list_message_ids(query = "rfc822msgid:<id> -in:drafts")`. A hit is confirmed like a send; a miss or a failed search sends as before. No new `GmailApi` method: the existing `messages.list` query does it.
- Fake: `send_then_fail` (Gmail stores the message, the answer is lost), `id_searches`. Tests: retry finds the message and sends once; a first attempt does not search.
- **Built before Phase A** (the plan put A2 first). Safe either way: if Gmail replaces our Message-ID, the search misses and the retry sends, as before. Phase A step A2 tells whether it works: send one message, then "Show original" in Gmail web must show `@tidemail.invalid>`. Also check that `rfc822msgid:` finds a message seconds after the send (search lag).

## Next

1. Phase 3 is built (slices 0-8). Left: plan 012 Phase A (the operator with a real account: the checks under "Not checked against real Gmail", and A2 above), plan 014 (operator console steps), the end-of-phase gate (release build, bench). Phase 2 leftovers ("Not done yet") stay open.
2. Open from 1G-U3b:
   - `plainTextMono` defaults to on (the plan listed the interface font for plain-text mail). On, because plain-text mail is where keys and logs arrive and masking only works in the code font. Flip the default if plain-text letters read worse in mono.
   - Raw headers (the plan's other code-font use) do not exist yet; use the code font when they do.
   - Done (plan 013, 2026-12-01): text in the native plain-text body can be selected and copied.
   - Machine has Google Sans / Google Sans Code / Google Sans Flex installed system-wide; the bundled fonts share those names. Check on a clean PC that the bundled files are the ones drawn.

## Requests

### From the reader agent (1G-B): resolved

1. DirectComposition off: replaced by the vendored `topmost = false` patch (see 1G-B status).
2. `Reader::new(state, window, cx)`: accepted.
3. j/k budget: solved by swapping bodies in place, not by counting the title event.
