# GPT-6 Astra review P23: findings and responses

- **Review:** GPT-6 Astra, round P23 (2026-10-26), of the P22 fixes to
  Task 12a (Node engine gate), range `74c2222..61e5e9f`, in its own
  worktree.
- **Verdict:** **accepted**, with 2 Minor findings (C1, C2). P22-C1 to C4
  resolved. Task 12a is acceptable.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A scratch location is removed; nothing
else is changed.

---

## Part 1 — Review text (P23)

> **P23: accepted — Critical: 0 / Important: 0 / Minor: 2.**
>
> Reviewed `74c2222..61e5e9f`. **Task 12a is acceptable**, with two nonblocking findings below.
>
> **P22 dispositions**
>
> - **P22-C1 resolved.** All four numeric reproductions now fail closed. The render reproduction rejects the invalid requirement, requests metadata only, and downloads no artifact.
> - **P22-C2 resolved.** The original relative-PATH bypass now yields `needs_decision`, zero dispatches and zero installations. Relative and empty entries are rejected.
> - **P22-C3 resolved.** `${HOME}`, vertical-tab and form-feed tokens are rejected, including when executables bearing those literal names exist.
> - **P22-C4 resolved.** Missing and incorrect probe paths stop execution. Removing either check fails the committed regression test.
> - The formatting slip is fixed.
>
> **P23-C1 — Minor — Overlong Node versions remain accepted.**  
> Location: `update-desk/crates/ud-core/src/engine.rs:279`.
>
> The matcher checks requirement length but not version length. With version `"20.19.2+" + "a".repeat(249)`—257 characters—and requirement `>=20`, it returns `Ok(true)`; node-semver 7.8.5 rejects the version.
>
> A synthetic render reproduction produced `not_ready=None`, a frozen engine check, and both metadata and tarball fixture requests. An additional 21-pair length corpus produced **13 unsafe mismatches**.
>
> This is pre-existing and requires unusual version output; ordinary Node versions are unaffected. Validate version length before parsing or discarding build metadata, and test the 256/257-character boundary.
>
> **P23-C2 — Minor — Range-side prerelease validation lacks an independent regression test.**  
> Location: `update-desk/crates/ud-core/src/engine.rs:391`; guarded implementation at `:110`.
>
> Replacing `within_limits(&v).then_some(Partial::Full(v))` with `Some(Partial::Full(v))` leaves all five committed engine unit tests passing. The oversized-prerelease test also supplies an oversized Node prerelease, so version validation masks removal of range validation.
>
> Add an assertion such as:
>
> ```rust
> assert!(node_satisfies(">=1.2.3-9007199254740992", "20.19.2").is_err());
> ```
>
> That reviewer test passed against the original implementation and failed against the mutation.
>
> **Differential results**
>
> Copied and reran all three corpus generators against local node-semver **7.8.5**:
>
> | Corpus | Comparisons | Unsafe | Over-strict errors |
> |---|---:|---:|---:|
> | Original | 1,371,216 | 0 | 29,075 |
> | Extra | 1,183,680 | 0 | 120 |
> | Boundaries | 8,323 | 0 | 853 |
> | **Total** | **2,563,219** | **0** | **30,048** |
>
> There were **zero false-but-satisfied results**; all over-strict mismatches returned errors. These include the documented whitespace, alternate syntax and large-prerelease restrictions. The separate length corpus’s unsafe results are reported under P23-C1.
>
> **Satisfactory checks**
>
> The standard PATH `/usr/local/bin:/usr/bin:/bin` passed synthetic execution with an absolute Node shebang. Engine-free rendering and execution remained functional with relative PATH entries. Original PATH/shebang drift, missing/wrong probe evidence, symlink and supported shebang cases behaved correctly.
>
> **Eight of nine removal mutations were caught by committed tests.** P23-C2 describes the survivor.
>
> **Verification**
>
> Used scratch-local sources, temporary files and build output, with `PATH=$HOME/.cargo/bin:$PATH` and Cargo `--offline --locked -j 4`.
>
> - `cargo test -p ud-core -p ud-store -p ud-exec`: **265 passed, 1 ignored**, including copied/reviewer fixtures.
> - `cargo test -p ud-adapters --test render --test discovery --test runner --test ssh`: **67 passed**.
> - Final focused reproduction/core checks: **8 passed** after restoring mutations.
> - `cargo fmt --all --check` and `git diff --check`: passed.
>
> I did not run the full workspace suite because it includes loopback networking tests. Non-Linux behavior, real package managers and exhaustive grammar equivalence remain unverified. No prohibited directories, network access, real-host SSH, model inference, commits or pushes were used.
>
> Final integrity: branch `t3/review-engine-safety`, HEAD `61e5e9f5b85f14449860f97d8b69d2fb25d009ce`, **clean**, with empty staged and unstaged diffs. Removed **2.54 GiB** of scratch build output.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P23-C1 | Overlong Node versions accepted | A Node version longer than 256 characters is unreadable, as in node-semver (checked against 7.8.5: 256 valid, 257 not). | `numeric_limits` (the 256/257 boundary). | Resolved |
| P23-C2 | Range-side prerelease limit untested on its own | Added `>=1.2.3-9007199254740992` against an ordinary Node version. | `numeric_limits`. | Resolved |

**Mutation checks.** Removing the length cap, or the range-side limit
check, fails `numeric_limits`.

**Verification.** `cargo test --workspace`: 470 passed, 2 ignored; clippy
with `-D warnings` and `cargo fmt --check` clean.
