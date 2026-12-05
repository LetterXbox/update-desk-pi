# GPT-6 Astra implementation review M1-B3: findings and responses

- **Review:** GPT-6 Astra, round M1-B3 (2026-10-23), verifying the answers
  to M1-B2 ([astra-impl-m1b2.md](astra-impl-m1b2.md)).
- **Reviewed:** `41f126c..e25492a`. The reviewer reported a clean checkout
  with HEAD unchanged at `e25492a`.
- **Verdict:** changes required. R1 and R3 were resolved; R2 and R4 were
  partially resolved. One Important finding (B3-1) and two Minor findings
  (B3-2, B3-3) remain, all reproduced.
- **Responses:** Opus 5.5, in the same commit as this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (M1-B3)

> **Verdict: Changes required. M1-B (Tasks 5–8) is not accepted.** One Important and two Minor issues remain.
>
> Reviewed `41f126c..e25492a`. File references below are relative to `update-desk/`.
>
> | Item | Status | Reason |
> |---|---|---|
> | R1 — cancelled authentication | Resolved | Blocking jobs retain admission and record outcomes after cancellation. Login, setup and reauth checked; panic, Drop and poisoned-lock recovery passed. |
> | R2 — enrollment versus host edits | Partially resolved | Ordinary edits invalidate fetch, confirmation and standalone identity results. Editing away and back bypasses snapshot equality. |
> | R3 — shared trusted keys | Resolved | Failed probes preserve existing trust. Successful replacement updates both hosts’ recorded fingerprints and the shared file. Cancellation cleanup has a separate Minor defect below. |
> | R4 — public origins | Partially resolved | Explicit origins are validated and canonicalized. Generated defaults and TLS scheme consistency remain incomplete. |
> | Previously accepted I2, I3, I4, I6, m1–m3 | Acceptance retained | No regression identified within this review’s scope. |
>
> **Critical**
>
> None identified.
>
> **Important**
>
> **B3-1 — Editing away and back resurrects invalidated enrollment.**
> `crates/ud-web/src/routes/monitoring.rs:465`, `:622`
>
> Reproduced: pause confirmation’s final identity probe, change the destination, then restore the complete original `HostSpec`. Both edits succeed and clear enrollment state. Release the probe: confirmation returns **200** and restores the old key and identity.
>
> `unchanged()` compares every configuration field, but equality cannot detect intervening invalidation. The mutex prevents simultaneous publication/editing; it does not solve this sequence.
>
> **Minimal fix:** bind pending enrollment and identity work to a host generation checked under `host_ops`. Increment it on invalidating edits and deletion, retaining the generation boundary across deletion/recreation. Check it at all existing publication checkpoints.
>
> **Minor**
>
> **B3-2 — Origin handling remains incomplete.**
> `crates/ud-web/src/lib.rs:250`, `:267`
>
> Reproduced:
>
> - Default origins retain `http://127.0.0.1:80` and `https://127.0.0.1:443`. Browser origins omit those ports, so exact CSRF comparison rejects legitimate requests.
> - A built-in TLS listener accepts an explicit `http://desk.example` origin and selects insecure cookies, although that origin does not describe its HTTPS listener.
>
> **Minimal fix:** canonicalize generated origins through the same parser; reject HTTP public origins for direct built-in TLS.
>
> **B3-3 — Cancelled confirmation leaves its candidate file.**
> `crates/ud-web/src/routes/monitoring.rs:600`, `:616`
>
> Reproduced: cancel the handler while its identity probe is paused. The **0600 candidate file remains** because cancellation skips the following `remove_file`. No trusted key is published, but repeated cancellations accumulate files.
>
> **Minimal fix:** use an owned temporary-file cleanup guard whose Drop removes the candidate on cancellation and unwinding.
>
> **Checks performed**
>
> - Offline workspace suite: **253 reported passed, 0 failed, 2 ignored**. Two reported passes are browser-gated early returns.
> - Adapted original scratch reproductions plus additional probes: **15/15 passed**.
> - Cancellation and lifecycle tests: **4/4 passed**, covering TCP resets, handler cancellation, setup/reauth, panic, Drop and poisoned-lock recovery.
> - Scratch defect tests assert the defective behavior.
> - Concurrent key writes: **16/16 succeeded and retained**.
> - Clippy with warnings denied, formatting and diff whitespace checks: passed.
> - Lock review found no `host_ops` guard across `.await` and no lock-order cycle.
>
> **Limits**
>
> No external network requests, real SSH, inference, registry traffic, live checks/discovery, deployment, migration or push. Browser QA was not repeated.
>
> I read **nothing under `~/.codex`, `~/.pi`, `~/.ssh` or `~/.dsh`**, and no real credential, cookie or key material.
>
> M4’s full catalog-validation requirement and the documented scheduler crash window remain unchanged. Scratch sources/logs remain under `$SCRATCH/udpi-astra-m1b3/`; the **2.2 GB build output was deleted**.
>
> **Final repository state**
>
> - `git status --porcelain=v1`: empty
> - Branch: `main`
> - HEAD: `e25492a9759ba28ebafb63ef965b916be576abb5`
> - Repository unchanged.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| B3-1 | Editing away and back resurrects enrollment | `host_ops` is now `Mutex<u64>`, the host-edit generation. Every host edit or delete increments it under the lock, so deleting and recreating a host also crosses a boundary. Fetch, confirmation and the identity check record the generation when they start; a pending enrollment stores it. Every publication checkpoint calls `unchanged_since`, which requires the same generation *and* an equal configuration, under the lock: inserting the pending token, before probing, and before writing `known_hosts`, the key and the identity. Any intervening edit gives 409, even one later reverted, and even an edit of a different host (the invalidation is deliberately broad). | `edit_away_and_back_during_confirmation_publishes_nothing`: asserts the restored `HostSpec` equals the original, so equality alone cannot catch it. Mutation-checked: with the generation check disabled the test returns 200 with the old key, reproducing the finding. A first version of the test did not discriminate, because its restore omitted the identity file; it was fixed before the commit. | Resolved |
| B3-2 | Generated origins not canonical; TLS accepts an http origin | Generated origins go through `url::Url::parse(…).origin().ascii_serialization()`, so `:80` and `:443` are dropped as browsers do. With built-in TLS, an explicit `http://` origin is refused. | `generated_origins_are_canonical_and_tls_needs_https` | Resolved |
| B3-3 | A cancelled confirmation leaves its candidate file | The candidate is held in an owned `TempFile` guard whose `Drop` removes it, on return, error, request cancellation and unwinding. | `cancelled_confirmation_removes_its_candidate_file` (the router driven with `oneshot`, the handler dropped mid-probe after 400 ms). Mutation-checked: a no-op `Drop` fails it. | Resolved |

**State after the responses:** 256 workspace tests pass, plus 2 browser
tests when `UD_PLAYWRIGHT_NODE` is set. Clippy and fmt are clean.
