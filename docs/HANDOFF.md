# Tidemail handoff

Phase 4 (inbox groups, projects; ADR 0005) is built. History up to 2026-12-16 (Phases 1-3, slices 1-4 detail, plan 012 results): `docs/handoff/archive/2026-12-17.md`; older: `docs/handoff/archive/2026-12-10.md`.

## Done

- Phase 4 slices 1-3 merged (PRs #15, #16, #17).
- Slice 4, Projects: branch `projects` (`a4b96fb`..`67ecf61`, migration 0021), PR #19, merged 2026-12-19. Cross-checked by Opus, 3 fixes.
- Slice 5, project rules and suggestions: branch `project-rules` stacked on `projects` (`0f2db0e`, `50e4630`, `00ce92b`, migration 0022, `plans/023-project-rules.md`), PR #20, merged 2026-12-19. Rules live in `crates/db/src/rules.rs`. A poll puts new received mail from a rule's sender or domain in its active project (`apply_project_rules` in `crates/sync/src/syncer.rs`). After `p` the toast offers "Always for this sender"; Ctrl+K "Project rules for this sender…" sets and stops sender and domain rules; the reader shows "Add to <project>?" with Add and ×; the `p` picker lists the suggestion first. Cross-check (Gemini 4 Neon): 4 found, 4 fixed. Build, clippy, tests pass (db 21, sync 87, app 115).
- Checked by eye on fake mail (`bench.db` copy, Tide & Command, dark & light): `PROJECTS` section, `Projects` tab, neutral project row tags, reader suggestion row, and toast offer. Found and fixed Tide's narrow floating toast wrapping `"Added to project …"` beside `"Always for this sender"` (stacked action row in `crates/app/src/features/palette/toast.rs`; cross-checked by Opus: pass). Checked by the user on the real mailbox 2026-12-19: both slices OK (backup from before 0019-0022: `%LOCALAPPDATA%\Tidemail-backup-2026-12-19-before-0021`).
- Plan 014 DONE 2026-12-19: the OAuth app is In production and sync works 8 days later without a new sign-in.
- PR #22, merged 2026-12-20: project rules also apply after a full id diff (history expired), to mail newer than `last_sync_at` (`full_diff` in `crates/sync/src/syncer.rs`). Old mail from a backfill is not sorted, by decision (ADR 0005).
- PR #23, merged 2026-12-20: both sign-out choices revoke the grant at Google (`revoke` in `crates/gmail/src/auth.rs`), which also signs out the account's other PCs (ADR 0004). "Sign out and delete" removes the token before the mail. Checked by the user with a real account. Not checked: the offline toast on screen.
- Attachment download percentage: PR #26, merged 2026-12-20. Not yet checked with a large download from real Gmail.
- Installer (`installer/tidemail.iss`, Inno Setup 6, per user; steps in `README.md`). Tested on fake mail: install, update, uninstall, and the block while Tidemail runs. Not cross-checked (reviewer limit reached).
- Text size setting (90-150 %: Appearance > Fonts, `Ctrl+=` / `Ctrl+-` / `Ctrl+0`, palette): PR #28. Sizes use `ui::rem`; HTML bodies use the WebView2 zoom. Cross-check (Gemini 4 Neon): 5 found, 5 fixed. The base of `ui::rem` must be `theme::FONT_SIZE`, because the library's `Root` sets the window rem to the theme font size on every frame. The missing `Ctrl+=` step was an older `settings.json` write that finished last; writes now run in order. Known: at 125-150 % in the smallest window, the last reader toolbar buttons are cut off (keys and `Ctrl+K` work).
- Database upgrade: runs in one transaction (`migrate` in `crates/db/src/lib.rs`). Before, an upgrade that stopped in the middle left the inbox groups, Archive and projects empty. Tested by killing the upgrade of `bench.db` copies. A database that was already left empty this way is not repaired; nothing was released before the fix.
- Code quality review, 2026-12-25: five PRs, all cross-checked by Gemini 4 Neon. Merged 2026-12-29 after the user tried the test build with the real mailbox. What each one leaves open is in its text.
  1. PR #39 `safe-sending` (base `main`): a message is not sent twice and not lost.
  2. PR #40 `mail-content` (base `main`): what the reader, replies and drafts show.
  3. PR #41 `sync-and-sign-in` (base `safe-sending`): sync, sign-in and opened messages after a failure. Has slice 1 (engine) of `plans/025-sync.md`.
  4. PR #43 `projects-and-accounts` (base `sync-and-sign-in`): project renames, files of deleted accounts, an error box at a failed start.
  5. PR #44 `clean-up` (base `projects-and-accounts`): test folders, the editor spike, old comments, search snippets without HTML.
- Activity and the status line (`plans/027-activity.md`), 2026-12-25: branch `activity`. It holds both stacks (#32 to #44, joined without the unused import `Snippet`) and its own commits. Cross-checked by Gemini 4 Neon per commit.
  - The engine tells one entry per request and per message (`RunningAction`, `RunningSend` in `crates/db/src/types.rs`), and says `Syncing` only while it lists mail or after "Sync now".
  - One list of jobs (`crates/app/src/features/status/jobs.rs`) feeds the status line and the panel (`panel.rs`). `track.rs` keeps "Just done".
  - Looked at with fake states on a copy of `bench.db`: Tide and Command, dark, light and high contrast, 100 % and 150 %, 900 px and wide.
  - Tried on 2026-12-26 with a fake Gmail server (a throwaway build, not in the repo) on a copy of `bench.db`: archive, trash, label, move, star, undo, compose, reply, forward with files, draft, project rename, download, first sync, message text, sign-out and sign-in, offline, refused sign-in, an account that fails, failed actions and sends with Retry, Edit and Dismiss; Tide and Command, dark, light and high contrast, 900x640 and 150 %. The user tried the test build with the real mailbox on 2026-12-29: OK.
  - Three faults found there and fixed: an action behind a failing one stood under "Now" without end; "Sign in" on an account that exists said "Added … downloads the last 6 months"; a click in an HTML message did not close the panel.
  - Left open (not from this branch): in compose, Esc does nothing while no field has the focus; `e` on an archived thread in the search results archives it again; Gmail errors that cannot pass (400) are retried like others (8 times for actions, 3 for sends).
- Release workflow (`.github/workflows/release.yml`), PR #46, merged 2026-12-29: a pushed tag builds the Windows installer and makes a draft release. `v0.2.0` is a draft; it still needs the Visual C++ runtime on the PC.
- 0.2.1, for other people, branch `other-users`, 2026-12-29. Decided by the user: anyone may use the app, MIT licence, no Google client in the app or in GitHub secrets; each user makes their own.
  - `docs/google-sign-in.md` is the guide. Without a valid `config.toml`, "Add account" shows a toast with "Open the guide".
  - The Visual C++ runtime is built into the exe (`.cargo/config.toml`), and the installer offers the WebView2 download page if WebView2 is missing.
  - The installer has the licence texts: `cargo-about` lists the libraries (`about.toml`), `installer/licenses/` has the icons and the WebView2 loader, the fonts have their own files.
  - Not tested: a Google client with the audience "Personal" (the guide recommends it for one account, from Google's help pages).
- 0.2.4, animations (`plans/026`), three groups: PRs #48, #49, #50, merged 2027-01-01 and 2027-01-02. Feature code names a motion from `crates/app/src/motion.rs`; the mail list moves only for one mail that the user acted on (`features/list/glide.rs`). In Command the list stays open after an archive (decided by the user).
  - Bench before and after group 3, charger connected: the app budgets pass and are the same. `bench-all` still exits 1, on the version before too. Run it with the charger connected: on battery a cold launch takes about 600 ms instead of 250 ms.
  - One start per `bench-all` run takes about 1.1 s, shortly after the database bench that runs first. Without that, every start took 249 to 296 ms.
  - "Search per keystroke" p95 is 33 to 48 ms (budget 30); it was 12 ms until 2026-11-21 and 44 ms on 2026-12-12. Ruled out: the code (the November code is as slow), the SQLite version, the file (a new `fakegen` file is as slow), `mmap_size` and the page cache. Left: something on the PC. Not found what.

## Next

- Linux (0.3.0), then macOS (0.4.0): planned, not approved by the user. The app does not compile there yet, and `docs/SPEC.md` says Windows only. The user has no Mac or Linux PC to test on.

## Open decisions

- Gmail filters in Tidemail: need the scope `gmail.settings.basic` and a new sign-in. Plan 014 is done, so this can be decided now.

## Gotchas

- Project-wide rules (real mailbox, release exe, clipboard, line endings, `cargo fmt`, untracked `plans/`): `AGENTS.md` → Gotchas.
- Python edit scripts on Windows: open files with `encoding='utf-8'` and keep CRLF; the default cp1252 broke a `×` once.
- `plans/README.md` numbers: 022 is slice 4 (no plan file), 023 is slice 5.
- Gmail always replaces a client `Message-ID`; do not build on it.
- A toast click works only while Tidemail runs (no COM activator).

## Read first

- `docs/adr/0005-projects-and-inbox-groups.md`
- `plans/023-project-rules.md`, `plans/README.md`
- `crates/db/src/rules.rs`, `crates/app/src/state/projects.rs` (`set_project`, `offer_rule`, `pick_rule`)
