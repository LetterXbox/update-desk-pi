# GPT-6 Astra implementation review M1-A8: acceptance

- **Review:** GPT-6 Astra, round M1-A8 (2026-10-23), verifying the answer
  to M1-A7 ([astra-impl-m1a7.md](astra-impl-m1a7.md)).
- **Reviewed:** `5e34188..a0c0e4a`. The reviewer reported a clean checkout
  with HEAD unchanged at `a0c0e4a`.
- **Verdict:** **accepted.** The M1-A review of PLAN Tasks 1–4 is complete,
  with no new findings.
- **Carried forward:** owner-route provenance (saved channels, accepted
  suggestions, imports) and recent authentication for custom commands, to
  Tasks 6–7.

## Review text (M1-A8)

> **Verdict: Accepted. M1-A review of PLAN Tasks 1–4 is complete.**
>
> **I3′ — resolved.** All three M1-A7 malformed targets now produce `FetchFailed` / `pagination_unparsed`, publish no releases, and derive **Can’t verify**. Confirmed through fixture-based fetch/publication/status tests and real loopback HTTP. Earlier malformed-target, relation and undecodable-header reproductions also remain closed.
>
> **New findings: none.** No remaining silent-pagination termination defect was found. All 180 synthetic canonical GitHub-shaped pagination cases passed, including repository-ID paths, query ordering and enterprise-style prefixes/ports. No new Minor compatibility finding. The documented canonicalization restriction still rejects some otherwise valid URI spellings, such as raw apostrophes in queries.
>
> **Scope confirmed:** `5e34188..a0c0e4a` changes exactly:
>
> - `update-desk/crates/ud-adapters/src/upstream/mod.rs`
> - `update-desk/crates/ud-adapters/tests/upstream.rs`
> - `update-desk/docs/reviews/astra-impl-m1a7.md`
>
> **Checks performed:**
>
> - Workspace: **169 passed, 0 failed, 1 ignored helper**.
> - Adapted prior reproductions plus expanded scratch suite: **35 passed, 0 failed**.
> - Grammar probes: 256 ASCII component cases, 16,384 percent-escape pairs, four incomplete/bad escapes, 52 authority/normalization cases and 80 malformed-target placement cases.
> - Prior malformed matrix: **22/22 rejected**; prior valid matrix: **7 accepted, 3 extension forms intentionally refused**.
> - Workspace clippy with `-D warnings` and formatting check passed.
>
> **Limits:** Read-only repository review; all new scratch/build output stayed under `$SCRATCH/udpi-astra-m1a8/`. I read nothing under `~/.codex`, `~/.pi`, `~/.ssh` or `~/.dsh`, and no credential, cookie or key material. No external network request, real SSH connection, inference, deployment, upgrade, migration or push occurred. Compatibility checks used synthetic fixtures, not live GitHub. Omitted `Link` headers remain outside this finding. Owner-route provenance and recent authentication remain deferred to Tasks 6–7.
>
> **Final repository state:** `main`, HEAD `a0c0e4a0d902675073d8643a258cb5d49eab9a50`. `git status --porcelain=v1`, working-tree diff and staged diff were empty.

## Summary of the M1-A series

| Round | Reviewed | Outcome | Answer |
|---|---|---|---|
| M1-A | `cf8371a..a8c085b` | 7 Important, 3 Minor | `15346d1` |
| M1-A2 | `a8c085b..15346d1` | 3 Important, 3 Minor (partial fixes) | `e6cb240` |
| M1-A3 | `15346d1..e6cb240` | 1 Important (pagination) | `878ba96` |
| M1-A4 | `e6cb240..878ba96` | 1 Important (extension URIs) | `58191b8` |
| M1-A5 | `878ba96..58191b8` | 1 Important (URI structure) | `c9bec6b` (extension relations refused) |
| M1-A6 | `58191b8..c9bec6b` | 2 Important (targets, header decoding) | `5e34188` |
| M1-A7 | `c9bec6b..5e34188` | 1 Important (target structure) | `a0c0e4a` |
| M1-A8 | `5e34188..a0c0e4a` | **Accepted** | — |

Lesson carried into the remaining tasks: an input validator that sits on an
evidence path should be built as a strict, documented grammar that fails
closed on its first version. Character lists and lenient parsers
(`url::Url::parse`) do not meet that bar.
