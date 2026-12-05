# GPT-6 Astra review P127: the container health design

- **Review:** GPT-6 Astra, round P127 (2026-11-01), in its own worktree,
  of `git diff b21bb98..5b19810`: the container health amendment (DESIGN
  14.13 *Container health* and the related 14.2, 14.4, 14.5 and PLAN
  edits), needed before PLAN Task 25.
- **Verdict:** **changes required**, with four findings (P127-C1 to C4).
  No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`5b19810`.

---

## Part 1 — Review text (P127)

> **CHANGES REQUIRED**
>
> 1. **P127-C1 — High — `update-desk/docs/DESIGN.md:5611`**\
>    `compose ps` without `--all` omits stopped containers. A scaled service with one healthy replica and one exited replica can therefore pass. “Each service runs” also leaves the required replica count undefined. **Fix:** enumerate all service containers, establish expected replica counts from effective configuration, and verify every required replica’s state, image and health. Alternatively, explicitly make scaled services unsupported.
>
> 2. **P127-C2 — High — `update-desk/docs/DESIGN.md:6221`**\
>    Matching only the published port number does not establish ownership of the HTTP endpoint. A container can publish `127.0.0.1:8080` while an unrelated process answers port 8080 on the snapshot address; UDP publication likewise does not establish a TCP endpoint. **Fix:** require a live TCP binding whose host address covers the actual snapshot destination, with explicit IPv4/IPv6 wildcard handling. Repeat this check during verification and restore.
>
> 3. **P127-C3 — Medium — `update-desk/docs/DESIGN.md:6217`**\
>    Docker’s restart count belongs to an individual container, not a Compose service. Recreating a container resets that identity and count; manual stop/start cycles are also not reliably represented by count growth. Thus unchanged counts alone cannot establish the stated two-minute stability guarantee. **Fix:** track each container’s ID, start timestamp, running state and restart count throughout the observation window; replacement, restart or missing evidence must prevent success.
>
> 4. **P127-C4 — Medium — `update-desk/docs/PLAN.md:2845`**\
>    Task 25 now requires live `compose-status` acquisition, but Task 27 implements the wrapper and signer. Stored facts “in tests” do not resolve this production dependency, contradicting the declared ordering. **Fix:** explicitly split Task 25’s fact contract and deterministic evaluation from Task 27’s acquisition and integration, failing closed until available; alternatively, move the prerequisite implementation earlier.
>
> Non-blocking notes: clarify whether health checks added, overridden or disabled by Compose use the effective container configuration. Keep image-ID verification distinct from the existing target-digest equality requirement. The amendment preserves explicit reboot approval and introduces no private material.
>
> The review was **read-only, with no network requests**. No files were edited, created or committed.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted.

| Finding | Response | Where |
|---|---|---|
| P127-C1 Replicas | `compose-status` lists every container, stopped ones included (`ps --all`). Each service's expected count comes from its effective configuration (`deploy.replicas` or `scale`, else 1); the service must have exactly that many containers, and every one must pass. | DESIGN 14.4 verb table, 14.13; PLAN Tasks 25, 28 |
| P127-C2 HTTP binding | `http` needs a TCP binding published by one of the card's services whose host address equals the snapshot destination or is the same-family wildcard (`0.0.0.0` for IPv4, `::` for IPv6). Loopback, other-address and UDP bindings do not count. The binding is read again at verification and after a restore. | DESIGN 14.13; PLAN Tasks 25, 28 |
| P127-C3 Stability | Each container is polled through the window; every sample must show the same container ids, start times and restart counts, and *running*. Replacement, restart, stop or a missing sample fails. | DESIGN 14.13; PLAN Task 28 |
| P127-C4 Ordering | Task 25 defines the compose facts and evaluates step 7 from them, but acquires nothing; without facts a container card is *monitor only: container facts not available*. Task 27 adds `compose-status` acquisition and passes its facts to that evaluation. | PLAN Tasks 25, 27 |
| Notes | The effective health check is read from each container, so one the compose file adds, overrides or disables counts as configured there. The image-id check is stated as additional to step 4's digest equality. | DESIGN 14.13 |

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing, and `git diff --check` passes. A search of the changed files
found no private host names, addresses, account names, thread ids or local
paths.
