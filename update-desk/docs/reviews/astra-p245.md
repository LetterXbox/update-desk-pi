# GPT-6 Astra review P245: Task 28c Part B, audit W-M2 (apt's broken-state markers)

- **Review:** GPT-6 Astra, round P245 (2026-11-11), in its own worktree,
  of `git diff 9746b89..28f483d`: audit finding W-M2, made by Opus 5.5
  through a helper session. The root wrapper accepts and discards apt's
  broken-state markers in a dry run. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes. No
  private operational material was found.
- **Responses:** none needed; recorded by the coordinator.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`28f483d`.

---

## Part 1 — Review text (P245)

> **ACCEPTED**
>
> Reviewed `9746b89..28f483d`. No blocking findings meeting Decision 45’s concrete-route requirement.
>
> - **The split is unambiguous for accepted lines.** `candidate()` still validates the version, release and architecture separately. Spaces in origins, `Debian:13.x/stable-updates`, and epoch colons remain valid. An embedded `[` in a release is refused. An early `)` cannot hide the remaining candidate text: the suffix parser cannot consume its closing `)`. Markers cannot change the parsed effect. References: `update-desk/crates/ud-root/src/apt.rs:510`, `update-desk/crates/ud-root/src/apt.rs:546`.
>
> - **Retain the exit-status rule.** I found no concrete route, through the wrapper’s resolver-backed commands, to exit 0 with a broken final dependency state. Static inspection of the locally installed apt 3.0.4 binary confirms that broken simulated configuration records a `GlobalError::Error`; the wrapper rejects unsuccessful simulation before parsing. “Last action line must be unmarked” is not an adequate final-state check: configuration operations follow action lines, and `[]` is not an assertion of unresolved final breakage. Reference: `update-desk/crates/ud-root/src/step.rs:208`.
>
> - **Removal markers preserve restore’s bounds.** Accepting the broken-list suffix after `Remv` and `Purg` is consistent with their shared simulation machinery. Parser acceptance does not authorize a purge: restore still rejects every `Purg`, checks allowed removals, and requires the exact expected effect set. Reference: `update-desk/crates/ud-root/src/step.rs:1271`.
>
> - **The desk parser agrees on newly accepted installs.** It stops at the same first `)` and extracts the same package and versions; suffix markers do not enter its origin. `Remv` names also agree. Reference: `update-desk/crates/ud-adapters/src/apt.rs:116`.
>
> No private operational material was introduced in the diff.
>
> Non-blocking notes:
>
> - The comment at `ud-root/src/apt.rs:575` should say **accepted** release strings contain no delimiters. Apt release metadata is not generally constrained by Debian’s version grammar; the wrapper deliberately imposes this restriction.
> - The two parsers are not universally equivalent: the desk parser ignores `Purg` and accepts some malformed suffixes. Those are existing differences; its ordinary `apt-get -s upgrade` consumer does not provide a concrete new regression here.
> - This review did not independently establish every Debian 13 source path or reproduce exit behavior. The additional marker shapes remain source-derived evidence, as documented; the new stubbed tests do not establish real apt’s final-state behavior.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
