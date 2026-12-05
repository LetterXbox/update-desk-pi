# Update Desk Pi

Standalone public open-source Update Desk project (`update-desk/`).

- **Roles:** **Opus 5.5 authors** implementation and website design; **GPT-6.2 Astra (High) independently reviews**; the coordinator records requirements and review results without writing application code. Reviews follow Hard Guardrail 5 (Tier 1) and `astra-issue-resolver`: one open search per authorized batch or milestone gate, then at most two confirm rounds on listed findings and fix regressions (`pass`/`fail`, no `"partial"`). A batch includes every fix made for its findings. Findings below the fix bar, Copy findings, and `NOT_CRITICAL` resolver rulings close to the backlog with their residual risk and are never fixed inside that batch or auto-scheduled into `"before public release"` batches; only the owner selects backlog items to fix (including any pre-release cleanup batch). A passed gate is reopened only by a `Critical` finding.
- **Public-repo privacy & layout:** keep root to `AGENTS.md`, `CLAUDE.md`, `.gitignore`, and project folders (source/docs in `update-desk/`, generated outputs ignored, scratch outside Git). Never place private LAN catalogs, hostnames/IPs, build-host paths, SSH identities, credentials, thread IDs, or production state in files or Git history—use synthetic examples.
- **Authorization & safety contract (read `update-desk/docs/REQUIREMENTS.md` first):**
  - The owner's click on **Update** is the sole authorization for an update; model output never authorizes action.
  - A deterministic checker, never model judgment, accepts record cards.
  - The desk performs updates deterministically, with no model involved: a card names a built-in update method whose parameters the checker validates, or a custom command the owner approved once on that card. Root work goes only through the host's installed sudo allowlist; rebooting or removing a package requires separate owner approval.
  - Pi discovers (read-only exploration, returning cards for the checker) and firefights: only when the owner starts an incident for a failed or broken update does Pi get administrative access, per incident and per host, time-limited, logged and revoked at close (REQUIREMENTS, *Owner decision (2026-11-16)*).
  - When fixing a Pi prompt or checker behavior bug, add a regression test/eval case that fails before the fix.
  - Preserve deterministic evidence, isolation, and independent verification; workspace rules never authorize live updates, deployments, or migrations.
