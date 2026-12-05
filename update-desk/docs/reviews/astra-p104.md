# GPT-6 Astra review P104: VM stage A fixes

- **Review:** GPT-6 Astra, round P104 (2026-10-29), in its own worktree,
  of `git diff 25c7691..f5a56e2`: the small fixes found during VM stage
  A, and PLAN's record of the stage so far.
- **Verdict:** **accepted**, with three Low, nonblocking findings. Stage A
  remains incomplete. No private detail was found. The reviewer did not
  build or run the tests. The owner choices Q1 to Q6, and the `partial/`
  question, were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P104)

> **ACCEPTED**, with the non-blocking findings below. I found no new authorization bypass or correctness/security defect requiring rejection.
>
> 1. **P104-C1 — Low — incomplete regression coverage.**\
>    `update-desk/crates/ud-adapters/tests/app_state.rs:339`; `update-desk/crates/ud-store/src/durable_tests.rs:642`\
>    The new reader test establishes hash-mismatch classification and that the helper never executes. It does not establish `helper_untrusted`, either new class through `apt::probe_at`, or preservation of other failure classes. The backup test covers `.partial-wal`, but not `.partial-shm` or `.partial-journal`.\
>    **Fix:** extend the tests to cover those cases, including unrelated filenames that must remain unreported. Singular/plural formatting, ownership-message text, and adoption without `--restored` do have direct assertions.
>
> 2. **P104-C2 — Low — diagnostic wording is narrower than the errors it describes.**\
>    `update-desk/crates/ud-core/src/templates.rs:109–113`\
>    `verify()` also returns `HashMismatch` when the hash command exits unsuccessfully or produces unparsable output. “Does not match its hash” therefore implies more than was established. Similarly, `Untrusted` can describe the helper itself being a symlink/non-regular file, not just an unsafe ancestor folder. These cases still fail closed.\
>    **Fix:** say “the staged read helper’s hash could not be verified” and “the read helper or a folder containing it is untrusted,” or distinguish the underlying errors explicitly.
>
> 3. **P104-C3 — Low — narrow the VM summary’s coverage claims.**\
>    `update-desk/docs/PLAN.md:2812–2815,2841–2845`\
>    The text discloses that `iH` was not exercised, but “Readers on real systems: passed” and “stands in for it” can imply completion of the planned half-installed test. Likewise, one VM with `mirror+file` sources establishes the problem for that configuration, not every default Debian 13 installation.\
>    **Fix:** mark `iH` as untested and describe the APT result as applying to the tested Debian 13 configuration. Keep the reported `iF` result separately.
>
> The substantive changes look sound:
>
> - Both probe callers still handle transport errors and an unstaged helper before calling `failure_class`; other errors retain `read_failed`.
> - The adoption Boolean is changed immediately before event insertion. It affects only `restored` versus `adopted`, not quarantine, revocation, evidence invalidation, or transaction boundaries.
> - Leftover detection only reports reserved-name matches. An unrelated file deliberately using that pattern could be reported, but is neither opened nor removed; published backups cannot use that prefix.
> - The ownership hints correctly identify another account’s ownership as a refusal cause.
>
> The PLAN is consistent with DESIGN’s conservative APT evidence rules and adoption requirements. It explicitly leaves two reset points unfinished, discloses the check-for-dispatch substitution, and limits crash evidence by recording writeback caching and the powered host. **Stage A remains incomplete.** The proxy pass statement matches DESIGN 9.5’s intended contract, but its execution cannot be independently substantiated from this diff. I found no private addresses, hostnames, account routing, credentials, or other private operational identifiers in the additions.
>
> For the next `auxfiles/` design round, preserve bounded descriptor-relative reads, explicit link/target rules, before-and-after identity checks, and evidence that a supported stamp covers every input relevant to *No newer*. Any exemption must justify why excluded entries cannot conceal changed package evidence, including directory timestamps affected by link recreation. A general symlink exemption would lose those guarantees. I make no choice on `partial/` or Q1–Q6.
>
> This review was **read-only, with no network requests**. I created or changed no files and ran no build or tests. The reported **1,164 passing tests, 13 ignored, and clean clippy** remain author claims.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P104-C1 | Tests left `helper_untrusted`, the `apt` probe path, other failure classes, and two side-file suffixes uncovered | Agreed. `helper_failures_named_on_the_row` replaces the narrower test. It covers a hash that cannot be verified (`helper_hash_mismatch`), an untrusted use script (exit 67, `helper_untrusted`) and another helper failure (exit 1, `read_failed`), each through `readers::probe` and through `apt::probe_at`. The backup leftover test covers `-journal`, `-shm` and `-wal`. It checks that four look-alike names stay unreported and that nothing is removed. | Resolved |
| P104-C2 | Two texts claimed more than the errors establish | Agreed. They now read "the staged read helper's hash could not be verified" and "the read helper, or a folder containing it, could be replaced by another account". | Resolved |
| P104-C3 | PLAN overstated two results | Agreed. Half-installed (`iH`) is marked untested, and the `iF` result stays separate. The `auxfiles/` finding is described for the tested Debian 13 configuration with `mirror+file` sources. | Resolved |
| Note | Framing for the `auxfiles/` design round | Taken as the brief for that round. Any exemption must keep descriptor-relative bounded reads, explicit link and target rules, and the before-and-after identity. It must show that the stamp covers every input to *No newer*, including the directory times link recreation moves. It must also show why the excluded entries cannot hide changed package evidence. No general link exemption. | Noted |

**Mutation notes.** `ud-core` `templates.rs` (two texts); tests in
`ud-adapters/tests/app_state.rs` and `ud-store/src/durable_tests.rs`;
PLAN VM stage A.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1164 Rust tests
pass, and 13 are ignored. `git diff --check` passes. The new text was
searched for private hostnames, addresses, paths, account names and
catalog identifiers, and none was found.
