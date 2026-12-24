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

## Next

Nothing is planned. Pick from the open decisions below.

Found 2026-12-24, not fixed: if the app stops during an upgrade from a schema before 21, the next start skips `regroup_all`, `mark_all_archived` and `index_all_projects` (`migrate` in `crates/db/src/lib.rs` runs them only with the last migration, and decides by the version at start). The inbox groups, Archive and projects then look empty; no mail is lost.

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
- `crates/db/src/rules.rs`, `crates/app/src/state.rs` (`set_project`, `offer_rule`, `pick_rule`)
