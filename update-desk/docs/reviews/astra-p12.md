# GPT-6 Astra review P12: findings and responses

- **Review:** GPT-6 Astra, round P12 (2026-10-26), verifying the answers
  to P11 ([astra-p11.md](astra-p11.md)) and re-checking Task 20a
  (`56bb973..93c222c`).
- **Reviewed:** through `93c222c`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** changes required: 1 Important (C1) and 1 Minor (C2). No
  Critical findings. P11-C1, C3, C4 and C5 resolved; P11-C2 partially
  resolved (continued as P12-C1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references, or removed where
they pointed at reviewer scratch files; nothing else is changed.

---

## Part 1 — Review text (P12)

> **P12: changes required — Critical: 0 / Important: 1 / Minor: 1.**
>
> P11 dispositions:
>
> - **P11-C1 — Resolved.** Replaying the router-level dismissal race returns HTTP 422 and leaves the catalog unchanged. Acceptance, decision, and trust consumption commit atomically.
> - **P11-C2 — Partially resolved.** Resources, source declarations, listing scope, and end markers are now displayed. Other digest-bound information remains undisclosed; see P12-C1.
> - **P11-C3 — Resolved.** A source-less pair remains an incomplete draft; attestation returns HTTP 422.
> - **P11-C4 — Resolved.** Preservation derives from the loaded record and current ID, including at submission. Expanded browser checks passed repeated changes, clearing/restoring, and restoration without an input event. New IDs sensibly create records without inheriting custom-command trust.
> - **P11-C5 — Resolved.** Identical argv/parser preserve the complete provenance entry; changed commands become owner-authored. This matches DESIGN 3.6.
>
> **P12-C1 — Important: the confirmation display still omits part of the digest-bound contract.**
>
> Locations: `update-desk/crates/ud-web/src/view.rs:725`, `view.rs:464`, and `update-desk/crates/ud-web/templates/monitoring.html:65`.
>
> The SSH warning displays account and host, but the configured SSH identity path is absent from the entire Monitoring page before both Trust and Attest. The digest also binds the execution contract (`cwd=/`, environment contract), which is not displayed.
>
> Reproduced through suggestion storage, trust, acceptance, and rendered Monitoring HTML using `/synthetic/p12-identity-key`. Changing that identity changes the trust context, yet its value is absent while confirmation controls are available.
>
> Proposed rows additionally omit the explicit `first_line` parser and visible command IDs. Candidate/listing rows say "for step upd," but the update row does not visibly identify itself as `upd`.
>
> **Suggested fix:** render the resolved execution context alongside the contract, explicitly identify commands and parser behavior, and test disclosure against the complete digest inputs.
>
> **P12-C2 — Minor: the atomicity regression test does not protect the route's transaction wiring.**
>
> Location: `update-desk/crates/ud-web/tests/monitoring.rs:1629`.
>
> `acceptance_is_atomic_with_dismissal_and_trust` calls the store method directly. Restoring only the old non-atomic acceptance handler leaves this test passing. Under that same mutation, the independent router reproduction returns HTTP 200 and recreates P11-C1.
>
> **Suggested fix:** retain the store test and add the controlled router-level dismissal race as a regression test.
>
> Verification:
>
> - `cargo test -j 4 --offline --locked --workspace`: **311 reported passes, 0 failures, 2 ignored helpers**.
> - With `UD_PLAYWRIGHT_NODE=$HOME/.local/bin/playwright-node`, all **three repository browser tests executed and passed** using headless Chromium.
> - **11 independent scratch checks passed**, including assertions reproducing the remaining display gap; the expanded browser check also passed.
> - Confirmed catalog conflicts preserve suggestion status/trust and return HTTP 409; renewed-trust races reject acceptance; plain suggestions accept successfully; forced transaction failure rolls back catalog changes, enrollment clearing, and decisions.
> - Six mutations—removing status validation, trust comparison, display fixes, source completeness, editor preservation, and provenance preservation—each caused the corresponding new test to fail. The route-wiring mutation escaped the repository atomicity test, as described above.
> - `cargo clippy -j 4 --offline --locked --workspace --all-targets -- -D warnings`: **passed**.
> - `cargo fmt --all --check` and `git diff --check 56bb973..93c222c`: **passed**.
>
> The full Task 20a re-check found no additional blocker beyond the incomplete confirmation display. Custom steps remain blocked from approval. Live updates, actual remote-host execution, model integration, and future M5 safeguards were not exercised.
>
> Removed **2.480 GiB** of scratch build output.
>
> Final integrity: branch **main**, HEAD **93c222cbdd1b38ee87125bf3b1b9a37510dfd281**; `git status --porcelain=v1 --untracked-files=all` empty; staged and unstaged diffs empty.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P12-C1 | Execution context, ids and parsers not shown | Each suggestion with proposed commands shows *Runs in:* with the host's full execution context (`Catalog::execution_context`: host, transport, account and destination, SSH identity path, execution contract), the same text the trust digest's context is derived from. Each proposed command shows its id and its parser, including `first_line` (for an update step, *output not read*). The record card shows every step member with its parser and *Runs in:* before Attest. | `execution_context_ids_and_parsers_shown_before_confirmation` (SSH host with an identity): the context, all four ids and the parsers are present before Trust, and the context and update parser before Attest. `assert_contract_shown` also requires the execution contract. Mutations: removing either *Runs in:* line fails it. | Resolved |
| P12-C2 | Atomicity test bypassed the route | New router-level regression `accept_route_loses_race_with_dismissal`, after the reviewer's harness: a second SQLite writer takes the write lock while the request body is read (after session checks, before the handler's reads), then dismisses the suggestion and drops its trust. Acceptance must answer 422 with the catalog unchanged. The store-level test stays. | Red with the old non-atomic handler restored (HTTP 200, catalog revision 2); green with the fix. | Resolved |

DESIGN 3.6 lists the execution context, command ids and parsers among the
fields shown before trust or attestation.
