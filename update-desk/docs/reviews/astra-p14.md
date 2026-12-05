# GPT-6 Astra review P14: acceptance

- **Review:** GPT-6 Astra, round P14 (2026-10-26), verifying the answers
  to P13 ([astra-p13.md](astra-p13.md)).
- **Reviewed:** through `9c62afe`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** **accepted**, with no findings. Task 20a (`56bb973..9c62afe`)
  is accepted within its defined scope; custom update steps remain blocked
  from approval until M5.
- **Response:** none needed. The optional `test-hooks` feature for the
  store test seam is noted below and not adopted.

## Review text (P14)

> **P14: accepted — Critical: 0 / Important: 0 / Minor: 0.**
>
> **P13-C1 resolved.** The hook places dismissal after validation and before the write transaction, without relying on timing. Repeated the P13 mutations:
>
> - Current handler: **3/3 passed**, returning 422 with unchanged catalog.
> - Restored old handler: **3/3 failed**, returning 200 and saving revision 2.
> - Old handler with a 750 ms delay before its reads: **3/3 failed** identically.
>
> The hook-fired assertion also prevents an early rejection from falsely satisfying the test.
>
> **P13-C2 resolved.** Both execution-context elements wrap. The new browser regression passed; removing only the CSS rule reproduced **14,458 px** scroll width against **1,265 px** available width. Restoring it passed. Repeated the original P13 short, escaped, and 1,954-character identity-path cases before Trust and Attest: all six stayed at **1,265 px**, preserving exact context text and escaping.
>
> **The test seam is acceptable as implemented.** At `update-desk/crates/ud-store/src/lib.rs:245`, only an explicit in-process setter call can install a callback. No HTTP, configuration, environment, or stored-data path does so; the only repository caller is the regression test.
>
> The hook mutex is released before callback invocation. Both save paths invoke it before acquiring the connection mutex or beginning the SQLite transaction. Three independent checks confirmed same-store read/write re-entry, setter re-entry, execution on the calling thread, one-shot consumption, and isolation between store connections.
>
> When unset, it adds an empty mutex check without changing persistence or authorization behavior. `#[doc(hidden)]` is not access control, but no new trust boundary is exposed here. A default-off `test-hooks` feature would be optional API hygiene, not a required safety fix. `#[cfg(test)]` alone would not serve the cross-crate `ud-web` integration test.
>
> **No new P14 findings.** Task 20a (`56bb973..9c62afe`) is accepted within its defined scope. No remaining authorization or disclosure blocker was identified; custom update steps remain blocked from approval pending later safeguards.
>
> Verification ran in scratch with the requested toolchain and flags:
>
> - `cargo test -j 4 --offline --locked --workspace`: **314 passed, 0 failed, 2 ignored helpers**; all four browser tests executed with headed Chromium.
> - Targeted `monitoring` race test: nine runs covering the three variants above.
> - Targeted `browser_editor` overflow test: expected failure without wrapping, pass after restoration.
> - `cargo test -j 4 --offline --locked -p ud-store --test p14_hook`: **3 passed**.
> - `cargo test -j 4 --offline --locked -p ud-web --test p13`: **11 passed**.
> - `cargo clippy -j 4 --offline --locked --workspace --all-targets -- -D warnings`: **passed**.
> - `cargo fmt --all --check` and `git diff --check 56bb973..9c62afe`: **passed**.
>
> Live updates, actual remote execution, model integration, future M5 safeguards, and browsers other than Chromium were not verified.
>
> Removed **2.624 GiB** of scratch build output. Final integrity: branch **main**, HEAD **9c62afee87db357a04c32933c25b608512a39f79**; `git status --porcelain=v1 --untracked-files=all` empty; staged and unstaged diffs empty. No repository files modified or commits created.

## Task 20a review summary

| Round | Range | Findings | Outcome |
|---|---|---|---|
| P11 | `56bb973..e36af04` | 4 Important, 1 Minor | fixed in `93c222c` |
| P12 | `..93c222c` | 1 Important, 1 Minor | fixed in `3ec4e92` |
| P13 | `..3ec4e92` | 2 Minor | fixed in `9c62afe` |
| P14 | `..9c62afe` | none | accepted |

**Lesson:** the Important findings were all about what the owner can see
or what a race can do, not about the digests or parsers themselves. Owner
confirmations need a test that compares what is shown with what is
bound, and race fixes need a deterministic test through the real route.
