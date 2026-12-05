# GPT-6 Astra review P254: Task 28c Part A, fixes for review P252

- **Review:** GPT-6 Astra, round P254 (2026-11-14), in its own worktree,
  of `git diff 2490edf..04cba02`: the answer to P252 (owner decision 53),
  made by Opus 5.5 through a helper session. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  Decision 53 is accepted under the stated threat model and scope. No
  private operational material was found.
- **Responses:** none needed; recorded by the coordinator.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`04cba02`.

---

## Part 1 — Review text (P254)

> **ACCEPTED**
>
> Decision 53 can now be accepted under the specified threat model and scope. No blocking P254 findings in `2490edf..04cba02`.
>
> - **P252-C1 closed.** The threshold is 14. Pi tools, including `ud_evidence_get`, Inventory, Monitoring, update rows, historical batch snapshots, verification text, and update/fix prompts apply provenance masking. Retained provenance survives checker-row pruning; orphaned checker observations remain masked. I found no route exposing a `checker-13` installed value. See `update-desk/crates/ud-core/src/checker.rs:144` and `update-desk/crates/ud-store/src/card_checks.rs:496`.
>
> - **P252-C2 closed.** Both reader request constructors send protocol 3. The protocol-2 implementation rejects that mismatch before opening the requested root, independently of operation kind; read, stat, listing and helper-backed version probes cannot bypass it. The desk checks the response protocol before consuming results and reports `helper_outdated`, without read content. See `update-desk/crates/ud-read/src/lib.rs:376` and `update-desk/crates/ud-adapters/src/helper.rs:436`.
>
> - **P252-C3 closed by inspection.** `O_PATH` and the affected Linux tests are guarded. The non-Linux stat branch uses `fstatat` and compares the entry’s device with the enrolled root’s device; the surrounding component walk preserves exploration’s non-Linux boundary. I found no macOS type error in this change. See `update-desk/crates/ud-read/src/ops.rs:332`.
>
> Non-blocking notes:
>
> - macOS compilation remains unverified.
> - Remote hosts require the protocol-3 helper to be staged again.
> - I applied the forged-output disclosure exclusion and excluded W-M3. I found no additional concrete in-scope route, regression, or private operational material in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
