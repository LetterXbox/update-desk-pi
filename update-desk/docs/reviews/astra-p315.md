# GPT-6 Astra review P315: the apt origin contract, second revision (changes required)

- **Review:** GPT-6 Astra, round P315 (2026-11-16), in its own checkout,
  of `git show 6c41e26` (the answers to P314) and `git show fd857bb`
  (three Stage 1 clarifications from the implementer's inventory). Both
  were written by Opus 5.5 through a helper session. Design read only.
- **Verdict:** **changes required**, two Medium findings.
  - **P315-C1:** the `Release` file's own `Signed-By` field is applied to
    the wrong verification.
  - **P315-C2:** an equivalent renewal can change the frozen set of
    verified signers.
  - **P314:** C3 is closed; C1 and C2 are partly closed, continued above.
  - **fd857bb:** all three clarifications are sound.
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to DESIGN.md at
`6c41e26`.

---

## Part 1 — Review text (P315)

> **P315 verdict: CHANGES REQUIRED.** Reviewed `6c41e26` and `fd857bb` against P313 and P314. Two contract issues remain.
>
> 1. **P315-C1 — Medium — Release `Signed-By` inheritance is applied to the wrong verification.**
>
>    **Location:** `update-desk/docs/DESIGN.md:17574–17577`.
>
>    Apt uses the **previously acquired** Release’s `Signed-By` as a default when the source configuration does not explicitly supply one. The revised rule instead requires the Release being verified to name its own signer, and applies that requirement even with an explicit source policy.
>
>    **Failure scenario:** Release R1 is correctly signed by A and announces `Signed-By: B` for subsequent acquisitions. Apt accepts this key handover under the preceding policy; the wrapper rejects R1 because its signer A is absent from R1’s list. Similarly, the rule can reject a Release whose signature satisfies an explicit keyring policy that overrides inheritance.
>
>    **Suggested direction:** distinguish the effective policy authorizing verification from restrictions announced for subsequent acquisitions, including explicit-source precedence. If Stage 1 cannot establish inherited policy reliably, explicitly classify that case as unsupported rather than describing the Release’s self-membership check as apt’s inherited restriction.
>
> 2. **P315-C2 — Medium — Equivalent renewal can change the frozen verified signer set.**
>
>    **Location:** `update-desk/docs/DESIGN.md:17619–17625`; conflicts with `:17612` and A10 at `:18313`.
>
>    The renewal exception requires unchanged keyring contents and signer policy, but omits the **verified fingerprint set**.
>
>    **Failure scenario:** the keyring permits A and B. At the click, A signs the Release. A replacement Release has identical Packages content and index fields, renewed validity dates, and only B’s signature. It meets the stated renewal conditions, although the frozen verified signer set changed and A10 requires refusal.
>
>    **Suggested direction:** require the verified fingerprint set to remain identical. Define renewal as permitting only the specified Release renewal differences while preserving every other frozen field. A21 should explicitly retain this condition.
>
> The P314 findings stand as follows:
>
> - **P314-C1: partially closed.** Rejecting unsupported source selectors, freezing keyring contents, and requiring matched verifier policy address the main gaps. Release inheritance still needs the correction above.
> - **P314-C2: partially closed.** Authenticated payload binding and current-time validity checks at both checkpoints resolve the expiry problem. The equivalent-renewal exception remains too broad.
> - **P314-C3: closed.** Bounded decompression, verification against the authenticated uncompressed digest and size, and stanza extraction from those same bytes define the representation correctly.
>
> **`fd857bb`’s three clarifications are sound:** the fixed readers preserve the control-account boundary; the backup sequence preserves initial coverage and extends it before mutation; carrying frozen origins into both signed upgrade verbs puts enforcement in the wrapper. The latter must apply the corrected renewal rules alongside the existing transaction-binding checks.
>
> No edits, commits, builds, tests, privileged operations or network operations were performed.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, design only; nothing is built. DESIGN 15.2.2's *apt
origin contract* is revised in place, applying the coordinator's rulings.

- **P315-C1 (Medium): the Release's `Signed-By`.** *The signer policy* now
  names the policy that authorizes the verification:
  - **an explicit source `Signed-By`** naming keyring files takes
    precedence. Those files authorize the verification, and any
    `Signed-By` field in the Release is ignored for it;
  - **no source `Signed-By`, but a `Signed-By` field** in the authenticated
    Release or the stored, previously acquired one: apt's inherited policy
    is in effect. Stage 1 classes it as unsupported, so *unresolved*;
  - **neither:** every key in `trusted.gpg.d`, disclosed on the page.

  The earlier self-membership check is removed. One line notes that the
  Stage 1 VM run records whether stock Debian 13 `InRelease` files carry a
  `Signed-By` field, which A1 depends on their not doing.
- **P315-C2 (Medium): renewal and the signer set.** *Revalidation*:
  - a renewal may differ only in the Release's `Date`, `Valid-Until` and
    payload digest, and in Release content that touches no frozen field;
  - every other frozen field must be identical, **the verified fingerprint
    set included**, and the new Release must be currently valid.

  A21 now requires the same verified key set and states that the same
  refresh signed by another key set is refused, as in A10, whose refusal of
  a changed verified key set stands.
