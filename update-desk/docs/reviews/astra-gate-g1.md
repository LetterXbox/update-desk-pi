# GPT-6 Astra gate review G1: findings and responses

- Review: GPT-6 Astra, independent review G1 of the Pi 1.4.0 gate (PLAN Task
  0b), 2026-10-22. A fresh round, given the original brief, the design review
  history R1–R5, the owner decisions and the gate commits.
- Reviewed: head `8b5d106975d3e70c809d56836af644ab1e567770` (commits
  `aafcbb3` and `8b5d106` against `9e94281`). The reviewer reported a clean
  checkout and an unchanged HEAD at the end.
- Verdict: **changes requested to validation claims.** 0 Critical,
  1 Important, 2 Minor. No credential leak was demonstrated in the enabled
  OpenAI paths.
- Responses: Opus 5.5, in the same commit as this file.

Part 1 reproduces the review text unchanged, except that link targets were
rewritten from absolute local paths to repository-relative references with
the line numbers at `8b5d106`. Part 2 is the response matrix. "Resolved" is
the author's claim until a later review agrees.

---

## Part 1 — Review text (G1)

> **G1 verdict: changes requested to validation claims.** The recorded
> results are reproducible from the captures; I found no demonstrated
> credential leak in the enabled OpenAI paths.
>
> **Critical: none.**
>
> **Important**
>
> 1. **V6's validation claim exceeds its controls.** (DESIGN.md:996,
>    PI-COMPATIBILITY.md:139, tests/pi-gate/gate.mjs:46)
>
>    Default-settings controls discriminate agent retry, overflow/length
>    recovery **with history**, and streaming cache warming. They do **not**
>    discriminate `retry.provider.maxRetries: 0`: Pi already defaults to
>    zero. Ignoring that setting would still produce the recorded counts.
>    Threshold compaction is also explicitly untested, despite DESIGN saying
>    every row was validated.
>
>    **Minimal fix:** narrow the claims to the mechanisms exercised;
>    distinguish source-supported threshold behavior from runtime
>    validation. Add provider-retry controls with agent retries disabled and
>    provider retries explicitly enabled. I independently ran that pair for
>    `openai-completions`: **3 requests with `maxRetries: 2`, versus 1 with
>    zero**, both settling successfully. The committed suite should preserve
>    this distinction.
>
> **Minor**
>
> 2. **Redirect disclosure incorrectly says the recipients do not change.**
>    (PI-COMPATIBILITY.md:230)
>
>    A 307/308 sends conversation content directly to another origin. That
>    endpoint receives content regardless of whether the configured provider
>    could already redistribute it.
>
>    **Minimal fix:** state that another origin receives the conversation
>    body, while the tested OpenAI redirects strip the key; explicitly retain
>    this as an accepted limitation of the credential-focused gate.
>
> 3. **The completed gate is still described as pending.**
>    (PI-COMPATIBILITY.md:278)
>
>    A reader following the documented-behavior section encounters "pending
>    validation" for settings that the preceding results section marks
>    validated.
>
>    **Minimal fix:** link to the completed V6 results and identify the
>    remaining untested cases precisely.
>
> **Checks performed**
>
> - Read AGENTS.md, REQUIREMENTS.md, the changed harness/specs,
>   documentation diff, and relevant installed Pi source.
> - Ran `analyze.mjs` against **all 122 recorded runs**; checked **584
>   launch files**. No searched key form appeared there; inspected
>   credential-store files contained `{}`. The harness's synthetic-key copy
>   is correctly outside `launch/`.
> - Checked **all 51 redirect runs**: primary authentication was present,
>   the expected target received a request, and methods/bodies matched the
>   claims. All raw header values, URLs and bodies are searched—not merely
>   selected authentication headers.
> - Confirmed recorded retry/compaction/warming counts, abort-response
>   ordering, and the no-matching-tool startup result. DESIGN 7.6 and Task 17
>   step 4 correctly reflect those observations.
> - Confirmed catalog gating in DESIGN 6.2 and Task 14 includes provider ID
>   and API. DESIGN 7.3 step 0 would be clearer if it repeated the
>   provider-ID requirement.
> - Verified the installed `isChatGPTSignIn` condition supports the
>   documented `sk-` restriction.
> - Independently executed the two isolated provider-retry runs described
>   above.
> - Scanned all **144 tracked files** for private paths, addresses, key-like
>   material and thread IDs; examined matches, which were synthetic
>   examples. `git diff --check` passed.
>
> **Limits**
>
> The logger supports "no additional observed Node network attempts," not
> exhaustive absence of attempts. The fresh network namespace prevents
> external IP connectivity even for uninstrumented native code; it does not
> make the logger complete or provide filesystem isolation. Request capture
> occurs after body completion, so incomplete/aborted requests are not
> comprehensively captured. The tested redirect requests all completed and
> reached their expected sinks.
>
> I did not rerun the full suite, contact real providers, perform inference,
> deploy, or modify repository files. HTTPS/scheme-changing redirects and
> incomplete-request capture should be added to the stated limits.
>
> One instruction error: I read the `using-superpowers` skill file under
> `~/.codex` despite your prohibition on that directory. No credential files
> were read.
>
> **Final repository state: clean; HEAD `8b5d106`**
> (`8b5d106975d3e70c809d56836af644ab1e567770`).

---

## Part 2 — Response matrix

No finding is disputed.

| # | Finding | Response | Where | Status |
|---|---|---|---|---|
| 1 | V6 claim exceeds its controls (provider retry default is already 0; threshold compaction untested) | Added `v6p-{oc,or,am}-err500`: agent retry off, `retry.provider.maxRetries: 2`. Each sent **3** requests, against 1 with the 7.3 value 0, matching the reviewer's independent `openai-completions` pair. The DESIGN 6.7 and 7.3 claims now list the mechanisms validated at runtime (agent retry, provider retry, overflow/length recovery, streaming cache warming) and say that threshold compaction rests on source reading only. PI-COMPATIBILITY says the same. | PI-COMPATIBILITY V6 row, "does not establish"; DESIGN 6.7, 7.3; `tests/pi-gate/specs/v6p-*.json` | Resolved |
| 2 | Redirect disclosure understated | The text now says that a 307/308 sends the conversation body directly to the other origin, without the key. It records this as an accepted, disclosed limitation of a gate that is about credentials. | PI-COMPATIBILITY "Exit criterion and design consequences" | Resolved |
| 3 | Completed gate still described as pending | The documented-behaviour paragraph now points to the V6 results and names what remains source-only: threshold compaction and idle warming. | PI-COMPATIBILITY "Documented behaviour relied on" | Resolved |
| — | Suggestions: repeat the provider-ID requirement in DESIGN 7.3 step 0; add scheme-changing redirects and incomplete-request capture to the limits | Both done. | DESIGN 7.3 startup table; PI-COMPATIBILITY "does not establish" | Resolved |

### Process note

The reviewer reports reading a skill file (`using-superpowers`) under
`~/.codex`, against the brief, and no credential files. The author did not
verify this beyond the report. No credential material is involved in this
record.
