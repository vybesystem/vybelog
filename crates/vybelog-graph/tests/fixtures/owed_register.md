# Owed work outside any track

A synthetic register in the format the importer reads (docs/07 §8). Every row is invented for the tests; each
exercises one section shape or one status phrasing.

## 1. Put on a track

| Id | What | Source | Track |
|---|---|---|---|
| OW-1 | The ledger drops a reversed fee | R-1 caveat clm-000000000001 | Done in R-2: crate-a 1a2b3c4, crate-b 5d6e7f8 |
| OW-2 | The sweep runs twice on a restart | dec-000000000002 point 3 | The next crate-a change; **Done** in R-3 (crate-a 9a8b7c6) |
| OW-3 | A retry loses its idempotency key | R-4 | Later: with the queue's next change; **stays open** |
| OW-4 | The console shows a stale balance | R-5 | Before the launch; **taken** by part P-1 (dec-000000000004) |
| OW-5 | A second index on the archive | R-6 | The next schema change; **Dropped** in R-7: nothing reads it |
| OW-6 | The legacy flag stays set | R-6 | The next crate-b change; **Kept**, the replay needs it |
| OW-7 | The old exporter | R-8 | Later; **closed**: replaced by the new one |
| OW-8 | A guard on the empty batch | R-8 | The next run; **Closed as moot** in R-9 |
| OW-9 | A check on the night job | R-9 | The next run; **Set aside as met** (R-10) |
| OW-10 | The live suite's slow start | R-10 | The next live run; **met** in R-11 |
| OW-11 | The mask on the export | R-11 | The next crate-a change; **NARROWED** by R-12 to the name field |
| OW-12 | The report's missing rows | R-12 | The next report; **Still owed under this row**: the totals |
| OW-13 | The first writer of a status | R-13 | The first writer of the status; **its trigger fired** in R-14 |
| OW-14 | The pilot's first month | R-14 | Later; **trigger now** the first month |
| OW-15 | The product path | R-15 | Not scheduled (the product path) |
| OW-16 | Two halves of a migration | R-16 | R-17 for the rules, R-18 for the indexes; the rules half done in R-17 (crate-a 1111111) |
| OW-17 | The console's two fields | R-17 | The next console change; **Done for the two console fields** in R-18 |
| OW-18 | The limit on the applications | R-18 | R-19; the limits **built** in R-19 (crate-b 2222222) |
| OW-19 | The cleanup of the old shims | R-19 | R-20 |
| OW-20 | The release tool does not renew its certificate | R-20 | The next crate-c change |
| OW-21 | A sweep of the old rows | R-21 | R-22 for crate-a, R-23 for the rest; crate-a's half done in R-22; the rest done in R-23 (crate-b 3333333) |
| OW-22 | The command's flags `run|stop|status` | R-22 | Done in R-24 (crate-a 4444444) |
| OW-23 | The runner's half-done parts | R-23 | R-25; Half done in R-25: the first two parts |
| OW-25 | A row after a gap in the ids | R-25 | The next crate-d change |

## 2. Waiting on the user

None of these blocks a run.

| Id | What | Unblocks |
|---|---|---|
| OW-30 | The provider account and the sender name | Messages on a site |
| OW-31 | The signing approval | The release; **Done** by the approval (dec-000000000031) |

## 3. Unverified until a live answer

| Id | What | Source | Needs |
|---|---|---|---|
| OW-32 | What the status query answers for a missing record | R-30 | OW-30 |
| OW-33 | Whether the masked name is the real one | R-31 | OW-32 |

## 4. Build work for the release run

1. **Releases:** one release for OW-40 and OW-41.

| Id | What | Source | Repos |
|---|---|---|---|
| OW-40 | The retry dialog's text | R-40 | crate-a, crate-b (deploy); Done in R-41 (crate-a 5555555) |
| OW-41 | The dashboard's filter | R-40 | crate-c |

## 5. Switched on locally, in production at the release (OW-20)

| Id | What | Source |
|---|---|---|
| OW-50 | The storage cutover switched on | storage cutover; Done locally in R-50 |

## 6. Closed without a build

- OW-60, statements without names: kept as built (the user, dec-000000000060).
- A gap with no id: two requests with one key at once go undetected.
