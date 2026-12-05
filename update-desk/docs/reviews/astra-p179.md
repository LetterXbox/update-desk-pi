# GPT-6 Astra review P179: Task 27 Part D2b, fixes for review P178

- **Review:** GPT-6 Astra, round P179 (2026-11-06), in its own worktree,
  of `git diff c023da3..36636ab`: the fixes for review P178 of PLAN M8
  Task 27 Part D2b. A bounded dotenv parser refuses Compose and Docker
  control keys before Compose runs. Update and restore pass
  `--remove-orphans=false`. The signed hash binds the exact dotenv bytes,
  or their absence. YAML simple keys over 1,024 characters are refused.
  A test no longer changes the mode of a fixture shared between test
  roots. Under the owner's one-day exception (2026-11-06) the fixes were
  written by a separate GPT-6 Astra session; the test-isolation fix was
  Opus 5.5's. Part D2c, Part E, Tasks 27b and 28 and the open owner
  question on systemd 257's own targets were out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P178-C1, and so P177-C2, were found closed. This closes Task 27 Part
  D2b. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`36636ab`.

---

## Part 1 — Review text (P179)

> **ACCEPTED** for Part D2b.
>
> P178-C1, and therefore P177-C2, is closed by this code review. I found no blocking findings in `git diff c023da3..36636ab`.
>
> Non-blocking notes:
>
> - **Dotenv parsing:** I found no concrete accepted-input path that conceals a control assignment through quoting, escapes, `export`, comments or multiline syntax. Expansion and backslashes in values are refused, including `${VAR}` inside quotes. CRLF is supported; BOM, bare CR, tabs, non-ASCII input, empty keys, duplicate keys and unusual key characters are refused. Empty values are allowed. The validator preserves the original bytes for hashing. References: update-desk/crates/ud-root/src/compose_inputs.rs:404; update-desk/crates/ud-root/src/compose_inputs.rs:492.
>
> - **Controls and input discovery:** the case-insensitive namespace checks cover every specifically requested `COMPOSE_*`, `DOCKER_*` and `BUILDKIT_*` control, including profiles, project/file selection, daemon/context/configuration selection, TLS and Bake. I found no concrete missing execution-control input in the examined paths. Children receive the fixed environment and working directory; explicit project, file and env-file arguments constrain discovery, using `/dev/null` when the sibling dotenv is absent. References: update-desk/crates/ud-root/src/compose_inputs.rs:319; update-desk/crates/ud-root/src/systemd.rs:29; update-desk/crates/ud-root/src/docker.rs:98.
>
> - **Orphans and compatibility evidence:** update and restore both supply `--remove-orphans=false`. DESIGN records the v2.33.1 Boolean parser and changed-flag precedence supporting that spelling. The fake tests exercise the intended precedence, but cannot independently prove Compose behavior. I did not inspect the cited upstream snapshots in this round; real dotenv semantics, flag precedence and the installed version’s environment consumers remain explicit VM-stage checks. References: update-desk/crates/ud-root/src/docker.rs:357; update-desk/crates/ud-root/src/docker.rs:567; update-desk/docs/DESIGN.md:8640; update-desk/docs/DESIGN.md:8676.
>
> - **Hash binding:** backup stores the effective model and exact dotenv string; the domain-separated hash distinguishes absence from an empty file and includes comments and line endings. Pull and up independently compare against the signed backup hash, so a dotenv-only edit after pull cannot pass the subsequent up. Restore checks the binding after path restoration. Preflight also compares dotenv inputs before and after configuration evaluation. The documented concurrent-root-actor limitation remains; this is not an atomic filesystem snapshot. References: update-desk/crates/ud-root-proto/src/kinds.rs:234; update-desk/crates/ud-root/src/docker.rs:184; update-desk/crates/ud-root/src/docker.rs:349; update-desk/crates/ud-root/src/docker.rs:420; update-desk/crates/ud-root/src/docker.rs:525.
>
> - **Test isolation:** replacing the `env` link before changing its mode correctly avoids modifying the shared inode. The examined `systemctl`, `dpkg-deb`, `perl`, Node and Docker executable-mutation tests likewise unlink before replacement or permission changes. I found no remaining shared-fixture mutation in those paths. References: update-desk/crates/ud-root/tests/root_ns.rs:1250; update-desk/crates/ud-root/tests/root_ns.rs:816; update-desk/crates/ud-root/tests/root_ns.rs:2434; update-desk/crates/ud-root/tests/root_ns.rs:7261; update-desk/crates/ud-root/tests/root_ns.rs:10666; update-desk/crates/ud-root/tests/root_ns.rs:10914.
>
> - **Tests, documentation and regressions:** the YAML source-key limit matches the documented 1,024-character restriction. Added tests cover control refusals, orphan preservation and unchanged-model dotenv edits, including absent/empty transitions. The fake still uses scripted effective configuration, so parser compatibility remains outside its evidence. I found no additional regression in npm or Parts A–D2a, and no private operational material in the additions. DESIGN accurately retains the old-backup incompatibility and pending installation, integration and VM work.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The acceptance is recorded. Every note is a confirmation or a limit that
is already documented, so nothing changes. The systemd 257 rule is
unchanged and still awaits the owner.

| Note | Response | Where |
|---|---|---|
| Dotenv parsing; controls and input discovery | No change. | — |
| Orphans: the fakes cannot prove Compose's behaviour | No change. Real dotenv semantics, the flag's precedence and the installed version's environment consumers stay VM-stage checks, as DESIGN lists. | — |
| Hash binding: not an atomic filesystem snapshot | No change. The limit on concurrent root actors stays a documented residual. | — |
| Test isolation; tests, documentation and regressions | No change. | — |

### Notes

- Task 27 Part D2b is closed. Part D2c comes next: `service` and its reboot-effect check, the checker's acquisition through `service status` and `compose-status`, the saved `.deb` inventory, and scheduled `apt-keep`.
- PLAN Task 27 gains a P179 note.
- This change touches documentation only, so the P178 verification stands: 1760 passed, 0 failed, 13 ignored; all 218 root-ns tests passed.
