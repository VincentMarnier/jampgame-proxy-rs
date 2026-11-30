# D-035 — Parallel TFFA ignores the server `fraglimit`/`timelimit`

Date: 2026-12-01. Status: accepted (user directive), landed. Amends D-032
(per-instance limits): its rule 2, "a new TFFA starts with the server's limits
at creation", and its "server `timelimit` stays the global map ceiling" are
replaced for parallel-TFFA mode. Evidence: the runtime report below,
`original/jedi-academy-sdk/codemp/game/g_main.c:2650-2680`
(`ScoreIsTied` short-circuits the pristine timelimit/fraglimit checks), the
`ScoreIsTied` detour and the D-032/D-033 limit paths in `tffa.rs`.

## Report

An operator runs `GT_TEAM` with `proxy_parallel_tffas_enable 1` and the server
started with `timelimit 1`. About one minute after the map starts, **every**
TFFA instance enters its intermission and the map restarts, even though each
match owns its own limits (D-032).

Two separate D-032 behaviours caused it:

1. the proxy still treated the server `timelimit` as the **global map
   ceiling** (`timelimit_expired` → `map_ends_at_timelimit` →
   `finish_map_keeping_matches` → `BeginIntermission`, then the map restart);
2. a new match (and main at `GAME_INIT`) was **seeded** from the server's
   `fraglimit`/`timelimit`, so instances also ended on their own after the
   same minute.

A map-rotation `timelimit`/`fraglimit` is a whole-server setting that does not
belong to any single match. While parallel TFFA is on, the operator directive
is to enforce the globals as `0`: they must neither restart the map nor give a
match a limit the operator did not set for it.

## Decision

While parallel TFFA is active (`GT_TEAM` + non-zero
`proxy_parallel_tffas_enable`, i.e. `tffa::enabled()`), the server-wide
`fraglimit` and `timelimit` are **ignored**:

- `timelimit_expired()` answers `false`, so the shared limit never ends the
  map, never forces an untied match into sudden death and never blocks
  `tffa_create` (`create_allowed`). Each match still ends on its **own** clock
  (`TffaMatch::time_limit`, D-032) or its own fraglimit.
- `server_limits()` returns `(0, 0)`, so a new match (`tffa_create`) and main
  at `GAME_INIT` start unlimited. A match's limits are set only through the
  D-032 surfaces: in-instance `rcon fraglimit`/`timelimit`, `callvote
  fraglimit`/`timelimit`, or `proxy_sv_teamSizeRules` (D-005.6).
- The cvars themselves are **not** rewritten. An admin's `timelimit`/
  `fraglimit` keep their value and keep governing the server whenever the
  feature is off (or the gametype is not `GT_TEAM`), including the pristine
  `CheckExitRules` path; nothing has to be restored on disable.

The two rules are pure helpers so they are unit-tested without an engine:
`global_timelimit_expired` (the pristine expression plus a `globals_apply`
gate) and `inherited_limits` (the seed rule plus a `parallel_tffa` gate).

At `GAME_INIT` the proxy logs one line when the feature is on and the server
globals are non-zero, so an operator can see why the map no longer rotates:
`parallel TFFA ignores the server fraglimit (N) / timelimit (N); each match
owns its limits`.

## Consequences

- A server configured for map rotation (`timelimit 15`, `fraglimit 30`) that
  turns parallel TFFA on no longer rotates and no longer gives matches a
  default limit. Map changes are explicit (`rcon map`/`nextmap`/`map_restart`
  from the console); match limits are per match.
- Main is a match too: with the feature on, main no longer ends (and reloads
  the map) at the server limit. It ends on its own configured limit like any
  other instance.
- `proxy_sv_teamSizeRules` still restores a match's creation defaults when its
  roster drops below every defined size; under parallel TFFA those defaults
  are now `0/0` instead of the server values.
- Turning the feature off returns to the pre-D-032 whole-server behaviour with
  the admin's untouched cvars: the pristine timelimit/fraglimit checks run
  again (the `ScoreIsTied` detour only forces "tied" while instancing is on).
- No ABI change: proxy state, cvar reads and the existing intermission paths
  only.

## Verification

Unit tests (`cargo test`, 604 passing):

- `parallel_tffa_does_not_inherit_the_server_limits` — `(30, 15)` and
  `(1, 1)` seed `(0, 0)` under the feature; the server values and the negative
  clamp are unchanged without it.
- `parallel_tffa_ignores_the_global_timelimit_ceiling` — a `timelimit 1` map
  one minute in is expired for the pristine rule and not expired under the
  feature; the boundary, `timelimit 0` and warmup cases are unchanged.
- `enabling_parallel_tffa_drops_mains_inherited_limits` — turning the feature
  on mid-map clears main's creation seed (and any queued end), so it does not
  time out like the server ceiling did.

Not runtime-verified. The experiment that closes it: a `GT_TEAM` server with
`timelimit 1`/`fraglimit 1`, `proxy_parallel_tffas_enable 1`, two played
matches and the log line above; wait past the global minute and confirm the
map and every instance keep running, then `rcon timelimit`/`fraglimit` inside
one match and confirm only that match ends.
