# GPT-6 Astra review P105: the `auxfiles/` design change

- **Review:** GPT-6 Astra, round P105 (2026-10-29), in its own worktree,
  of `git diff e4404d4..22b4102`. That is DESIGN 3.7.3's rule for apt's
  `lists/auxfiles/` links, found in VM stage A, and its code.
- **Verdict:** **changes required**: one Medium and two Low findings. The
  safeguards framed in P104 were otherwise judged to hold. No private
  detail was found. The reviewer did not build or run the tests. The
  owner choices Q1 to Q6, and the `partial/` question, were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P105)

> **CHANGES REQUIRED** — the exception is narrowly implemented, but one scan rule contradicts the new design.
>
> 1. **P105-C1 — Medium — `update-desk/crates/ud-adapters/src/apt.rs:419`.**\
>    A regular file named `auxfiles` falls through to `Kind::File => {}`. If it predates the stamp, it can pass the generation check and permit *No newer*. DESIGN 3.7.3 explicitly requires a real directory and says anything else **as** `auxfiles/` makes the scan incomplete. The test at `tests/apt.rs:1112` checks only a file newer than the stamp, so misses this discrepancy.\
>    **Fix:** reject a present `auxfiles` entry unless its kind is `Dir`. Add a test with a regular file created **before** the stamp, asserting an incomplete scan and *Can't verify*.
>
> 2. **P105-C2 — Low — `update-desk/crates/ud-adapters/tests/apt.rs:1034`.**\
>    The loop seeks both link and directory ctimes newer than the stamp, but the final assertion checks only the link. The tests also do not directly establish that auxfiles mutations between scans invalidate identity, or that its entries remain subject to the device check.\
>    **Fix:** assert the directory ctime explicitly; capture and compare the lists root’s ctime/mtime around link recreation; add focused identity-change and device-mismatch cases for auxfiles. Additional useful cases are a target containing `#include`, a changed target timestamp, and non-exact absolute spellings (`//`, `/./`, `/../`, and an `/etc/apt` prefix sibling).
>
> 3. **P105-C3 — Low — `update-desk/docs/DESIGN.md:1214`.**\
>    The following bullet still says the generation rule applies to “every entry listed,” contradicting the new exception.\
>    **Fix:** explicitly exclude the validated auxfiles directory and links.
>
> The substantive P104 safeguards otherwise hold on inspection:
>
> - `Readlink` uses descriptor-relative parent traversal without following symlinks. Target text is checked, not followed.
> - Prefix matching requires the separating `/`; `read_rel_ok` rejects alternative component spellings, and exact membership requires a listed regular settings file. Production roots are fixed.
> - Settings read failures, oversized files, enumeration caps, depth boundaries, and failed content searches prevent *No newer*. An unreadable `/etc/apt` records a problem before returning.
> - Auxfiles metadata remains in the before/after lists identity and device check. Listing and readlink are not atomic, but ordinary intervening replacement changes identity or produces a read failure; this does not introduce unrestricted target traversal.
> - Recreating links **inside an existing** `auxfiles` directory changes that directory and the links, not the lists root’s ctime/mtime. Creating or replacing `auxfiles` itself changes the lists root, which remains subject to the generation rule.
> - Accepted targets retain settings-time and `#include` coverage. Ordinary index writes remain subject to the stamp check. The positive test exercises this distinction, although it substitutes an old `settings_time` and therefore does not independently prove target-age coverage.
>
> I found no private material in the reviewed diff. I make no recommendation on Q1–Q6 or the `partial/` owner decision.
>
> This review was **read-only, with no network requests**. No files were created or edited; no builds or tests were run. The reported 1,166 passing tests, 13 ignored tests, clean clippy run, and VM result remain author claims.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P105-C1 | A regular file named `auxfiles` passed the scan and, made before the stamp, could allow *No newer* | Agreed. An `auxfiles` entry that is not a directory now makes the scan incomplete, whatever its type. The test now makes a regular file named `auxfiles` before the stamp and gets *Can't verify* naming it; a link named `auxfiles` is refused the same way. | Resolved |
| P105-C2 | Tests did not assert the directory's time, identity, device or settings coverage | Agreed. The positive test asserts `auxfiles/`'s change time too. `auxfiles_stays_in_identity_device_and_settings` covers four things. Recreating a link leaves the lists root's change and modification times unchanged. The same change between the scans changes the identity and reads as *changed during the check*. An `auxfiles/` entry on another device reads as different filesystems. The linked setting's `#include` and change time are seen by the settings scan. The refusal test adds `//`, `/./`, `/../` spellings and a sibling of `/etc/apt` sharing its prefix. | Resolved |
| P105-C3 | DESIGN still said the generation rule covered every entry | Agreed. The bullet now names the lists root and `partial/` and excepts the validated `auxfiles/` directory and its links. | Resolved |

**Mutation notes.** `ud-adapters` `apt.rs` (a non-directory
`auxfiles`); tests in `ud-adapters/tests/apt.rs`; DESIGN 3.7.3.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1167 Rust tests pass,
and 13 are ignored. `git diff --check` passes. The new
text was searched for private hostnames, addresses, paths, account names
and catalog identifiers, and none was found.
