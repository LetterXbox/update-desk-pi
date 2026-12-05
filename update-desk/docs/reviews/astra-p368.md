# GPT-6.2 Astra review P368: Pi 1.7.0

- **Review:** GPT-6.2 Astra, round P368 (2026-12-02), in its own checkout of
  `main` at `332168c8`: commits `00a29e4c`, `5d1d90cc`, `6bf07ea1`, `332168c8`
  on `d560acfa`. The owner chose the latest Pi (1.7.0), once gated, and the
  model `gpt-5.4-mini` (REQUIREMENTS *Model for real tests*). The code was
  written by Opus 5.5.
- **Verdict:** pass. No VM acceptance case needs repeating for read-only
  discovery; the acceptance record stays with `f9c09ad`. The changed paths are
  checked on the installed desk before discovery: startup and handshake, then
  a connection test with the configured model.

## Part 1 — Review text (P368, product)

> **Part 1 — Pass for Pi 1.7.0 at `332168c8`.** No previous VM acceptance case needs repeating for this read-only discovery rollout. Keep the one-build acceptance record attached to `f9c09ad`. The changed paths need their own installed-service checks on the desk VM, specifically D1/D2 startup and handshake, then C1 with the configured model, before discovery on a real host.
>
> *(Part 2 of this review covered the owner's private deployment scripts and is kept with them, outside this repository.)*
>
> ### Product evidence
>
> The retained evidence covers E1 and 135 gate specs. V1–V5 support the enabled OpenAI modes, including explicit requests under `--offline`, quiet startup, credential handling on redirects, model enumeration and RPC lifecycle. Anthropic forwarded the credential across origins and correctly remains disabled. V6 distinguishes intentional tool turns from automatic requests. The idle control made four requests against one with warming off. V7–V9 cover credential files, isolated version detection and startup failure handling. The shipped launch retains the explicit extension, `ud_*` restriction, disabled retries and compaction, and `cacheWarming: "off"`. The telemetry controls removed from the launch are absent from this Pi version. The Qwen entries remain disabled, and the connection-error change has regression coverage. (`docs/PI-COMPATIBILITY.md`)
>
> I counted 3,017 passes in the retained suite log, confirmed `release-check: ok`, and compared all four binary hashes. Only `update-desk` changed, to `b9ad67a9…236baf`. The separate 12/12 real-Pi result is recorded by the implementer. The deterministic driver, checker, extension and store have no source changes requiring an update, Restore, migration or incident acceptance rerun. This ruling covers the requested discovery rollout.

## Part 2 — Coordinator's rulings

- **Pi 1.7.0:** accepted as the supported version (`332168c8`).
- **Acceptance:** `f9c09ad` keeps the Stage 1 VM acceptance; the owner's
  installed desk may run `332168c8`'s build for read-only discovery after the
  installed checks above. An update or Restore on that build is a later
  gate.
