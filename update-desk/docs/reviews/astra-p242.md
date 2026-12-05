# GPT-6 Astra review P242: Task 28c Part A, fixes for review P240

- **Review:** GPT-6 Astra, round P242 (2026-11-11), in its own worktree,
  of `git diff 1ce873f..0c61ec5`: the answer to P240, made by Opus 5.5
  through a helper session. Step 7's masked skip applies only to a subject
  asked by a name on the 14.13 list. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes. No
  private operational material was found.
- **Responses:** none needed; recorded by the coordinator.

Part 1 reproduces the review text unchanged. Line numbers refer to
`0c61ec5`.

---

## Part 1 — Review text (P242)

> **ACCEPTED**
>
> No blocking findings in `1ce873f..0c61ec5`. P240-C1 is resolved under the supplied threat model.
>
> The condition at `update-desk/crates/ud-core/src/checker.rs:3946` limits the masked skip to a listed subject’s requested name. Forged `Names=` cannot widen that skip; ordinary subjects, dependencies and health units retain their checks.
>
> P240 overstated the security boundary change. Rewriting `FailureAction=reboot` to `none`, or forging the existing exemption’s evidence, already allowed checker admission through the unsealed channel. The remaining listed-subject shortcut adds no capability beyond that documented rewrite access. I found no concrete route through the unchanged wrapper checks that bypasses reboot or sleep approval.
>
> Non-blocking notes:
>
> - The test source covers the reported forgery, forged names, an unsafe masked dependency, masked sleep targets and the unlisted shutdown alias.
> - A masked `reboot.target` encountered through `ctrl-alt-del.target` remains monitor only, as explicitly documented. I found no stock Debian 13 regression in the inspected paths.
> - Checker evidence remains forgeable until Task 28b. Acceptance here does not establish independent checker evidence.
> - No private operational material was found in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
