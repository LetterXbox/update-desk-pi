# GPT-6 Astra review P244: Task 28c Part A, owner decision 53 (assistant-card readers)

- **Review:** GPT-6 Astra, round P244 (2026-11-11), in its own worktree,
  of `git diff b98a302..9746b89`: owner decision 53, made by Opus 5.5
  through a helper session. It binds an assistant card's readers and
  never echoes a value a reader read. Code read only; the reviewer did
  not compile or run the tests.
- **Verdict:** **changes required**, with six findings and non-blocking
  notes. P244-C1, C2 and C4 are high, and C3, C5 and C6 are medium.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file. The coordinator set the calls and narrowed the helper's
  C1 rule to card-named paths.

Part 1 reproduces the review text unchanged; its references are already
repository paths. Line numbers refer to `9746b89`.

---

## Part 1 — Review text (P244)

> **CHANGES REQUIRED**
>
> References below are into `9746b89`, relative to `update-desk/`.
>
> 1. **P244-C1 — High: parseable reader values still reach Pi through observations.**  
>    An assistant card can read `tool/VERSION` beneath its enrolled install root using `first_line` and `scheme = "debian"`. A digit-led hexadecimal secret parses as a Debian version. With a linked upstream, the card can pass or become monitor only; both save observations. `observations_of` retains the value, and `ud_evidence_get` returns it verbatim. This requires no symlink or owner acceptance of the card. Rejecting only unparseable values does not implement “never echo.”  
>    References: `crates/ud-core/src/update_row.rs:57`, `:66`, `:75`; `crates/ud-store/src/card_checks.rs:411`; `crates/ud-assistant/src/tools.rs:629`. The installed value also enters update prompts at `crates/ud-assistant/src/update_driver.rs:421`.
>
> 2. **P244-C2 — High: pre-start errors still disclose unparseable reader output.**  
>    After an accepted card is clicked, its version file can contain a different, non-version first line. The pre-start read passes that value to `prestart_decision`, which embeds both `now` and the version parser’s value-bearing error in its refusal. The executor persists this text, and the run page displays it. The labelled *already up to date* branch also prints `now`. Thus the verification-text changes leave another read-value disclosure on the run page, accessible under the current no-password viewing mode.  
>    References: `crates/ud-core/src/click.rs:219`, `:224`; `crates/ud-exec/src/prestart.rs:190`, `:310`, `:317`; `crates/ud-web/src/view_updates.rs:459`.
>
> 3. **P244-C3 — Medium: derived reader paths bypass the owner’s denylist.**  
>    With enrolled root `/opt/tool`, an owner pattern excluding `/opt/tool/releases`, and a release reader naming `manifest.json` and `bin/tool`, step 2 checks `/opt/tool/manifest.json` and `/opt/tool/bin/tool`. The reader actually opens files beneath `/opt/tool/releases/<version>-<id>/`. Those forbidden files are read. Similarly, `pip_metadata` checks only the venv, so an owner exclusion on its `site-packages` or `METADATA` path is ignored. These are concrete forbidden reads even when extraction eventually fails. Apply the policy to actual derived paths before opening them.  
>    References: `crates/ud-core/src/checker.rs:1440`, `:1456`; `crates/ud-adapters/src/app_state.rs:214`; `crates/ud-adapters/src/checker.rs:984`.
>
> 4. **P244-C4 — High: registry identity binding trusts forgeable path evidence.**  
>    Pi controlling the control account can fabricate helper facts showing `/usr/bin/node` linking into a script item’s install root, with root ownership throughout. `registry_target` accepts those facts as identity proof. Execution still invokes `/usr/bin/node`; subsequent `installed_now` reads check root ownership but never repeat the install-root binding. A forged older checker observation followed by the real system Node version reaching the target can therefore end the unrelated script item *already up to date*, with the account-evidence label. No real root-owned link needs changing. Under the stated threat model, unsealed facts cannot establish this binding.  
>    References: `crates/ud-core/src/checker.rs:1957`, `:1985`; `crates/ud-adapters/src/checker.rs:351`, `:725`, `:752`; `crates/ud-exec/src/prestart.rs:300`.
>
> 5. **P244-C5 — Medium: tightening the denylist does not invalidate accepted cards.**  
>    Accept an assistant card reading `/srv/tool/VERSION`, then add `/srv/tool` to the owner’s denylist without changing roots. The settings save does not create a new enrolment revision. Existing checker answers remain selectable because their lookup keys omit the denylist, and `installed_now` does not consult it. An owner click before the next re-check consequently reads the newly forbidden file. Bind acceptance validity and execution reads to the current denylist policy.  
>    References: `crates/ud-adapters/src/checker.rs:2612`, `:725`; `crates/ud-web/src/routes/discovery.rs:127`, `:144`; `crates/ud-store/src/card_checks.rs:787`; `crates/ud-store/src/clicks.rs:439`.
>
> 6. **P244-C6 — Medium: concurrent identity changes bypass the three-attempt limit.**  
>    Submit four cards concurrently with the same record name but different `install_root` values. The running-check exclusion matches only `item_key`; the new record-id counter counts only finished failures or abandoned runs. All four can therefore acquire evidence before any finishes. Abandonment also matches only the identity key. The discovery budget still bounds total work, but the promised per-record attempt limit does not hold. Use the same identity-or-record rule for running claims and abandonment.  
>    References: `crates/ud-store/src/card_checks.rs:221`, `:308`, `:639`.
>
> Non-blocking notes:
>
> - File reads reject symlinks and multiple hard links. Release-link targets must match the fixed `releases/<version>-<id>` grammar; a direct link to `.env` is refused.
> - Apt’s reader must match the candidate package, which must belong to the update’s package list. Brew names share the same restricted lowercase grammar.
> - Budget reservation charges one operation; settlement refunds unused bytes, including cancellation. I found no double charge.
> - Older inputs default `denylist` correctly, and `checker-9` results require re-checking. The matcher move preserves exploration’s matching logic.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response |
|---|---|
| P244-C1 parseable values reach Pi | A value is *version-shaped* when it parses under the card's scheme, is at most 40 bytes, holds a digit, a `.` and a digit in a row, and has no hex run longer than 8; a validated `sha256:` digest is exempt. For assistant cards whose reader reads a path the card names (`file_version`, `pip_metadata`, `runtime_state_version`, `release_link_version`, the Homebrew readers, since the card names the prefix), step 5 refuses any other value (`installed_not_version_shaped`) and records no observation. `dpkg_version` of the `apt_candidate` package and `docker_image_digest` are exempt, so date-versioned packages such as `tzdata` are accepted. Pi's tools (`ud_inventory_list`, `ud_record_get`, `ud_evidence_get`) and the update and fix prompts show any value that is not version-shaped as *not version-shaped*, whatever the reader. Assistant file readers may not use `opaque`. |
| P244-C2 pre-start errors disclose reader output | The pre-start, restore and labelled *already up to date* texts carry no read value for any card; the version parser's error no longer repeats the value; step 7's restore reasons no longer print dpkg's installed version. No owner-only field exists for these values, so the page shows none. |
| P244-C3 derived paths bypass the denylist | `Reader::ask` checks the root and every operation's exact path against the effective denylist (built-in plus owner patterns) before sending. This covers release, runtime, pip (`site-packages`, `METADATA`) and Homebrew reads. Step 2 stays as the early refusal. |
| P244-C4 registry binding trusts forgeable facts | Assistant `script` and `self_update` cards can no longer use `registry_version`. The link binding is removed. |
| P244-C5 a tightened denylist leaves accepted cards | `card_answer_in` compares the stored input's effective-denylist hash with the host's patterns now, and any difference retires the answer, for every card on the host. `installed_now` takes the current denylist on every read. |
| P244-C6 concurrent cards bypass the attempt limit | Running claims, abandonment, the failure count, the pass check and the *Not tracked* lookup all use the identity key or the record id. |

### Notes

- `CHECKER_VERSION` is `checker-11`. Answers made under earlier checkers need
  a re-check.
- **Residuals:**
  - the root wrapper derives its pip `dist-info` path inside `ud-root`, but
    that root read only follows a successful account read, which now
    refuses a denied path;
  - a cask's `.metadata` directory is listed one level deep, returning
    names but no content.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2383 passed,
    0 failed, 19 ignored;
  - workspace clippy and fmt pass;
  - the pi-extension tests pass.
