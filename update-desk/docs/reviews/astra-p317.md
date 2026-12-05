# GPT-6 Astra review P317: Stage 1 Batch 1, a tracked apt row (changes required)

- **Review:** GPT-6 Astra, round P317 (2026-11-16), in its own checkout,
  of `git show 560a88e` (PLAN Task 33 Batch 1), written by Opus 5.5
  through a helper session. Code read only. The reported checks and the
  VM evidence for A1, A3, A6 and A15 were read but not rerun.
- **Verdict:** **changes required**, including for this non-deployable
  intermediate build. There are six findings:
  - **High:** C1, newly upgradable card packages bypass origin
    enforcement;
  - **High:** C2, apt's effective crypto policy is not established;
  - **High:** C3, Release validity uses a stale clock;
  - **Medium:** C4, the authenticated Release digest is not recorded;
  - **High:** C5, the card's service restart is missing;
  - **Medium:** C6, the sampling margin weakens container stability
    observation.

  Three of the four fixes found on the VM are sound. The fourth is C6.
  The batch's four stated limits are not findings.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P317)

> **P317 verdict: CHANGES REQUIRED** for `560a88e`, including as a non-deployable intermediate build. Six correctness or safety findings remain.
>
> 1. **P317-C1 — High — Newly upgradable card packages bypass origin enforcement.**
>
>    **Locations:** `update-desk/crates/ud-root-proto/src/origin.rs:376`; `update-desk/crates/ud-root/src/step.rs:523`.
>
>    `compare` checks only the frozen entries; it ignores additional current origins. The in-call resolver likewise selects only packages already present in the frozen list.
>
>    **Failure scenario:** a card names packages A and B. At the click, only A needs upgrading, so only A’s origin is frozen. Refresh exposes a new B version from a separate `trusted=yes` source. The subsequent plan reports B’s unresolved origin, but comparison ignores it. The signed upgrade includes B in its effect set, while the wrapper checks only A’s origin and stanza digest.
>
>    **Direction:** require complete origin coverage for every explicitly requested package being installed. Reject newly appearing top-level candidates under this batch’s frozen-candidate rule. Enforce coverage independently inside the wrapper; retain the separate dependency policy.
>
> 2. **P317-C2 — High — The verifier does not establish apt’s effective crypto policy.**
>
>    **Locations:** `update-desk/crates/ud-root/src/origin.rs:581`; `update-desk/crates/ud-root/src/origin.rs:978`.
>
>    The resolver rejects one system-policy location, then unconditionally uses the distribution’s default policy. Apt also supports generic Sequoia policy and crypto-config profile locations, which this check does not resolve or reject. There is also no apt-version gate establishing that the hard-coded verifier rules apply.
>
>    **Failure scenario:** after refresh, an administrator activates a stricter generic Sequoia policy that rejects the Release’s signing algorithm. In-call revalidation still uses the weaker distribution default and accepts the cached Release and package. The promised current source-policy check has not occurred.
>
>    **Direction:** implement the supported apt version’s complete policy-selection rules, or classify every unmatched policy/version configuration as unresolved. Match its `--policy-as-of` behavior explicitly.
>
> 3. **P317-C3 — High — Release validity uses a stale clock snapshot.**
>
>    **Locations:** `update-desk/crates/ud-root/src/origin.rs:566`; `update-desk/crates/ud-root/src/origin.rs:796`.
>
>    One timestamp is captured before configuration reads, index enumeration, candidate mapping and signature verification, then reused for every candidate’s validity check.
>
>    **Failure scenario:** the signed upgrade begins resolving shortly before `Valid-Until`. Metadata reads and `sqv`, or earlier candidates, cross that deadline. The resolver nevertheless declares the Release valid using its earlier timestamp, and installation proceeds with expired metadata.
>
>    **Direction:** evaluate validity against the clock when establishment completes, and recheck the accepted origins’ expiry bounds immediately before entering the package-changing stage.
>
> 4. **P317-C4 — Medium — The authenticated Release digest is never recorded.**
>
>    **Locations:** `update-desk/crates/ud-root-proto/src/origin.rs:160`; `update-desk/crates/ud-root-proto/src/origin.rs:369`; `update-desk/crates/ud-root/src/origin.rs:804`.
>
>    `AptOrigin` stores Release dates but no authenticated payload digest. Renewal detection compares dates only.
>
>    **Failure scenario:** a repository republishes a Release with unchanged dates, candidate Packages content and signer set, but changed other content. This can qualify as an equivalent renewal, yet the run records no renewal and cannot identify which authenticated Release was checked.
>
>    **Direction:** store the authenticated payload SHA-256 in the frozen and revalidated records. Allow its change only through the defined renewal exception, and record digest-only renewals too.
>
> 5. **P317-C5 — High — The deterministic apt sequence omits the required service restart.**
>
>    **Location:** `update-desk/crates/ud-exec/src/driver.rs:366`.
>
>    After successful `apt-upgrade`, the driver returns directly. It never performs §15.2.1’s `service restart` when the card names a unit.
>
>    **Failure scenario:** a package replaces its executable without restarting the running service. Dpkg reports the target version while the old process remains active and answers health requests. The desk reports success without starting or checking the new executable. The VM fixtures’ restarting `postinst` scripts conceal this case.
>
>    **Direction:** perform the card-bound restart through the existing signed, ledger-controlled service verb before verification, preserving failure, Stop and uncertainty handling.
>
> 6. **P317-C6 — Medium — The sampling margin weakens the existing container stability guarantee.**
>
>    **Location:** `update-desk/crates/ud-exec/src/run.rs:2472`.
>
>    The new margin changes the shared verifier’s `last` condition, including continuous container observation.
>
>    **Failure scenario:** with quick reads and ten-second polling, a healthy container watch can finish around 80–90 seconds. A restart at 100 seconds is no longer observed, despite the existing two-minute stability contract. Separately, checking before sleep does not guarantee the next sample starts outside the final 30 seconds if wake-up is delayed.
>
>    **Direction:** preserve the container observation duration separately from read-admission margins. Check the actual clock immediately before admitting another sample.
>
> The first three VM-found fixes appear sound on inspection: deadline truncation only shortens authority; explicit configuration retains the frontend lock, database comparison and trigger safeguards; and restore-cache acceptance retains root ownership and SHA-256 checks. The fourth needs C6 addressed.
>
> The four accepted batch limits are not findings. I read the reported checks and A1/A3/A6/A15 evidence; I did not rerun them. No edits, commits, builds, tests, privileged operations or network operations were performed.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16. The coordinator's rulings on the six findings are
applied in one fixes commit on top of `e1c9c6e`; Batch 2 waits.

- **P317-C1 (High): coverage.** Every card package the effect set installs
  (a top-level package with a candidate) must have a frozen origin.
  `ud_root_proto::origin::covered` is checked in three places:
  - in the pre-start revalidation;
  - in the desk's driver after the plan;
  - in the wrapper itself, inside the signed `apt-upgrade` call,
    before it resolves any origin. There a missing origin is refused
    `origin_changed`, naming the package.

  The wrapper now resolves the origins of all those packages, not only the
  frozen ones. A card package that became upgradable after the click ends
  the item *changed since the click*, and nothing runs. The dependency
  policy is unchanged. Tests:
  - `a_newly_upgradable_card_package_is_not_covered` (the A/B case, in
    the protocol);
  - `a_card_package_upgradable_after_the_click_is_not_run` (at
    pre-start);
  - `a_card_package_upgradable_after_the_refresh_is_not_upgraded` (at
    the driver's own plan; the upgrade is never sent);
  - `apt_upgrade_refuses_a_requested_package_without_a_frozen_origin`
    (the wrapper, in its namespace: `origin_changed` naming the uncovered
    package, and dpkg never runs).
- **P317-C2 (High): apt's crypto policy.** The supported verifier is
  apt 3.0.x as on Debian 13. Anything else leaves the origin unresolved
  (`verifier_unavailable`). The rule, for the DESIGN note:
  - **Version:** `apt-get --version`'s first line starts `apt 3.0.`.
  - **Policy file:** apt 3.0 takes the first of these that exists:
    - `/etc/crypto-policies/back-ends/apt-sequoia.config`
    - `/etc/crypto-policies/back-ends/sequoia.config`
    - `/var/lib/crypto-config/profiles/current/apt-sequoia.config`
    - `/var/lib/crypto-config/profiles/current/sequoia.config`
    - `/usr/share/apt/default-sequoia.config`

    Only the last, the distribution's default, is supported. While any of
    the first four exists, the origin is unresolved. The default must
    also be a root-owned file no one else can write.
  - **`SEQUOIA_CRYPTO_POLICY`:** apt 3.0 keeps an inherited one. The
    wrapper's step runs under `env -i` in its unit, and every program it
    starts gets a cleared environment (`env_clear` in
    `ud_root::systemd::command`) plus fixed variables only. So none is
    ever present where the desk's apt runs. The wrapper's own `sqv` gets
    `SEQUOIA_CRYPTO_POLICY` set explicitly to the default file above.
  - **`--policy-as-of`:** apt passes the date of the moment it verifies:
    the local date's year plus one, with the same month and day,
    unpadded. This is what apt 3.0.4 passed on the test VM's probe at
    five dates: `2027-11-16`, `2028-3-1`, `2028-2-28`, `2027-12-31`, and
    `2029-2-29` on 29 February, a date that does not exist, passed as it
    is. The wrapper computes it just before its own `sqv` and passes it in
    that form.
  - **Time zone:** the probe ran in UTC only, so the rule is matched only
    there. If `/etc/localtime` exists and is not a link naming UTC (or
    its aliases), the origin is unresolved. **This is a new limit:** a
    host kept on local time reads as unresolved until a non-UTC probe
    settles how apt takes the date. That probe can run in Batch 2's VM
    session.

  Tests: `an_unmatched_apt_policy_is_unresolved` (another version, each
  overriding file, a non-UTC zone), and the five dates in the date test.
- **P317-C3 (High): the clock.**
  - **Per candidate:** the time for each candidate's validity is read
    when its establishment completes, after its `sqv`, the hash chain
    and the stanza. The origin
    records when its Release expires: the earlier of `Valid-Until` and
    `Date` plus `Max-ValidTime`, in a new `release.expires` field.
  - **Before the package step:** inside the signed call, immediately
    before the package-changing stage, the wrapper re-checks every
    accepted origin's expiry on a fresh clock read. An expired one is
    refused `origin_changed` (`expired_at`).

  Tests: `validity_uses_the_clock_when_establishment_completes` (a fake
  clock that moves on every read), and `expiry_is_checked_against_the_time_given`.
- **P317-C4 (Medium): the Release digest.** `release.sha256`, the SHA-256
  of the payload `sqv` authenticated, is now a required field in every
  origin record:
  - the frozen side table;
  - the pre-start step record;
  - the wrapper's revalidated `origins`: the plan's and the upgrade's
    replies, kept in the ledger.

  The digest is not part of equivalence. A change is allowed only as a
  renewal (`renewed` compares the whole Release record, digest included,
  and needs everything frozen unchanged), and it is recorded as one:
  - at pre-start, in the origin step (`renewed`);
  - after the upgrade, in the desk's step report. This now holds even
    when the restart then fails.

  Digest-only renewals are included (test
  `a_digest_only_change_is_a_renewal`).
- **P317-C5 (High): the restart.** After a successful `apt-upgrade`, if
  the card names a unit and the item runs as root, the desk's driver
  restarts the unit before verification. It does so through the signed
  `service restart` verb, under the ledger, like any other step:
  - a failed restart fails the update, which goes to the restore;
  - a Stop ends the item *stopped after the change*, with the lock
    quarantined and nothing more verified or restored;
  - an uncertain end counts as a possible change, by the same rule as
    the upgrade (`may_have_changed`: the restart is not a read-only
    verb).

  Tests:
  - `desk_driver_apt_sequence` now expects the restart;
  - `a_failed_restart_fails_the_update`;
  - `stop_during_the_restart_is_stopped_after_change`.

  The uncertain end has no test of its own.

  The VM fixture changed in `tests/vm/make-repo.sh`:
  - each demo service writes the version it started from to
    `/run/<package>.version`;
  - the `postinst` starts the service only on a first install, so an
    upgrade does not restart it.

  `tests/vm/package-state.sh` prints the started version. On the VM:
  - **A1:** `udpi-demo-a.service` went from active `1.0-1` to active
    `1.1-1`. Only the desk's restart could start the new version.
  - **A6:** `udpi-demo-b.service` showed the same, from `1.0-1` to
    `1.1-1`. For `udpi-demo-a` (1.2-1, whose service fails at start),
    the restart started the failing unit and the desk's verification
    found it failed. The restore put back 1.1-1, and its verification
    passed with the unit active again. The unit's journal shows that
    start after the restore. The `postinst` no longer starts the unit on
    a downgrade; the desk's restore stops the health unit before it
    restores and starts it afterwards (`restore-stop` and
    `restore-start`, signed `service` verbs).
- **P317-C6 (Medium): the sampling margin.** The verify loop's `last`
  condition is back to `now + poll >= end`, so a container watch keeps
  its two-minute observation.
  - **Where the margin applies:** the 30-second margin now governs only
    admitting a read sample. It covers every sample after the first that
    reads the host's state without a container watch.
  - **When it is checked:** against the real clock, read immediately
    before the sample is admitted (after the poll's sleep).
  - **If it is too late:** a sample too near the window's end is not
    admitted, and the previous sample's findings stand.

**Checks**, on the fixes, through the build wrapper with the same flags
as before:
- `fmt --check`, `clippy -D warnings` and the full workspace tests (both
  skip variables) all exited 0;
- 4 `SKIPPED` lines;
- totals: 160 results, 2685 passed, 0 failed, 24 ignored;
- the release check: the ignored `release_check` test of `ud-root`
  (the script's checks) passed.

Test fixtures gained the digest field. The namespace stub's `apt-get`
gained a `--version` mode, so the version query does not read as a
package step.

**The test VM**, rolled back to its base snapshot first and again at the end,
with freshly built release binaries (static `ud-root` and `ud-xfer`;
the desk needs glibc 2.39 at most):
- **A1 and A3:** only the clicked package changed outside the desk, and
  its unit runs the new version;
- **A6:** as above;
- **A15:** the incident record was saved before the restore, partial,
  with the journal part failed (`insecure_path`) and the host part not
  attempted.

In A1, no Pi process ran and the desk's log shows no provider request.
In every case, the assistant was not configured.
