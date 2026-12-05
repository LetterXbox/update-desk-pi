# GPT-6 Astra implementation review M1-A7: findings and responses

- **Review:** GPT-6 Astra, round M1-A7 (2026-10-23), verifying the answers
  to M1-A6 ([astra-impl-m1a6.md](astra-impl-m1a6.md)).
- **Reviewed:** `c9bec6b..5e34188`. The reviewer reported a clean checkout
  with HEAD unchanged at `5e34188`.
- **Verdict:** changes required. Only I3′ remains: target validation
  accepted structurally invalid URIs.
- **Responses:** Opus 5.5, in the same commit as this file.

Part 1 reproduces the review text unchanged, except for one edit: an
absolute local link is replaced by the repository-relative path
`update-desk/crates/ud-adapters/src/upstream/mod.rs:120`.

---

## Part 1 — Review text (M1-A7)

> **Verdict: Changes required. M1-A (Tasks 1–4) is not accepted. Only I3′ remains.**
>
> **I3′ — partially resolved.** All four M1-A6 malformed-target reproductions now fail with `pagination_unparsed`. The raw `0xff` header reproduction now fails with `invalid_header`, returning no releases. Refusing extension relations remains accepted.
>
> **Remaining Important finding: target validation still accepts structurally invalid URIs.**
>
> At `update-desk/crates/ud-adapters/src/upstream/mod.rs:120`, the character whitelist permits reserved characters regardless of their position. The URL parsing and round-trip check at line 126 does not close that gap.
>
> These malformed targets are accepted:
>
> ```text
> <https://registry.invalid/[page2]>; rel="last"
> <https://registry.invalid/page2#frag#extra>; rel="last"
> <https://registry.invalid/?page=[2]>; rel="last"
> ```
>
> Raw brackets are invalid in RFC 3986 path/query components; a fragment cannot contain another raw `#`. All three survive the current validator.
>
> **Failure scenario:** with installed/page-one version `3.4.1` and fixture page two containing `3.9.0`, each header publishes one release as `Fetched`, without an error, and displays **No newer in channel**. I reproduced all three through fetch, publication and status derivation, and separately through real loopback HTTP.
>
> **Minimal fix:** validate characters within their URI components, or enforce a genuinely stricter subset—for example, reject fragments and raw brackets outside a validated IPv6 authority. Keep validating every target regardless of relation. Add regressions requiring `pagination_unparsed`, no published releases and **Can’t verify** for these cases.
>
> **Dropping undecodable non-interpreted headers — accepted for current consumers.** No downstream consumer depends on the dropped values. HTTP framing and redirects are handled before this conversion. Interpreted-header decoding failures fail closed, including repeated `Link` fields. Future header consumers must extend this policy.
>
> **Scope confirmed:** `c9bec6b..5e34188` changes exactly four files: `fetch.rs`, `upstream/mod.rs`, upstream tests and `astra-impl-m1a6.md`.
>
> **Checks performed:**
>
> - Workspace: **167 passed, 0 failed, 1 ignored helper**.
> - Adapted prior scratch suite plus new probes: **30 passed**. Two tests deliberately confirm the remaining defect.
> - Prior malformed matrix: **22/22 rejected**; valid matrix: **7 accepted, 3 extension forms intentionally refused**.
> - Raw HTTP probes covered decoding, duplicate headers, malformed framing, header/body combinations and the three new target cases.
> - Clippy with `-D warnings` and formatting check passed.
>
> **Limits:** Read-only review; all new scratch and build output stayed under `$SCRATCH/udpi-astra-m1a7/`. I read nothing under `~/.codex`, `~/.pi`, `~/.ssh` or `~/.dsh`, and no credential, cookie or key material. No external network request, real SSH connection, inference, deployment, upgrade, migration or push occurred. Omitted `Link` headers were excluded. Owner-route provenance and recent authentication remain deferred to Tasks 6–7.
>
> **Final repository state:** `main`, HEAD `5e34188eb41880d3802b09a8a7b3b001eb512ef6`. `git status --porcelain=v1`, working-tree diff and staged diff were empty.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| I3′ | Character whitelist allows reserved characters in invalid positions | `valid_target` now validates a strict component grammar, `http(s)://host[:port]/path[?query]`:<ul><li>the host is lower-case DNS labels, IPv4, or bracketed IPv6 parsed by `std::net`;</li><li>the port is 1–65535 and not empty when a colon is present;</li><li>the path may contain only `pchar`, `/` and `%HH`;</li><li>the query may contain only `pchar`, `/`, `?` and `%HH`.</li></ul>Any `#` (fragment), userinfo, or raw bracket outside the IPv6 host is refused. The `url` round-trip check is kept as an additional condition. Every target is checked, whatever its relation. | `link_targets_follow_component_grammar`: the reviewer's three targets plus a single fragment, userinfo, port 99999, an empty port, an unclosed IPv6 host, an invalid IPv6 host, a leading-hyphen label, query plus fragment, and an empty label are all refused; four valid forms are accepted (GitHub style, IPv4 with port and sub-delimiters, IPv6 with port, escapes and `:@` in the path). `bracketed_path_target_fails_fetch`: a loopback fetch gives `fetch_failed` / `pagination_unparsed` with no releases. The status effect (*Can't verify*) of `pagination_unparsed` is covered by `malformed_relation_fails_fetch_and_status`. | Resolved |
| — | Dropping undecodable non-interpreted headers | Accepted by the reviewer. Noted: a future consumer of a response header must add it to `INTERPRETED_HEADERS`. | — | Accepted |

**State after the response:** 169 workspace tests pass (one ignored helper),
and clippy and fmt are clean.
