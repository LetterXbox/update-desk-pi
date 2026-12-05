# Resolver record: P364 template evidence after two fix attempts

- **Escalated:** 2026-12-01, under the owner's rule of 2026-11-21. The coding
  model gets two fix attempts on an Astra finding. If Astra still doesn't
  pass it, Claude Fable 5.2 and Gemini 4 Carbon each judge independently
  whether it is critical.
- **Issue:** template units in the checker, raised at P362 (item 8).
- **Decision:** both judges rate both remaining paths **not critical**.
  GPT-6.2 Astra confirmed this in P365.
- **Outcome:** deferred to the first release, with Astra confirming. Both may
  stay open past the whole VM acceptance, the representative test machines and the first
  real-server system-package update.

## Lineage

| Raised | Fix attempt 1 | Reviewed | Fix attempt 2 | Reviewed |
|---|---|---|---|---|
| P362, item 8 | `aeddebb` | P363: partial | `3bd824e` | P364: partial |

The paths P364 names, on the code of `f9c09ad`:
- **(A)** an unusable `Id` repeated in `Names` can establish an empty template
  expansion;
- **(B)** an identity-only answer to a full-property request becomes a unit
  fact with empty actions and dependencies.

The bar is the one of `resolver-p353-1-3.md`.

## Verdict — Claude Fable 5.2 (high)

> ISSUE: A
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: A package ships or extends `pkg@.timer`. `list-units` lists `other@x.timer`, which really carries the alias `pkg@x.timer` and a reboot action. The `show -p Id,Names` reply is `Id=invalid`, `Names=invalid other@x.timer`. `show_names` passes it, no name matches the template, and `template_instances` becomes `Some([])`. Step 7 never judges the instance, so the card can be accepted instead of monitor only.
> REACHABLE AT HEAD: partly. The acceptance is reachable: `crates/ud-adapters/src/checker.rs:2532` tests only that `Id` is in `Names` and the asked name is in `Names`; 2587-2593 filter; 2894-2897 store the list. The unsafe end is not: see the wrapper below.
> REALISTIC: No. systemd prints `Id` as a valid unit name on every version, type and load state. A unit unloaded between the two reads answers with a well-formed stub. Output is not truncated silently: over the cap is a transport error (`crates/ud-adapters/src/transport/process.rs:29`). Only a host that answers wrongly reaches it.
> If not critical:
>   REASONING FOR ASTRA: A host that can send `Id=invalid` can as easily send `Id=other@x.timer`, `Names=other@x.timer`, which no identity rule can detect. DESIGN 14.13 (review P240-C1) already records that step 7's facts are unsealed and that the boundary is the wrapper. After the click, `unit_check` runs before anything is installed (`crates/ud-root/src/step.rs:274,331`; `crates/ud-root/src/units/check.rs:1075`). Its closure takes every instance on disk of an affected template and aliases both ways (`check.rs:603-659`), and judges each file alone, so a reboot action refuses with nothing changed. Given Astra's reply, the wrapper's own reader refuses: every `Names` element must parse as a unit name (`crates/ud-root/src/units/show.rs:139-143`; `names.rs:46-52`), giving `unit_query_failed`. No approval gate is bypassed: the click is still the owner's, and a wrong card grants no reboot.
>   RESIDUAL RISK: On a host answering wrongly, a card shows Update where it should be monitor only. The click then ends in a wrapper refusal before installation, or in a reported parser mismatch and Restore after it. Both are visible.
>   CAN IT WAIT PAST THE NEXT GATE: yes. Close before the first release, as hardening (require `Id` to be a usable unit name). It does not hold the VM acceptance run, the representative test machines or the first real server.
>
>
>
> ISSUE: B
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: An enumerated `pkg@x.timer` passes the identity read. Its full-property block holds only `Id=pkg@x.timer` and `Names=pkg@x.timer`. `show_units` accepts it, `parse_systemctl_show` builds a default fact, the queue drains and `complete` is true. Step 7 reads the empty actions as none and can accept the card, though the timer's actions were never read.
> REACHABLE AT HEAD: partly. The acceptance is reachable: `crates/ud-adapters/src/checker.rs:2142-2180` requires no key; 2633 checks identity only; 2658 sets `complete`; `crates/ud-core/src/checker.rs:976` treats `""` as `none`; 4826 then finds no action. The unsafe end is not.
> REALISTIC: No. All sixteen properties asked for sit on systemd's Unit interface beside `Id` and `Names`, come from one bus call, and print for every type and load state. As far as I know `-p` prints empty values too, and an older systemd lacks at most `OnSuccess`; that is from memory, not checked on a host. A failed read exits non-zero and is refused (`checker.rs:2630`); over-cap output is a transport error; a short block count is refused. Only a forged or broken `systemctl` on the control account's side reaches it.
> If not critical:
>   REASONING FOR ASTRA: Such a host can as easily print `FailureAction=none`, so a completeness rule moves no trust boundary (DESIGN 14.13, P240-C1). After the click, `unit_check` judges the package's template in both versions, and every file on disk for the template, its instances, drop-ins and aliases, before installing (`crates/ud-root/src/units/check.rs:603-659,1075`). A reboot action in any file refuses with nothing changed. Given Astra's block, the wrapper's reader refuses because `LoadState` and `NeedDaemonReload` are missing (`crates/ud-root/src/units/show.rs:259-262`). That reader runs in the pre-install read of outside dependencies and in the live check (`show.rs:455,530`). A service restart needs all four action keys (`service_complete`, `show.rs:267`; `crates/ud-root/src/service.rs:78`).
>   RESIDUAL RISK: A wrong card showing Update, ending in a visible wrapper refusal. One limit on the claim: the wrapper's non-service read refuses Astra's block for the two missing keys, not for missing actions. Its pre-install protection for this timer is the file check.
>   CAN IT WAIT PAST THE NEXT GATE: yes. Close before the first release: require `LoadState` and the four actions in every full-read block, checked against captures from the supported systemd versions so it causes no false unavailable. It does not hold the VM acceptance run, the representative test machines or the first real server.

## Verdict — Gemini 4 Carbon (high)

> ISSUE: A
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: An apt package card ships or extends `pkg@.timer` (`crates/ud-adapters/src/checker.rs:2785-2815,2890-2892`). On the host, `other@x.timer` is loaded, aliased to `pkg@x.timer`, and sets `FailureAction=reboot`. `loaded_instances` lists `other@x.timer` and runs `systemctl show -p Id,Names -- other@x.timer` (`checker.rs:2552-2586`). If stdout is `Id=invalid` and `Names=invalid other@x.timer` with exit code 0, `show_names` accepts the block because `id` is in `Names` and `Names` contains `other@x.timer`, without checking `unit_name_ok(id)` (`checker.rs:2513-2535`). Because `template_of("invalid")` is `None`, `loaded_instances` stores `h.template_instances = Some([])` (`checker.rs:2588-2597`), step 7's `subjects` and `reboot` omit `other@x.timer` (`crates/ud-core/src/checker.rs:3292-3306,4745-4840`), and the checker returns `Verdict::Accepted` instead of `MonitorOnly`.
> REACHABLE AT HEAD: yes, to `Verdict::Accepted` in the checker from transport stdout (`crates/ud-adapters/src/checker.rs:2513-2535,2587-2597`, `crates/ud-core/src/checker.rs:3292-3306,4745-4840`), but blocked before host mutation by `ud-root` (`crates/ud-root/src/step.rs:274,348`, `crates/ud-root/src/units/check.rs:603-755,1075`, `crates/ud-root/src/units/show.rs:139-143,274`).
> REALISTIC: No. Across systemd versions, unit types, and load states, PID 1 admits unit `Id` and `Names` entries only after `unit_name_is_valid`. A unit unloading between `list-units` and `show` still answers with `Id=other@x.timer` and `Names=other@x.timer` (`LoadState=not-found`), and output above `HOST_OUTPUT` fails with `TransportError::OutputTooLarge` instead of truncating (`crates/ud-adapters/src/transport/process.rs:29-31`). Only a broken or tampered `systemctl` (or spoofed D-Bus peer) on the control login could emit `Id=invalid`.
> REASONING FOR ASTRA: Only `Update::Apt` populates `templates` in `host_facts` (`crates/ud-adapters/src/checker.rs:2785-2815,2890-2893`), since `m.health.unit` rejects templates and `list_services` excludes `@.service` (`checker.rs:2479`), and `update_row` offers `Update` only for apt and user-account npm (`crates/ud-core/src/update_row.rs:677-681,926-928`). Even if a faulty control-account `systemctl` produced `Verdict::Accepted`, an apt row needs `h.apt_plan` from root's `apt-plan` before offering `Update` (`crates/ud-adapters/src/checker_root.rs:896-917`, `update_row.rs:1079-1085`), and on any owner click—individual or system-packages (`crates/ud-exec/src/driver.rs:538,605,738,784`)—`ud-root` runs `units::unit_check` before unpacking (`crates/ud-root/src/step.rs:274,348,937`). In Astra's `other@x.timer` example, `unit_check` inspects unit files, drop-ins, symlinks, and `Alias=` directly across `SEARCH_PATH` (including `/run/systemd/generator*`) and candidate `.deb`s (`crates/ud-root/src/units/mod.rs:85-99`, `check.rs:603-755,1440-1490`), links `pkg@x.timer` to `other@x.timer`, and refuses `FailureAction=reboot` with `UnitRebootAction` (`changed: false`). Independently, `ud-root`'s `parse_show` validates `Id` and every `Names` item via `Name::parse` (`crates/ud-root/src/units/show.rs:139-143,176,274`), rejecting `invalid` with `UnitQueryFailed` in `safe_outside`, `live_check` (`show.rs:455-510,530`), and `service::walk` (`crates/ud-root/src/service.rs:78,156`). No approval gate, host state, backup, or `AGENTS.md` rule is breached.
> RESIDUAL RISK: If a host's unprivileged `systemctl` emits an invalid `Id` repeated in `Names`, the card can be recorded `accepted` rather than `monitor_only`; the item then visibly stops at `Re-check` (no `apt_plan`) or `not started` when `ud-root` refuses planning or upgrade.
> CAN IT WAIT PAST THE NEXT GATE: yes. It must close before the first release.
>
> ISSUE: B
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: An apt package ships or extends `pkg@.timer`, and `loaded_instances` enumerates `pkg@1.timer`, which has `FailureAction=reboot` (or `OnFailure=reboot.target`). `show_units` runs `systemctl show -p <SHOW_PROPERTIES> -- <batch>` (`crates/ud-adapters/src/checker.rs:2117,2626-2634`). If `pkg@1.timer`'s block has only `Id=pkg@1.timer` and `Names=pkg@1.timer` with exit code 0, `show_names` passes (`checker.rs:2633`) and `parse_systemctl_show` builds a `UnitFact` with empty action strings and dependency lists (`checker.rs:2148-2180`). While `health_unit` rejects an empty `load_state` (`crates/ud-core/src/checker.rs:3212`), `reboot` checks non-health units only via `UnitFact::actions()`—which ignores `""` alongside `"none"` (`ud-core/src/checker.rs:968-978`)—and `dependencies()`. Once queued units drain, `units.complete` is `true` (`checker.rs:2658`) and the card reaches `Verdict::Accepted`.
> REACHABLE AT HEAD: yes, to `Verdict::Accepted` in the checker for non-health subjects or dependencies from transport stdout (`crates/ud-adapters/src/checker.rs:2142-2181,2633-2659`, `crates/ud-core/src/checker.rs:968-978,4758-4840`), but blocked before unsafe host mutation by `ud-root` (`crates/ud-root/src/step.rs:274,348`, `crates/ud-root/src/units/check.rs:603-755,1075`, `crates/ud-root/src/units/show.rs:259-275`).
> REALISTIC: No. With `-p SHOW_PROPERTIES`, `systemctl show` prints requested `org.freedesktop.systemd1.Unit` properties from `GetAll("")` even when empty. Across Debian systemd (252/257), unit types, and load states—including a unit unloading to `not-found` between `loaded_instances` and `show_units`—PID 1 returns `LoadState`, all four `*Action` keys, and dependencies; even pre-249 systemd lacking `OnSuccess` prints `LoadState`, actions, and the other dependencies, never `Id` and `Names` alone. Output above `HOST_OUTPUT` fails with `OutputTooLarge` (`crates/ud-adapters/src/transport/process.rs:29-31`), and D-Bus/write errors exit non-zero (`checker.rs:2630`). Only a broken or tampered `systemctl` on the control login can emit an identity-only block.
> REASONING FOR ASTRA: In Astra's `pkg@1.timer` example, before an individual apt card offers `Update` (`crates/ud-adapters/src/checker_root.rs:896-917`, `crates/ud-core/src/update_row.rs:1079-1085`) and again upon an owner click on either the individual or system-packages row (`crates/ud-exec/src/driver.rs:538,605,738,784`), `ud-root` runs `units::unit_check` (`crates/ud-root/src/step.rs:274,348,937`). `unit_check` does not rely on `systemctl show` for affected templates or instances: it parses unit files and drop-ins directly from `SEARCH_PATH` and candidate `.deb`s (`crates/ud-root/src/units/check.rs:603-755,1075`) and refuses `FailureAction=reboot` (`UnitRebootAction`) or `reboot.target` (`UnitRebootDependency`) with `changed: false`. Furthermore, `ud-root`'s `parse_show` requires `LoadState` and `NeedDaemonReload` in every block (`crates/ud-root/src/units/show.rs:259-263`), so an `Id`+`Names`-only reply fails with `UnitQueryFailed` in `safe_outside`, `live_check` (`show.rs:389,530`), and `service::walk`, which also requires `service_complete` covering all action and dependency keys (`show.rs:267-275`, `crates/ud-root/src/service.rs:78`). For the only non-wrapper method offered (`update_row.rs:677-681,926-928`, user-account npm), `DeskDriver::npm` has no root access and restarts no system unit (`driver.rs:38,676-706`). No bar clause is met.
> RESIDUAL RISK: If a host's unprivileged `systemctl` omits safety properties while keeping `Id` and `Names`, a card with an unsafe non-health unit can be marked `accepted` rather than `monitor_only`; `ud-root` visibly stops apt planning or upgrade before changes (`Re-check` or `not started`).
> CAN IT WAIT PAST THE NEXT GATE: yes. It must close before the first release.

## Confirmation — GPT-6.2 Astra P365 (high), HEAD `b80aaee`

> 1. **A — Confirmed non-critical. Close before the first release.** For a listed `other@x.timer`, the checker accepts `Id=invalid` when `Names` contains both `invalid` and the requested name. That reply can make the checker record an empty set of matching instances and accept the card. The owner must still click Update. Before package installation, the root wrapper independently follows aliases and examines affected unit files and drop-ins for reboot actions. Its own unit reader also rejects `invalid` in `Names`. A may stay open through whole-VM acceptance, the representative test-machine runs and the first real-server system-package update.
>
> 2. **B — Confirmed non-critical. Close before the first release.** A full-property reply containing only `Id` and `Names` can leave a timer’s actions and dependencies empty. Once the queue drains, the checker can mark that evidence complete and accept the card. For the reported timer, the wrapper independently checks the installed and candidate unit files before installation. Where the wrapper queries live properties, its parser rejects the identity-only reply because `LoadState` and `NeedDaemonReload` are missing. B may stay open through the same three gates.
>
> 3. **Yes. The whole VM acceptance may run now, once, on the `f9c09ad` build.** Identify the staged binaries by hash before starting. Only review and planning documents changed between `f9c09ad` and the reviewed HEAD `b80aaee`. The co-installed-instance comparison and manual-recovery wording were already closed. Nothing else in P364 holds the run. This ruling clears the run to start. Acceptance credit depends on its result.
