# GPT-6 Astra review P316: the apt origin contract (Stage 1 accepted)

- **Review:** GPT-6 Astra, round P316 (2026-11-16), in its own checkout,
  of `git show c589a93`, the answers to P315, written by Opus 5.5 through
  a helper session. Design read only.
- **Verdict:** **Stage 1's design contract is accepted** (15.1 to 15.3,
  15.5 and 15.6, with the amended 15.2.2). P315-C1 and C2 are closed, and
  there are no new findings. Implementation and the VM acceptance
  evidence remain outstanding.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P316)

> **P316 verdict: ACCEPTED** for the Stage 1 design contract (§§15.1–15.3, 15.5 and 15.6) at `c589a93`.
>
> - **P315-C1 — Closed.** §15.2.2, lines 17555–17585, gives explicit source `Signed-By` precedence and removes the Release self-membership check. Without explicit source policy, detecting `Signed-By` in either the authenticated or stored previous Release makes the source unresolved. This conservatively excludes inherited-policy cases without accepting verification under the wrong policy.
> - **P315-C2 — Closed.** §15.2.2, lines 17614–17633, explicitly preserves every frozen field outside the permitted renewal differences, including the verified fingerprint set. A21 at line 18328 now agrees with A10: the same signer set permits an otherwise equivalent renewal; a changed set is refused.
>
> **No new correctness or safety findings.** The amended rules remain enforced at pre-start and inside both signed apt upgrade calls. Unresolved origins remain unavailable in Stage 1.
>
> This accepts the design contract; implementation and the specified VM acceptance evidence remain outstanding.
>
> No edits, commits, builds, tests, privileged operations or network operations were performed.

---

## Part 2 — Responses

- **Accepted.** The apt origin amendment that P314 to P316 reviewed is
  part of Stage 1's accepted contract. Task 33's Batch 1 builds to it.
  No response is needed.
