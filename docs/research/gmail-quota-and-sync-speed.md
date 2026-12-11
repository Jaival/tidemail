# Gmail API quota and sync speed

Researched and measured 2026-12-11 on the user's own project and account.

## Answer

- Google changed the Gmail quota on 2026-05-01. `crates/gmail/src/quota.rs` and `docs/SPEC.md`
  ("250 quota units/user/second") still hold the old numbers.
- The first sync is slow mostly because bodies are fetched during the list pass. Each backfill page
  lists 100 ids (Gmail's default) and then fetches 50 bodies, so about 60 % of the quota goes to
  bodies before the list is complete.

| | In the code | Quota page |
|---|---|---|
| Limit per user | 250 units/s | 6,000 units/min |
| `messages.get`, metadata | 5 | 20 |
| `messages.get`, full / raw | 5 | 60 |
| `drafts.get` | not listed | 20 (60 for full / raw) |
| `messages.list` / `history.list` | 5 / 2 | 5 / 2 |
| `drafts.create` / `drafts.send` / `messages.send` | 10 / 100 / 100 | 10 / 100 / 100 |

Calls in a batch count one by one. Google allows 100 calls per batch and recommends at most 50.

## Measured

Units use the new costs.

| What | Messages per minute | Units per minute |
|---|---|---|
| Tidemail, list pass with bodies in between (from row ids, approximate) | about 160 | about 8,000 |
| Tidemail, bodies only (90 s sample) | 167 | about 10,000 |
| Unpaced test, metadata, 60 s | 563 accepted, 419 refused | 11,260 |
| Unpaced test, full, 60 s | 245 accepted, 26 refused | 14,700 |

- The project gets more than the documented 6,000 units/min, at least for a minute.
- Gmail accepts a burst (428 metadata gets in the first 10 s) and then refuses. The unpaced totals
  include that burst; the sustained limit was not measured.

## What it means for the design

- List first, bodies after: at about 10,000 units/min the list alone runs at about 500 messages
  per minute (estimate), against about 160 now.
- The total work does not shrink: a message costs 20 + 60 units. All 6 months of bodies still take
  about as long as before.
- Use the real costs in the token bucket, and drop the fixed 1 s pause (`Config::batch_gap`), which
  throttles a second time. Tune the sustained rate with a paced run.

## Sources

- <https://developers.google.com/workspace/gmail/api/reference/quota>
- <https://developers.google.com/workspace/gmail/api/guides/batch>
