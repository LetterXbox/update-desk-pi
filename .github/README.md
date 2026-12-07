# Update Desk Pi

> **Archived (2026-12-07).** After several months of building and live-testing Update Desk Pi on a personal homelab, this project was retired. Maintaining a dedicated web server, VM, reverse-proxy auth route, per-host root wrapper, and sudoers sealing turned out to be far more operational overhead than simply running a scheduled, read-only audit inside an existing coding-agent harness (such as T3 Code) and approving updates interactively in a thread.

## What replaced it: a biweekly scheduled audit

Instead of a bespoke update daemon, a recurring read-only scheduled task in an agent harness handles discovery, version checks, and hygiene checks across hosts—and stops before changing anything:

```markdown
Schedule: biweekly (every other Sunday, read-only)

1. Check each managed host over SSH (strictly read-only—no installs, restarts, or edits):
   - Pending OS/package updates (`apt-get -s upgrade`, Homebrew, global CLI tools)
   - Running container images and service health against upstream releases
   - Disk headroom, stale caches/worktrees, and config drift
2. Check self-maintained repositories for outdated base images, pinned binaries,
   package dependencies, open update PRs, and failing CI runs.
3. Mark any unreachable source as `Unverified` rather than current.
4. Report a concise table of findings and proposed commands, then stop and wait
   for owner approval before applying any update.
```

Because the agent harness already has SSH access, skills/runbooks, and human-in-the-loop approval in a conversation thread, the audit stays easy to adjust as the homelab evolves without maintaining separate update infrastructure.

---

Update Desk Pi is a self-hosted web page written in Rust that shows what software runs on your machines, whether a newer version exists, and how each piece updates. An optional Pi assistant discovers installed software read-only and returns record cards; version checks and updates run as deterministic code without a model.

- [Build, install, and safety model (README)](../update-desk/README.md)
- [v0.1.0 pre-release](https://github.com/LetterXbox/update-desk-pi/releases/tag/v0.1.0)
- [Owner requirements and safety contract](../update-desk/docs/REQUIREMENTS.md)

## License

Update Desk Pi's own code and documentation are dual-licensed under [MIT](../update-desk/LICENSE-MIT) or [Apache-2.0](../update-desk/LICENSE-APACHE), at your option. Third-party material in this repository keeps its own licenses; see [THIRD-PARTY.md](../update-desk/THIRD-PARTY.md).
