# 0022 — Content refresh for the v0.23 line

Date: 2026-11-30. Status: accepted. Extends 0002 (content from `main`), 0014
(concise feature overview) and 0021 (v0.22 refresh).

## Context

The site was last content-synced against `main` at `fe75a31` (`v0.22.0`,
ADR 0021). `main` has since moved to `4e031f9` (`v0.23.1` plus one commit),
adding:

- `cec409e` — the stock team-change notice stays inside the match it concerns
  (D-031).
- `58d13fb`, `ade1229` — each parallel TFFA match gets its own `fraglimit`,
  `timelimit`, clock, votes and local `map_restart`; team-size rules follow
  each match's own roster instead of one server-wide agreement (D-032,
  D-005.6).
- `58d13fb` — a match that reaches its limit enters its own stock intermission
  and restarts locally instead of moving its members to spectator (D-033).
- `4e031f9` — `tffa_join` and `tffa_list` are removed: a match is entered by
  following one of its players and typing `/team red|blue`, and
  `tffa_password <password>` registers a protected match's password (D-034).
- `9c59c5e` — `CS_PLAYERS` names stay raw bytes (D-006.18), a bugfix; the
  `/demos` listing now decodes legacy names as UTF-8 when valid and latin-1
  otherwise. Only the naming detail is site-visible, and it does not change
  the copy.
- Team lock now times each match's window from its own start, including
  matches created after the round began (D-004.7).

The README still lists the same 62 canonical proxy cvars (no cvar was added or
removed); only descriptions changed.

`4e031f9` is one commit past `v0.23.1`. The site follows `main`'s README, so
the spectate-only join is documented even though it is not in the latest
release artifact yet; `main` is the content source of truth (ADR 0002).

## Decision

- Cvars: keep the 62 rows. Update `proxy_sv_lockTeamsAfterXSecs` (per-match
  window from its own start), `proxy_sv_teamSizeRules` (per-match roster, no
  global write) and `proxy_parallel_tffas_enable` (per-match limits and clock,
  spectate-only entry).
- Player commands: remove `tffa_join <id> [password]`, `tffa_join 0` and
  `tffa_list`; add `tffa_password <password>`. Keep `tffa_create [password]`.
- TFFA section: rewrite the lede, lifecycle step 2 (follow then
  `/team red|blue`), step 3 (per-match rules) and step 4 (own intermission and
  local restart). Add an **Own rules per match** hook card for the seeded
  limits, clock, in-match rcon/votes and local restart. Rewrite the bullets for
  spectate-only entry, password registration, per-match limits/votes, the
  intermission, sudden death and the global map ceiling, and the per-match
  team lock and size rules. Keep the isolation, chat, scoreboard and spawn
  bullets; add the instance-local team-change notice.
- Feature highlights: update **Team control** for the per-match lock window and
  roster rules; add the per-match timer/limits to **Server-side demos**.
- Demos: note in `Publish` that a TFFA stream carries the match's timer and
  limits, and add a bullet that a per-match intermission is recorded inline
  while the 3-second tail belongs to a real map end.
- Do **not** touch the hero stat row (frozen by ADR 0015). Do not document the
  dropped C++ cvars or the removed aliases/commands.

## Consequences

- `app/page.jsx` remains the single source of page copy; this ADR is the
  current content snapshot (0002/0007–0021 stay historical).
- The site shows no version number in its own copy, so nothing has to be
  renamed when `v0.24` appears.
- Next refresh: `git show origin/main:README.md`, diff `docs/decisions/` on
  `main` since `4e031f9`, update the cvar count if it changes, and re-check
  that the dropped C++ cvars and the removed aliases/commands stay absent.
