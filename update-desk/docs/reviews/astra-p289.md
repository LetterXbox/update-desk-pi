# GPT-6 Astra review P289: W-M3 closed under decisions 63 and 64, accepted

- **Review:** GPT-6 Astra, round P289 (2026-11-16), in its own worktree,
  at `8403d41`: whether the W-M3 code as built (after the P255 answer,
  `c70e727`) closes every recorded route outside decisions 63 and 64, and
  whether DESIGN 14.4 *Known limit, decision 64* and row 64 state the
  limit accurately. Code and docs read only; nothing was built or run.
- **Verdict:** **accepted.** Every recorded route from P247 to P259 is
  closed or inside a limit, the limit's wording is accurate, and W-M3
  can close. One Low (C1): PLAN listed P255-C1, which is fixed, among the
  remaining routes.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`8403d41`.

---

## Part 1 — Review text (P289)

> **ACCEPTED** — W-M3 can close under decisions 63 and 64 at HEAD `8403d41`. One non-blocking documentation finding remains.
>
> 1. **P289-C1 — Low: PLAN incorrectly lists P255-C1 as a remaining route.**  
>    `update-desk/docs/PLAN.md:9872` includes P255-C1 among “the remaining routes” recorded as limits. Its concrete case—a new package link directly targeting a Pi-controlled directory—is refused by the target-directory trust check at `update-desk/crates/ud-root/src/units/resolve.rs:579`, consistent with P258’s closure statement. Remove P255-C1 from that remaining-route list, or identify it separately as fixed. This does not block W-M3 acceptance.
>
> **Question 1: Yes.** No recorded W-M3 route is both unclosed and outside decisions 63 and 64. The retained fixes cover:
>
> | Recorded routes | Current implementation |
> |---|---|
> | P247-C1 | `/` counts as near units; new links targeting it refuse: `update-desk/crates/ud-root/src/units/resolve.rs:113`. |
> | P247-C2, P249-C2, P251-C3 | Conffiles follow their final link; configure-only packages retain conffile checks; pending unit conffiles refuse: `update-desk/crates/ud-root/src/units/check.rs:1262`, `update-desk/crates/ud-root/src/units/check.rs:1288`. |
> | P247-C3 | Strict traversal rejects replaceable source entries using ownership, modes and ACLs: `update-desk/crates/ud-root/src/units/resolve.rs:325`. |
> | P247-C4, P249-C3 | Diversion destinations are checked, including relative links evaluated at their diverted location: `update-desk/crates/ud-root/src/units/check.rs:1232`. |
> | P249-C1, P251-C1/C2 | Every shipped directory receives header/statoverride evaluation; override lookup uses dpkg’s key: `update-desk/crates/ud-root/src/units/check.rs:1247`, `update-desk/crates/ud-root/src/units/layout.rs:473`. |
> | P251-C4, P253-C1 | Traversal preserves crossed components, including those later removed by `..`, and records followed symlink entries: `update-desk/crates/ud-root/src/units/resolve.rs:277`, `update-desk/crates/ud-root/src/units/resolve.rs:354`. |
> | P255-C1 | A new link’s resolved target directory must protect its entries: `resolve.rs:579`, cited above. |
>
> P251-C5 remains within decision 63. P258-C1, P258-C2 and P259-C1 remain within decision 64. P259-C2 concerns the unbuilt rule’s false refusal and does not arise in this implementation.
>
> **Question 2: Yes.** `update-desk/docs/DESIGN.md:7405` accurately identifies the transaction-dependent limit and all three remaining routes. “Even when a link Pi made beforehand supplies the last step” is explicit and sufficiently plain. `update-desk/docs/DESIGN.md:5480` states the same boundary, preserves existing fixes and explicitly excludes the P259 rule. Neither passage claims those residual routes are prevented.
>
> **Question 3: Yes.** Task 28c Part B batch 1’s W-M3 item meets the stated acceptance condition.
>
> No private operational material was found in the reviewed material. This was static review only: no edits, commits, pushes, builds, tests or real-host operations.

---

## Part 2 — Responses

- **C1:** corrected in PLAN Task 28c's decision note, which now lists P258-C1, P258-C2 and P259-C1 and marks P255-C1 fixed.
