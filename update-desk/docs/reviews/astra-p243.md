# GPT-6 Astra review P243: Task 28 Part B2d, fix for review P241

- **Review:** GPT-6 Astra, round P243 (2026-11-11), in its own worktree,
  of `git diff 165a6a3..2e362aa`: the answer to P241-C1, made by Opus 5.5
  through a helper session. `file-read`'s access check uses no group
  membership: the account's identity is its uid from root's own
  `/etc/passwd`. Code read only; the reviewer did not compile or run the
  tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes. No
  private operational material was found.
- **Responses:** none needed; recorded by the coordinator. P239-C2 and the
  NSS uid residual remain pending an owner decision.

Part 1 reproduces the review text unchanged. Line numbers refer to
`2e362aa`.

---

## Part 1 — Review text (P243)

> **ACCEPTED**
>
> Reviewed only `165a6a3..2e362aa`. P241-C1 is closed. No blocking findings or new private operational material were found.
>
> **Non-blocking notes**
>
> - **Every-group-set claim:** sound for the stated uid, mode and valid-ACL model. Owner permissions decide before named users or groups, so an owner denial cannot be overridden. A matching named user decides under the mask. Otherwise requiring every masked group entry and “other” to grant covers all group sets, including the empty set. See `update-desk/crates/ud-root-proto/src/rootread.rs:472`.
> - **Kernel reference:** faithful for the modeled checks: owner precedence, named-user masking without fallback, matching-group handling, and the mode-only group-selection optimization. The property comparison is not vacuous (`rootread.rs:910`, `rootread.rs:1064` in that crate).
> - **Coverage:** the table now includes minimal ACLs, named users and owner precedence. It remains finite: it does not combine multiple named entries, and its named GID 3000 never appears in the enumerated group sets (`rootread.rs:975`, `rootread.rs:1031`). Those cases are covered by the rule’s argument above, rather than exhaustive testing. Namespace tests exercise the real wrapper with synthetic ownership, not actual login credentials.
> - **Membership and regressions:** no membership dependency remains in `file-read`. `identity_of` reads only passwd; traversal and `dist-info` listing use the same uid-only permission rule. The passwd GID field is validated syntactically but discarded. `path-read` remains unaffected. Hook guards and release-scan code remain intact; reported build and scan results were not independently rerun.
> - **Residual recording:** P239-C2 and the NSS uid mismatch are explicitly pending an owner decision. The proposed NSS check is correctly marked unbuilt. Ownership checks restrict eligible files but do not establish equivalence with login credentials; this acceptance does not resolve that residual.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
