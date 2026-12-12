# Gmail API quota and sync speed

Researched and measured 2026-12-11 on the user's own project and account.

## Answer

- Google changed the Gmail quota on 2026-05-01. `crates/gmail/src/quota.rs` and `docs/SPEC.md`
  held the old numbers ("250 quota units/user/second") until 2026-12-12.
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

### Paced runs (2026-12-12)

Batches of 10 metadata gets; 4 to 5 minutes each.

| Pace | Units per minute accepted | Refused |
|---|---|---|
| 100 units/s (documented limit) | 5,995 | 1 of 1,200 |
| 130 units/s | 6,640 | 232 of 1,560 |
| 170 units/s | 9,960 | 48 of 2,040 |
| 250 units/s (slowed by retries) | 5,260 | 536 of 1,850 |
| Token bucket as shipped, metadata | 6,700 (335 messages) | 141 of 1,841 |
| Token bucket as shipped, full | 9,600 (160 messages) | 11 of 861 |

- Above the documented limit the result varies from run to run: Gmail sometimes refuses everything
  for some seconds.
- Lowering the rate on every refusal drops it to the floor during such a burst (261 messages per
  minute, 125 full). The bucket counts refusals within 10 s once and never goes below 50 units/s.
- Also changed on the quota page: `attachments.get` 20, `threads.trash` 20.

## What it means for the design

- List first, bodies after: the list alone runs at 335 messages per minute (measured), against
  about 160 before.
- The total work does not shrink: a message costs 20 + 60 units. All 6 months of bodies still take
  about as long as before.
- Done 2026-12-12: real costs in the token bucket (170 units/s at most), no fixed pause, list first.

## Sources

- <https://developers.google.com/workspace/gmail/api/reference/quota>
- <https://developers.google.com/workspace/gmail/api/guides/batch>
