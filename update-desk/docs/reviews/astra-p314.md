# GPT-6 Astra review P314: the apt origin contract amendment (changes required)

- **Review:** GPT-6 Astra, round P314 (2026-11-16), in its own checkout,
  of `git show 461beab`. That commit restates DESIGN 15.2.2's apt origin
  guarantee after a read-only probe on a Debian 13.7 test VM (apt 3.0.4)
  showed that apt keeps no record of the key that verified a `Release`
  file. It was written by Opus 5.5 through a helper session. Design read
  only.
- **Verdict:** **changes required** before Stage 1 keeps its P313
  acceptance. The source-policy approach is sound.
  - **P314-C1 (High):** "effective keyring" does not cover apt's signer
    restrictions.
  - **P314-C2 (High):** equal frozen fields do not establish that the
    `Release` file is still valid.
  - **P314-C3 (Medium):** the Packages hash rule leaves undefined which
    representation is hashed.
  - **Accepted:** broad default-key trust with the page disclosure, and
    the ambiguity rule. Keyring changes are covered.
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to DESIGN.md at
`461beab`.

---

## Part 1 — Review text (P314)

> **P314 verdict: CHANGES REQUIRED.** Reviewed `461beab` against P313’s acceptance. The source-policy approach remains sound, but the amended contract needs three corrections before Stage 1 retains acceptance.
>
> **1. P314-C1 — High — “Effective keyring” does not fully specify apt’s signer restrictions.**
>
> **Location:** `update-desk/docs/DESIGN.md:17558–17563`, `:17570`.
>
> `Signed-By` can specify keyring files, fingerprint selectors, subkey restrictions (`!`), or embedded keys. Apt can also inherit fingerprint restrictions from previously acquired Release metadata. A nonempty set of primary fingerprints from a keyring does not, by itself, enforce these restrictions. `Sourcesentry` identifies a source entry; its referenced configuration must be parsed.
>
> **Failure scenario:** a keyring contains A and B, but the source permits only A. Retained metadata signed by B verifies against that keyring and satisfies the stated nonempty-set rule, although it does not satisfy the source’s apt policy. Likewise, collapsing a signing subkey to its primary fingerprint cannot establish compliance with an `A!` restriction.
>
> **Suggested direction:** define the supported source-policy resolver, including signer selectors and their semantics. Unsupported forms must become unresolved. Freeze the resolved restrictions as well as keyring contents, and evaluate them again at dispatch. Explicitly define the verifier’s policy configuration and `--policy-as-of` handling; comparing fingerprint sets across observations does not establish equivalence with apt’s policy.
>
> **2. P314-C2 — High — Equality of frozen fields does not establish current Release validity.**
>
> **Location:** `update-desk/docs/DESIGN.md:17568–17586`, `:17594–17598`.
>
> The establishment rules omit Release `Date`/`Valid-Until` checks and their effective apt settings. The frozen fields also do not explicitly identify the authenticated Release payload or its validity fields.
>
> **Failure scenario:** refresh succeeds shortly before `Valid-Until`; download and backup cross that deadline. The final re-read finds identical index fields, keys, hashes and package version. `sqv` still verifies the signature, so the stated checks permit installation using expired metadata. Signature validity does not enforce the Release document’s expiry.
>
> A scheduled refresh can also replace `InRelease` with one having unchanged package hashes and signer fingerprints but different validity fields, without changing the explicitly frozen values.
>
> **Suggested direction:** at both revalidation points, rerun the complete establishment predicate, including current-time validity under a defined policy. Bind verification and parsing to the same Release bytes. Freeze its authenticated security fields or payload digest, and explicitly define whether an otherwise equivalent renewal is permitted. Add expiry and same-package Release-refresh cases to A10/A20.
>
> **3. P314-C3 — Medium — The Packages hash rule leaves the hashed representation undefined.**
>
> **Location:** `update-desk/docs/DESIGN.md:17547–17555`.
>
> Apt can store a Packages index locally as `.lz4`, while Release authenticates the uncompressed Packages content and repository-provided compressed representations. The local cache file’s raw SHA-256 need not appear in Release.
>
> **Failure scenario:** an ordinary signed Debian source uses locally recompressed indexes. Hashing the file returned by `showpkg` and comparing that digest with Release rejects a legitimate candidate, preventing A1.
>
> **Suggested direction:** specify the exact index mapping and representation: for example, bounded decompression followed by verification against the authenticated uncompressed Packages digest and size. Extract the candidate stanza from those same verified bytes.
>
> **Answers to the policy and completeness questions:**
>
> - **P312-C1’s conceptual resolution still holds.** Independent re-verification can establish current source policy without claiming historical installation provenance. The procedure is buildable once the gaps above are resolved.
> - **Broad default-key trust is acceptable for Stage 1**, with the stated page disclosure and only where that is the source’s actual effective policy. Repository-specific key pinning need not become a new requirement.
> - **The ambiguity rule is acceptable:** rejecting more than one non-status index is conservative and addresses the signed/unsigned duplicate-source problem.
> - **Keyring changes are covered** by re-reading the complete path-and-content set. The existing host lock covers the desk’s scheduled refresh concurrency. Release validity and refresh semantics remain incomplete.
>
> No edits, commits, builds, tests, root operations or network operations were performed.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, design only; nothing is built. DESIGN 15.2.2's *apt
origin contract* is revised in place, applying the coordinator's rulings.
**Also in this round:** fd857bb's three Stage 1 clarifications:
- 15.2.9 lists the control login's fixed metadata readers. `apt-cache
  policy` leaves system context on wrapper hosts;
- the backup order is the same in the apt row and in 15.2.8 step 2;
- the frozen apt origin is compared inside the signed upgrade call.

- **P314-C1 (High): signer restrictions.** *The signer policy* defines the
  supported resolver:
  - with no `Signed-By`, every key in `trusted.gpg.d`, disclosed on the
    page;
  - a `Signed-By` naming one or more keyring files;
  - a fingerprint selector, a `!` subkey restriction, an embedded key, any
    unrecognised form, or a `Sourcesentry` file that cannot be parsed is
    *unresolved* in Stage 1.

  The resolved key set (paths and content hashes) and the signer policy are
  frozen. *The verification* adds:
  - the verified set is the **primary-key** fingerprints `sqv` prints, and
    subkey restrictions are unsupported for now;
  - a `Signed-By` field in the authenticated Release must be a plain
    fingerprint list containing a verified fingerprint. Any other form is
    unresolved;
  - `sqv` uses the same crypto policy file and `--policy-as-of` rule as the
    host's apt, read from its configuration where apt exposes them. An apt
    version or configuration the wrapper cannot match is unresolved.

  *Revalidation* evaluates all of this again at both points.
- **P314-C2 (High): Release validity.** *Current validity*:
  - by the host's clock, the authenticated `Date` is not in the future and
    `Valid-Until` has not passed, under the host's effective
    `Acquire::Check-Valid-Until`, `Check-Date` and `Max-ValidTime`;
  - a source with either check turned off is unresolved;
  - fields are parsed from the bytes `sqv` authenticated (`--output`).

  The frozen set adds the authenticated Release's digest, `Date` and
  `Valid-Until`. *Revalidation*:
  - at pre-start and inside the signed upgrade call, the whole predicate
    runs again, validity at the current time included;
  - an **equivalent renewal** is permitted and recorded in the run record.
    Equivalent means the candidate's `Packages` digest, the stanza's
    `SHA256`, the index fields and the resolved signer policy and key set
    are unchanged, and the new Release is currently valid;
  - any other difference is *changed since the click*.

  The general *Revalidated before execution* bullet and the in-install
  bullet name the exception. A10 adds a `Release` expiring between the
  click and the upgrade. The new A21 covers the same packages refreshed
  with new validity fields: permitted and recorded.
- **P314-C3 (Medium): the Packages representation.** *The Packages index*:
  - the lists file is mapped to its Release `MetaKey`;
  - it is decompressed within a size bound (plain or local compression such
    as `.lz4`) and verified against the authenticated uncompressed
    `Packages` SHA-256 and size;
  - the candidate stanza comes from those verified bytes;
  - an unknown compression or an oversize index is unresolved.

  The frozen set holds the `MetaKey` and the uncompressed digest and size.
  A20 adds the unsupported `Signed-By` forms and turned-off validity
  checks.
