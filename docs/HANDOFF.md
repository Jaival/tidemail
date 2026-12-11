# Tidemail handoff

Branch `phase3`, pushed 2026-12-11 (no PR yet). History of every phase (benches, slice notes, per-slice open decisions): `docs/handoff/archive/2026-12-10.md`.

## Done

- Phase 3 "Compose" slices 0-8 (slice 8 autocomplete: `f1ed455`). Decisions: `docs/adr/0004-compose-and-drafts.md`.
- Fix plans 001-011 and 013 (`plans/README.md` has the status rows).
- UX fixes from the user's real-Gmail test: no-accounts screen `08c8118`, collapsible sidebar `7b1ba62`, toasts `1efa897`, compose formatting `5885b4b`, copy/menu in HTML mail `650e79e`, sign-out keep-or-delete `0f29593` (migration 0015), new-mail notifications `18da0cf`.
- Duplicate-send check (#7, replaces plan 012 Phase B): every message is sent through a Gmail draft. After a lost answer the retry sends the same draft again; "not found" means it was sent (`send_through_draft` in `crates/sync/src/outbox.rs`, migration 0016). Tested with the fake Gmail; a normal send with the new build is not yet checked on the real account.
- Audience decided (2026-12-10): the app is for the user only. OAuth app set to "In production" (unverified) on 2026-12-11; signed in again with a production token.
- Privacy policy and homepage published from branch `gh-pages`: <https://jaival.github.io/tidemail/>, <https://jaival.github.io/tidemail/privacy.html> (source `docs/privacy.md`).
- Sign in offered when Google refuses the token (`ff0e4ac`, #5). Search clear button in the title bar (`0cf3de5`, #6; checked by eye 2026-12-11).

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

Order decided 2026-12-11.

1. #7: after the next release build, send one new message and one reply from the real account (each must arrive once, no draft left). Then close #7 and set plan 012 DONE.
2. Sync speed (`docs/research/gmail-quota-and-sync-speed.md`): real quota costs, no fixed pause between batches. List all mail first, then bodies of the last 30 days, then show "Synced"; the other bodies (6 months) follow in the background.
3. Sync details panel (click the status line): last sync and next check, bodies left, window and backfill %, last error with its time. "Sync now" in the panel, in Ctrl+K and on F5.
4. #9 (`prefetch: database is locked`), #8 (stray spaces in the plain-text part), a re-sanitize test, #10 (failed sign-in says "Signed in" and "Offline"), #11 (Enter right after typing in search).
5. Branch `mark-all-read` (`81916d5`, Shift+U): review, rebase on `phase3`, run the checks, merge.
6. End-of-phase gate: release build and bench.
7. Plan 014: on or after 2026-12-19, sync must still work without a new sign-in (Testing tokens expired after 7 days). Then set plan 014 DONE.

## Open decisions

- The user feels something is missing in sync; not known what. Talk about it when everything above is done. Downloading all mail was offered and declined (the window stays 6 months).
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
- `plans/012-real-gmail-check-and-idempotent-send.md`, `plans/014-oauth-app-in-production.md`
- `docs/adr/0004-compose-and-drafts.md`
- `docs/SPEC.md`
