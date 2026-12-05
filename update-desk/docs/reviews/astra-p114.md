# GPT-6 Astra review P114: design of the owner decisions of 2026-11-01

- **Review:** GPT-6 Astra, round P114 (2026-11-01), in its own worktree,
  of `git diff ede19cf..bc48a2b`: the owner decisions of 2026-11-01 in
  AGENTS.md, REQUIREMENTS, DESIGN section 14 with its markers, PLAN
  milestone M8 and the README. A design review; no code had changed.
- **Verdict:** **changes required**, with 18 findings (P114-C1 to C18). The
  owner decisions (Q1 to Q6, section 13 items 24 to 39) were not reopened.
  No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`bc48a2b`.

---

## Part 1 — Review text (P114)

> **CHANGES REQUIRED**
>
> Reviewed `ede19cf..bc48a2b` at `bc48a2b`. The new requirements support the overall direction of DESIGN 14 and M8, but several enforcement and recovery guarantees are underspecified. These findings do not reopen Q1–Q6 or the settled authority model.
>
> 1. **P114-C1 — High — Click snapshot lacks a complete authorization contract.**\
>    `update-desk/docs/DESIGN.md:5143`\
>    Recording host/account identifiers and versions does not specify binding to the destination, SSH identity, published observations, execution policy or approval lifetime. There is also no stale-page comparison or duplicate-click idempotency rule. A changed observation could authorize a target different from the one displayed. **Fix:** define the immutable snapshot fields, transactional comparison with the displayed revisions, idempotency, expiry and dispatch-time identity checks. Keep commands dynamic.
>
> 2. **P114-C2 — High — `program_version` grants execution during discovery without establishing read-only behavior.**\
>    `update-desk/docs/DESIGN.md:5172`\
>    An installed executable plus `--version`, `-V` or `version` is not equivalent to a reviewed registry probe. Programs can interpret those arguments differently and mutate state before any Update click. Section 3.1 explicitly explains this distinction. `file_version` also needs an independently authorized read root; letting the proposed card authorize its own root defeats that boundary. **Fix:** specify reviewed executable/argument contracts or enforced isolation, and bind file reads to enrolled roots. Define parser parameters and execution limits.
>
> 3. **P114-C3 — High — Checker acceptance does not establish the advertised update reliability or health.**\
>    `update-desk/docs/DESIGN.md:5195`, `update-desk/docs/DESIGN.md:5232`, `update-desk/docs/DESIGN.md:5324`\
>    The new machine sections lack typed schemas and validation rules. A known `update.kind`, parseable versions and an available wrapper verb do not prove a usable update or restore procedure. An arbitrary upstream URL may describe another product. A version read alone cannot establish that a service works; an unrelated HTTP redirect can satisfy the proposed health rule. **Fix:** define method identity, capability checks, backup prerequisites and health types tied to the item. Report precisely what passed rather than presenting these checks as proof of reliability. Specify channel/pin enforcement and equality-only handling for digest schemes.
>
> 4. **P114-C4 — High — Model-supplied URL fetching omits essential SSRF enforcement details.**\
>    `update-desk/docs/DESIGN.md:5183`\
>    Checking DNS results does not prevent a client from resolving again when connecting. Proxy behavior, IPv4 embedded in IPv6, credentials across redirects and subsequent scheduled fetches are unspecified. Existing section 7.8 already specifies stronger connection pinning and address filtering. **Fix:** reuse that transport policy, explicitly connect only to validated addresses, disable ambient proxies, and validate every redirect and scheduled fetch. Define a separate restricted policy for health URLs on managed hosts.
>
> 5. **P114-C5 — Medium — Checker reproducibility, retry accounting and fetch budgets need reconciliation.**\
>    `update-desk/docs/DESIGN.md:5159`, `update-desk/docs/PLAN.md:2754`\
>    Live host and upstream reads change; reproducibility requires retaining the consumed evidence and checker/parser versions, not just step outcomes. “Three resubmissions” permits four submissions, whereas the named test ends on the third failure. The blanket 2 MiB cap also conflicts with section 3.2’s documented 32 MiB npm requirement. **Fix:** distinguish deterministic evaluation from live acquisition, define replay inputs and stable retry identity, settle the attempt count, and specify adapter-specific limits. Preserve owner/import provenance for manually supplied cards.
>
> 6. **P114-C6 — High — The wrapper’s verbs do not enforce the claimed hard boundary.**\
>    `update-desk/docs/DESIGN.md:5261`\
>    Argument syntax does not constrain effects. `apt-get install --only-upgrade` and `apt-get -f install` can remove packages; `dpkg --configure -a` affects unrelated pending packages. A syntactically valid unit such as `reboot.target` can turn `service start` into a reboot. Neither apt nor npm arguments are bound to the clicked item. These are ordinary command semantics, separate from the acknowledged hostile-package limitation. **Fix:** define authenticated per-run scope, permitted package identities and service units, removal refusal, collateral-effect handling and trusted executable/configuration resolution.
>
> 7. **P114-C7 — High — Root backup/restore is an undefined privileged file-copy capability.**\
>    `update-desk/docs/DESIGN.md:5272`, `update-desk/docs/DESIGN.md:5312`\
>    Rejecting `/`, home roots and all of `/usr` still permits sensitive individual files, wrapper configuration and approval keys. The design does not explain how root authenticates the item’s path manifest, prevents symlink traversal, protects backup contents or distinguishes successive runs. A writable backup restored as root can become arbitrary privileged modification. **Fix:** define authenticated manifests, protected-path exclusions, descriptor-relative operations, root-owned immutable backup contents and per-run namespaces. Address confidentiality, ownership and modes explicitly.
>
> 8. **P114-C8 — High — Restore is promised without sufficient recovery material or an executable recovery path.**\
>    `update-desk/docs/DESIGN.md:5311`, `update-desk/docs/DESIGN.md:5330`\
>    An npm version specification or image digest is a reference, not retained bytes. Cached `.deb` files may be absent; dependencies and migrated application data may also need restoration. The wrapper has no specified package downgrade operation, and pip, Homebrew, self-update and script recovery are undefined. **Fix:** specify recovery contracts per method, verified artifact retention and data-consistency handling. Backup failure or insufficient recovery material must prevent mutation. Define protection for additional resources touched during fixes.
>
> 9. **P114-C9 — High — Dynamic commands are not mapped onto durable dispatch and resource exclusion.**\
>    `update-desk/docs/DESIGN.md:5283`, `update-desk/docs/DESIGN.md:5306`\
>    “Record before running” leaves undefined command identity, duplicate tool-call handling, launch-to-item binding, concurrent calls, cross-batch locking and resource discovery for arbitrary shell commands. Shell descendants can outlive SSH or the 15-minute timeout. Starting a fix or restore then could race the original mutation. Removal-pattern matching also cannot enforce the approval requirement for user-account shell commands. **Fix:** define durable command admission and idempotency, host/resource ownership, Stop and timeout transitions, and uncertainty precedence. Do not restore or release holds while execution may continue.
>
> 10. **P114-C10 — High — Approval tokens and waiting items lack a crash-safe lifecycle.**\
>     `update-desk/docs/DESIGN.md:5354`\
>     HMAC validation alone does not make execution single-use. The wrapper must durably consume the request before acting, atomically against concurrent calls. Canonical action encoding, item/run binding and integration with the desk’s dispatch ledger are unspecified. Decline or expiry can leave an already changed, unhealthy item merely “not done”; waiting-item locks and continuation after an approved reboot are also undefined. **Fix:** specify token serialization, durable consumption, replay/uncertainty behavior, resource retention and all approve/decline/expiry/reboot transitions.
>
> 11. **P114-C11 — Medium — Several additions are presented as owner decisions without support in the recorded requirements.**\
>     `update-desk/docs/DESIGN.md:5335`, `update-desk/docs/DESIGN.md:5354`, `update-desk/docs/DESIGN.md:5382`\
>     REQUIREMENTS records reboot/removal approvals, but DESIGN adds arbitrary root-command approvals. It also adds a same-host continuation exception after failed restore and treats proxy sessions as recent authentication for other sensitive operations. These may be sensible design choices, but they are not all recorded owner decisions. **Fix:** label them as designer additions and reconcile their effect on “single click” and “others continue.” Also resolve the discrepancy between every update row being selectable and monitor-only cards lacking wrapper support.
>
> 12. **P114-C12 — Medium — LAN discovery lacks protocol and total-work bounds.**\
>     `update-desk/docs/DESIGN.md:5219`\
>     A TCP connection and SSH banner do not provide a host-key fingerprint; SSH key exchange is required. The one-second connection timeout does not bound banner reads, key exchange or reverse DNS. Multiple networks and owner-added ports can also make the overall scan effectively unbounded. **Fix:** define unauthenticated SSH negotiation, per-phase deadlines, total address/port budgets, cancellation and handling of multiple host keys. Specify how attached networks larger than `/24` are handled and constrain neighbour-table results to the requested scan scope.
>
> 13. **P114-C13 — Medium — M8’s order consumes later tasks and retires interfaces prematurely.**\
>     `update-desk/docs/PLAN.md:2710`\
>     Tasks 25–26 require wrapper capability information introduced in Task 27. Task 25 retires `[update_plan]` while the existing executor remains until Task 31. Task 28 exposes approval requests before Task 29 supplies their lifecycle. None declares dependencies as the plan’s opening rules require. **Fix:** introduce shared schemas and capability contracts first, state explicit dependencies, and provide compatibility or disabled paths until consumers are complete. Give implementation of the click transaction and UI an explicit task.
>
> 14. **P114-C14 — Medium — Several named tests cannot establish their claimed boundary with the specified fixtures.**\
>     `update-desk/docs/PLAN.md:2747`, `update-desk/docs/PLAN.md:2767`\
>     Injecting a resolver does not by itself enable successful HTTPS redirect/body tests against loopback while enforcing public-address rejection. An HTTP listener cannot furnish an SSH host key. A web test does not exercise CLI bind refusal, and fake package-manager executables prove argv construction, not removal or root filesystem semantics. **Fix:** specify a test-only connector/TLS fixture, an SSH handshake fixture and process-level startup tests. Retain real-Pi protocol tests, but make executor-state tests independently runnable when Pi tests are skipped. Add concurrent token-consumption and timeout/quarantine tests.
>
> 15. **P114-C15 — High — Task 31’s migration and test-retention instructions are insufficient.**\
>     `update-desk/docs/PLAN.md:2849`\
>     Migration covers approved-but-unrun batches only, omitting running, interrupted, delegated and partially completed batches. Existing batches require a `plan_id`; snapshot columns are immutable. The Batches renderer imports the removed plan/snapshot types, and durable-dispatch tests construct rendered plans and exercise `ud_step_next`. “Remove retired tests; keep every 5.7 test” cannot be followed literally. **Fix:** specify versioned historical decoding, migration of every nonterminal state, preservation of quarantines/history and explicit Batches adaptation. Port invariant tests to the new path before removing their fixtures.
>
> 16. **P114-C16 — Medium — Task 32 is a scenario outline, not yet a repeatable automation contract.**\
>     `update-desk/docs/PLAN.md:2860`\
>     It lacks fixture sources/versions, expected discovery results, reset-controller interface, browser-runner contract, deadlines and failure-injection mechanics. Root-wrapper installation precedes the enrolment that generates it. Read-helper deployment is absent. The Pi fixture must be separated from the pinned Pi runtime driving updates. An arbitrary induced failure may be repaired by the model, so it cannot reliably require three failed fixes and restoration. **Fix:** define those contracts, independent before/after evidence and a repeatable unrecoverable test condition. Keep environment bindings and raw reports outside Git as proposed; document the narrow Task 32 exception to the plan’s global no-network/no-deployment rules.
>
> 17. **P114-C17 — Medium — Conflicting earlier passages remain unmarked.**\
>     `update-desk/docs/DESIGN.md:5101` promises local supersession markers, but the following remain. **Fix:** mark their precise superseded scope or rewrite the current contract; preserve historical implementation descriptions explicitly as history.
>
>     | File and lines | Unmarked conflict |
>     |---|---|
>     | `DESIGN.md:107` | Executor runs only frozen snapshot steps. |
>     | `DESIGN.md:168–206` | Registry-only executables; model-supplied paths rejected; suggestions cannot confer capability. |
>     | `DESIGN.md:339–340, 355–364` | Executing probes, artifact guarantees and local transport required for selectability. |
>     | `DESIGN.md:625–633` | Metadata evidence cannot authorize updates; Q1 remains unresolved. |
>     | `DESIGN.md:1825–1828, 1875–1886, 1976` | Resources and dispatch identity derive from frozen steps; exact target candidate required. |
>     | `DESIGN.md:2461–2468` | Old verification contract lacks the new mandatory health requirement. |
>     | `DESIGN.md:3856–3859` | Old tools/signatures remain the exclusive tool list. |
>     | `DESIGN.md:4135–4148` | Every written command is a proposal; supervision and Review remain the procedure. |
>     | `DESIGN.md:4603–4605, 4929–4941` | Approval requires recent authentication; Q6 still presented as unresolved. |
>     | `DESIGN.md:4947–4949` | Updates work without Pi or a configured model. |
>     | `DESIGN.md:4967, 4973, 4981` | Frozen-plan review and owner acceptance remain current UI requirements. |
>     | `DESIGN.md:5038, 5041, 5047, 5054` | Earlier decisions retain every-command approval and metadata-only exclusions. |
>     | `PLAN.md:21–24, 45–47, 86–95` | Frozen approvals, optional Pi, blanket inference/deployment prohibition and superseded milestone dependencies. |
>     | `README.md:18, 20, 22–23` | Owner-approved discovery/cards and every-command approval precede the note whose historical qualification explicitly covers “sections below.” |
>
> 18. **P114-C18 — Low — Token accounting and README wording need sharper limits.**\
>     `update-desk/docs/DESIGN.md:5410`, `update-desk/README.md:227`\
>     Settled-message usage does not necessarily include failed requests or interrupted responses. Discovery tokens also cannot be attributed per accepted card without an allocation rule, especially with rejected drafts. The README currently describes Task 30 accounting as implemented. **Fix:** define deduplication, incomplete-usage reporting and the per-card denominator; mark accounting as planned. Leaving baseline numbers absent until measured is appropriate.
>
> Plain HTTP without a page notice matches the owner’s decision. The selected model and public Ollama endpoint introduce no private environment material; API/model compatibility appropriately remains a real-test gate.
>
> **Privacy result:** no private hostnames, addresses, VM/hypervisor identifiers, personal account names, credentials or thread IDs found in the diff.
>
> **This review was read-only, with no network requests. No files were created or edited, and no commits were made.**

---

## Part 2 — Responses (Opus 5.5)

All 18 findings are accepted. DESIGN section 14 was rewritten, PLAN M8 was
rewritten with two new tasks, and the conflicting earlier passages were
marked. No owner decision was changed. The rules the owner did not state
are labelled *designer's addition* and listed in the new DESIGN 14.12, for
the owner to confirm.

| Finding | Response | Where |
|---|---|---|
| C1 Click snapshot | The form carries the card revision, observation ids and a click id. The click transaction compares them with the published ones and refuses a stale page with nothing written; the same click id returns the same batch. The snapshot holds the host key fingerprint, account and login key, card revision (so every machine section), observations, target and wrapper hash. Before an item starts, the desk checks key and account, re-reads the installed version (*already up to date*, *changed since the click*), and expires unstarted items after 6 hours. Commands stay dynamic. | DESIGN 14.1 items 3 to 6; PLAN Task 27b, Task 28 |
| C2 `program_version` | Removed. Cards may use `registry_version` (a probe-registry program, with its reviewed argv) at the fixed `PATH` or a path under an enrolled exploration root, with cleared environment, closed stdin, 10 s and 64 KiB. `file_version` needs an enrolled root; the card cannot add one. Parsers and their parameters are defined. The remaining execution is stated as an honest limit, citing 3.1. | DESIGN 14.2 step 2; 3.1 marker; PLAN Task 25 |
| C3 Reliability and health | Machine sections are typed (table in 14.2). New step 4 ties the upstream to the installed software (package identity, or a URL from deterministic evidence or the owner). Step 7 checks the method's identity on the host, that the health unit belongs to the item, the health port, the wrapper, and restore material. *Can be updated reliably* now means exactly those checks, listed on the row, and promises nothing about the run. Verification adds channel and pin, digest equality, typed health checks; an HTTP check follows no redirect and a 3xx fails. | DESIGN 14.2, 14.3, 14.5 step 4 |
| C4 SSRF | The fetch uses 7.8's transport: connection to the validated addresses only, IPv4-in-IPv6 judged as IPv4, no ambient proxy, no credentials in URLs. Each redirect hop is checked like the first, and credentials never cross origins. Scheduled fetches use the same policy. Health URLs have their own restricted policy: the enrolled host address only. | DESIGN 14.2 step 3, 14.5 step 4; PLAN Task 25 |
| C5 Reproducibility, retries, budgets | Acquisition and evaluation are separate; stored results hold the consumed evidence (versions, body hash, capped reader output) and checker and parser versions, so evaluation replays. Attempts: at most 3 checker runs per item per session, identified by host and `update` identity; the third failure ends them, matching the named test. Body caps are per adapter (npm keeps 32 MiB). Owner cards record `authored_by: owner`. | DESIGN 14.2; PLAN Task 25 |
| C6 Wrapper boundary | Every wrapper call is now a desk-signed, single-use request, so the account cannot call verbs itself; the desk signs only within the snapshot: the item's packages, its health unit (a `.service` unit checked to belong to the item), an npm version within the pin. `apt-upgrade` simulates first and stops on any planned removal, then runs with `--no-remove`; `apt-repair` uses `--no-remove`. Fixed executables with root-ownership checks along the path, a fixed environment. Collateral (dependency upgrades, `dpkg --configure -a` on pending packages) is disclosed and recorded. Pi reaches root only through a new `ud_root` tool. | DESIGN 14.4; PLAN Task 27 |
| C7 Backup as privileged copy | Backups use the run's signed manifest from the card revision; protected paths are refused (sudoers, shadow, `/etc/ssh` and `.ssh`, `/root`, the wrapper, its state and key); copies are descriptor-relative with no symlinks, and keep owner, mode, ACLs and xattrs; per-run root-owned 0700 directories with a SHA-256 manifest; the desk sees sizes and hashes only; restore checks the manifest and refuses symlinked parents. | DESIGN 14.5 *Backups*; PLAN Task 27 |
| C8 Restore material | Per-kind table: retained `.deb` files with hashes, a copy of the npm package directory, the venv, the keg, a backup image tag, the install root. A backup or restore-material failure ends the item *not started* with nothing changed. apt items whose old versions cannot be kept are not updatable, shown before the click (designer's addition). Data outside the listed paths is stated as not restored; `stop_unit` gives a consistent copy. | DESIGN 14.5 step 2, 14.2 step 7 |
| C9 Dispatch and exclusion | Resources come from the snapshot and are held in 5.2's claim table across batches. Each command gets a command id in the ledger before sending, with Pi's tool-call id; a repeated tool-call id is never rerun; one command at a time. Commands run detached in a new session with output files, so a dropped SSH loses nothing; timeout and Stop kill the group and check the session. Uncertainty takes precedence: no fix, no restore, no release. User-level removals are stated as undoable, not preventable. | DESIGN 14.5 *Resources*, *Commands*; PLAN Task 28 |
| C10 Approval lifecycle | Canonical JSON with an HMAC; the wrapper consumes the request with `O_CREAT|O_EXCL` and a sync before acting, so concurrent duplicates fail; `status` resolves a lost result; a request id is never resent. States with one compare-and-set each; set-aside items keep resources; decline or expiry continues to restore; reboot waits for other items, is recorded as expected, and resumes at verification. | DESIGN 14.4, 14.6; PLAN Task 29 |
| C11 Unsupported decisions | Labelled as designer's additions and listed in 14.12: root actions outside the verbs need approval; a failed restore skips the host; rows the desk cannot perform or restore have no Update control (Q1 concerned evidence kind, stated in 14.3); apt restore material; the proxy session as recent authentication. | DESIGN 14.3, 14.5, 14.6, 14.7, 14.12 |
| C12 LAN scan | Key exchange up to the host key, with no user name; deadlines per phase (connect, banner, key exchange, reverse DNS); at most 1024 probes and 5 minutes per scan; Stop; larger networks refused with a prompt to name a /24; out-of-scope neighbour entries dropped; one host key per address, confirmed again at enrolment. | DESIGN 14.3; PLAN Task 26 |
| C13 Task order | New Task 24b (shared contracts: sections, item identity, capability record, resources, snapshot schema) and Task 27b (the click and its UI). Every task declares what it consumes. The old path stays whole until Task 31, and the new control needs `--pi-updates` until then. `ud_request_approval` comes only with Task 29. | PLAN M8 |
| C14 Test fixtures | A test-only connector with a loopback TLS server and test authority, plus a real-connector refusal test; an `sshd` handshake fixture; a process-level startup test for the bind; executor tests through a scripted socket client, independent of Pi; tests for concurrent consumption, timeouts and uncertainty. Stubs are stated to prove argv only. | PLAN Tasks 24 to 29 |
| C15 Task 31 migration | Migration first, covering every nonterminal state (never dispatched: expired; dispatched, uncertain, claimed or delegated: needs decision), keeping holds and quarantine generations; old batches decoded by a versioned read-only legacy module and shown on Batches, with recovery actions; 5.7 invariants ported in Task 28 before old fixtures go. | PLAN Task 31, Task 28 |
| C16 Task 32 contract | Fixture and expectation files, the environment file's contents, reset and browser-runner contracts, deadlines, the order (enrol, then install the generated wrapper; read helper staged at enrolment), the fixture Pi separate from the runtime Pi, independent before and after readings, ledger matching, and a repeatable unrecoverable failure (`udpi-demo-fragile`, fixable only by a declined root approval). The exception to the global constraints is written into both places. | PLAN Task 32, *Global constraints* |
| C17 Unmarked passages | Every listed passage carries a marker or a resolution note: architecture, 3.1, 3.3, 3.7, 5.2, 5.4, 7.4, 7.7, 9.1, 9.5's Q6 conflict, 10, 11, section 13's earlier items, PLAN's goal, constraints and milestones, and the README (the note now precedes the table and names what it qualifies). | DESIGN, PLAN, README |
| C18 Tokens | Every provider request counted once, including failed and interrupted ones; *usage not reported* counted; per card means session tokens divided by accepted cards. The README now says the accounting is planned. | DESIGN 14.9; PLAN Task 30; README |

### Notes

- **One structural change.** Answering C6, C9 and C10 together, Pi no longer
  types `sudo` at all. Root actions go through the desk's `ud_root` tool,
  and every wrapper call, approved or not, is the same signed single-use
  request. Q2 gave Pi a shell as the item's account; root was never part of
  that shell.
- **Kept as honest limits:** a registry program at a card path is still
  execution; package scripts run as root; a deliberately detached process
  escapes the session check; data outside the backup paths is not restored.

### Verification

Documentation only. Every marker anchor and replaced passage was matched
exactly by script before writing. A search of the changed files found no
private host names, addresses, account names or thread ids.
