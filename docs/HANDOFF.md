# Tidemail handoff

Phase 3 goes to `main` with PR #4 (2026-12-12). History of every phase (benches, slice notes, per-slice open decisions): `docs/handoff/archive/2026-12-10.md`.

## Done

- Phase 3 "Compose" slices 0-8 (slice 8 autocomplete: `f1ed455`). Decisions: `docs/adr/0004-compose-and-drafts.md`.
- Fix plans 001-011 and 013 (`plans/README.md` has the status rows).
- UX fixes from the user's real-Gmail test: no-accounts screen `08c8118`, collapsible sidebar `7b1ba62`, toasts `1efa897`, compose formatting `5885b4b`, copy/menu in HTML mail `650e79e`, sign-out keep-or-delete `0f29593` (migration 0015), new-mail notifications `18da0cf`.
- Duplicate-send check (#7, replaces plan 012 Phase B): every message is sent through a Gmail draft. After a lost answer the retry sends the same draft again; "not found" means it was sent (`send_through_draft` in `crates/sync/src/outbox.rs`, migration 0016). Tested with the fake Gmail. Real account, build of 2026-12-12: a new message and a reply each arrived once, in one thread, and left no draft. A lost answer was not provoked on the real account.
- Audience decided (2026-12-10): the app is for the user only. OAuth app set to "In production" (unverified) on 2026-12-11; signed in again with a production token.
- Privacy policy and homepage published from branch `gh-pages`: <https://jaival.github.io/tidemail/>, <https://jaival.github.io/tidemail/privacy.html> (source `docs/privacy.md`).
- Sign in offered when Google refuses the token (`ff0e4ac`, #5). Search clear button in the title bar (`0cf3de5`, #6; checked by eye 2026-12-11).

- Sync speed (2026-12-12): real quota costs at 170 units/s, no fixed pause, list first, then 30 days of bodies, then "Synced"; the rest in the background. Measured limits: `docs/research/gmail-quota-and-sync-speed.md`.
- Sync details panel (click the status line or Ctrl+K), "Sync now" there, in Ctrl+K and on F5.
- #9: transactions take the write lock first. #10: a sign-in without the Gmail permission says so, also in the browser. #11: Enter in search waits for the running query. #8 is not a bug: the plain part is the typed text, HTML hides leading spaces.
- Progress bar in the status line (2026-12-12, asked for by the user): upload of a message (`crates/gmail/src/upload.rs`, `Inner::with_progress`), first sync, message text, 10 or more actions. Checked by eye with actions on fake mail in all three presets; the upload percentage was measured on real Gmail, its bar not yet confirmed by eye.
- Mail over 4 MB never left the PC ("Metadata part is too large", since slice 7): the multipart upload had spaces before its boundary. Fixed 2026-12-12; real Gmail accepts the format (a 5 MB `drafts.send` to a draft id that does not exist answers 404 `notFound`, the old format 400), and a mail with a 15 MB attachment went out from the user's account.
- Mark all read in view (Shift+U, button in the list header), from branch `mark-all-read`.

- End-of-phase gate (2026-12-12): release build done; build, clippy and tests pass. Bench: all app budgets pass except the first launch of a new exe (1.5 s, as after every build). "Search per keystroke" fails at p95 44 ms (budget 30): the PC, not the code. The 2026-11-24 code, which passed then, also gives 44 ms today on the same `bench.db`. The user accepted this for the merge (2026-12-12).

- Paper layout removed (2026-12-12, plan 017, asked for by the user): Tide and Command remain; its colours are the themes "Paper dark" and "Paper" (ADR 0002, amended).
- Own icons everywhere (2026-12-12, plan 018; the last Lucide ones replaced at the user's request): `crates/app/assets/icons/tide-*.svg`, sources in `docs/design/icons/`, rules in `DESIGN.md`. Checked in the app at 125 % scale, not at 100 %. Compose, Reply, Reply all and Forward icons are in the assets for plan 015. Bench: every budget passes except cold launch, which missed 400 ms in most runs for both this code and `c207172`, measured in turns on the same PC (2026-12-12).

- Plan 015 (2026-12-12, branch `reply-fits-mouse-paths`): a reply always shows Send and three lines of text, the list gives way in a narrow window, buttons for Compose / Reply / Reply all / Forward, clickable hint bar, From by keyboard, time on the open message, "Sign-in needed" before the queue, right-click menu on thread rows and search results. Checked by captures on fake mail in both presets at 900x640 and 1152x720. Bench (2026-12-13, on `ui-polish`, so with plan 016): j/k p95 6-15 ms on a quiet PC (budget 50). Cold launch and scrolling miss their budgets in some launches, for `main` (`a635333`) as well: in 16 launches each, run in turns, 3 of `main` and 3 of `ui-polish` dropped frames, and 2 against 1 took over 400 ms. "Search per keystroke" p95 varied between 10 and 42 ms. One `bench-all` run stopped in the app part; its error text was not kept, and it did not come back in 38 later launches.

- Phase 4 slice 1, inbox groups (merged 2026-12-14, PR #15, plan 019, migration 0018): tabs Main / Updates / Bulk, `1` `2` `3`, `t` sets the group of a sender or domain (Ctrl+Z undoes), the Inbox number and notifications cover Main only. The group is one more `thread_labels` key, written by `write::recompute_thread`; list queries are unchanged. The first start sorts stored mail once: 0.2-0.4 s on the 50,000-message `bench.db`. Also fixed: a click on a toast opened the thread under it. Checked by captures on fake mail in both presets, light and dark. Tried by the user on the real mailbox (2026-12-14): the groups are right. Bench, three rounds in turns with `main` (`c5e91df`): no difference; cold launch misses 400 ms for both while the PC is busy, and the last round of this branch passes every budget. After the migration an older exe refuses the database.

- Sync after a label change on the whole mailbox (2026-12-14, in PR #15, found on the real mailbox): the poll fetched every message Gmail's history named, also mail outside the 6-month window, and new mail waited. Label changes are now applied from `history.list` without a fetch (`apply_label_changes` in `crates/sync/src/syncer.rs`), and changes on mail that is not stored are skipped. An action on a thread that is gone from Gmail (404) is dropped instead of retried 8 times. On the real mailbox a 39-hour gap then caught up in under 30 s.

- Phase 4 slice 2, Archive all and the Archive list (2026-12-14, branch `archive-all`, plan 020, migration 0019): `Shift+E`, Ctrl+K and a header button archive an inbox group ("Older than 30 days" / "All", starred threads stay), undo for 10 s; `g a` opens the Archive list, where `e` moves a thread back to the inbox. Equal label changes go to Gmail together (`batch_of` in `crates/sync/src/actions.rs`); a thread that may have mail older than the sync window goes alone, because `batchModify` takes message ids and that mail is not stored. Checked by captures on fake mail in both presets, light and dark. 7,838 threads with 6 messages each: archive 2.0-2.2 s, undo 3.3 s; the window answers within 15 ms meanwhile. The PC has slow periods in which everything, `main` too, takes 4 times as long. Not tried on real Gmail yet. After the migration an older exe refuses the database. PR #16 (2026-12-15): a review by Gemini 4 Neon found three undo defects, fixed in `fce383c` (undo and the sender decide on a row under the write lock; a large ticket stays undoable after small actions; mail that arrived in the undo window gets Gmail's labels again after an undo).

- Phase 4 slice 3 part A, labels from Gmail (2026-12-15, branch `labels-sync` on top of `archive-all`, plan 021, migration 0020; the user saw on the real mailbox that label changes in Gmail did not arrive): the label list is read at start, on "Sync now" (F5) and at a poll when the last read is 5 minutes old (`Config::label_interval`). Renamed and hidden labels follow; a label deleted in Gmail leaves Tidemail, its mail stays. Hidden labels (`labelHide`) leave the sidebar only. An answer without `INBOX` deletes nothing. Gmail filters are not read: that needs the scope `gmail.settings.basic` and a new sign-in (open decision).
- Phase 4 slice 3 part B, labels from Tidemail (2026-12-16, branch `labels-sync`, plan 021, merged PR #17): create a label from the `l` picker (it labels the thread too), rename, hide or show, delete from Ctrl+K in a label view or a right-click on a sidebar label. Online only, not queued; offline shows an error. Delete confirms with the thread count; mail stays. Nested labels: only the one label changes, its children keep their names.
- Phase 4 slice 4, Projects (2026-12-16, branch `projects`, migration 0021, ADR 0005): a project is the Gmail label `Projects/<name>`, joined across accounts by `p:<lowercase name>` in `thread_labels` and denormalized `threads.project`. Tide gets a collapsible `PROJECTS` section above `LABELS` with unread counts and right-click menu; Command gets a clickable `Projects` tab and `g p` hint. `p` puts a thread in a project (replacing any previous project, keeping `INBOX`, and creating `Projects/<name>` offline through the action queue with automatic promotion or 409 adoption on reconnect); `g p` goes to an active project. End (`labelListVisibility = labelHide`) removes the project from navigation and pickers while keeping its threads' labels, and Ctrl+K opens ended projects again (`Reopen project`). Rename refuses taken names across accounts; delete confirms with the thread count and keeps mail. Existing user labels can become projects via "Make `<name>` a project" (renamed to `Projects/<name>`). Thread rows show a neutral project text tag (hidden in that project's own view). After migration 0021 an older exe refuses the database.

## Plan 012 Phase A results (real account, 2026-12-11)

Reported by the user or read back from Gmail with the Gmail connector.

| Check | Result | Seen |
|---|---|---|
| Send to self (To + Cc) | pass | One copy in Sent; Cc `+cc` kept |
| Attachment upload, `filename*` | pass | `résumé ✓ test.txt` arrived with its name |
| Reply-all threading | pass | Reply sent from Tidemail landed in the same Gmail thread; To and Cc as expected |
| Reply uses Reply-To | pass | User: Reply to a GitHub notification filled `reply+…@reply.github.com` |
| Drafts round trip | pass | Draft appeared in Gmail web; the web edit arrived in Tidemail; a draft send (`drafts.send`) left no draft |
| HTML part in Gmail web and Gmail app | pass | User: bold, list, link look right |
| Client `Message-ID` kept | **fail** | Gmail replaces it on `messages.send`, `drafts.create` and `drafts.send` (also rewrites `Date`); `drafts.send` returns a new message id. Throwaway test program, results on #7 |

## Next

Plans 015 and 016 are merged (PRs #13 and #14, 2026-12-13).

1. Phase 4 (inbox groups, projects): designed 2026-12-13, `docs/adr/0005-projects-and-inbox-groups.md`. Slices 1-3 are merged (PRs #15, #16, #17). Slice 4 (Projects) is built on `projects` (migration 0021) and cross-checked by Claude Opus (pass; 3 findings fixed). Next: test on the real mailbox (back up `mail.db` first), merge, then slice 5: project rules and suggestions.
2. Plan 014: on or after 2026-12-19, sync must still work without a new sign-in (Testing tokens expired after 7 days). Then set plan 014 DONE. Does not block Phase 4.
3. By eye, the user, on real mail: the UI of plans 015 and 016 was checked on fake mail only.

## Open decisions

- Attachment downloads show "Downloading …" without a percentage.
- Gmail filters in Tidemail (show or edit): need the scope `gmail.settings.basic` and a new sign-in. Recommended: decide after plan 014.
- Missing in sync: the user named the progress bar for sending and other states (done). Downloading all mail was offered and declined (the window stays 6 months).
- Sign-out does not revoke the Google grant.
- By eye, at the next fresh sign-in (the user): first-sync tray icon, long sign-in notice.

Closed 2026-12-11: compose stays Markdown with buttons (ADR 0004). Gmail 503 errors: not investigated unless they come back.

## Gotchas

- Project-wide rules (real mailbox, release exe, clipboard, line endings, `cargo fmt`, untracked files): `AGENTS.md` → Gotchas.
- A toast click works only while Tidemail runs (no COM activator).
- Screenshot scripts live in `%TEMP%\reader-shot` (outside the repo); they target the release exe.
- Gmail always replaces a client `Message-ID`; do not build on it.
- The Gmail connector's search index lags minutes behind; read a thread by id to check a fresh send.

## Read first

- Issue #7, `crates/sync/src/outbox.rs`, `crates/sync/src/drafts.rs`
- `plans/done/012-real-gmail-check-and-idempotent-send.md`, `plans/014-oauth-app-in-production.md`
- `docs/adr/0005-projects-and-inbox-groups.md`, `docs/adr/0004-compose-and-drafts.md`
- `docs/SPEC.md`
