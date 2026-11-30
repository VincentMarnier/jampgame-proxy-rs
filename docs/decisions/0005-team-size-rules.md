# D-005 — Per-team-size game rules (`proxy_sv_teamSizeRules`)

> **D-032/D-033 note (2026-11-30).** In parallel-TFFA mode this feature no
> longer writes the **global** `timelimit`/`fraglimit` cvars: each active match
> follows the rule selected from **its own** roster and the values live in the
> match (`TffaMatch::time_limit`/`frag_limit`), so different instances can play
> different limits. See D-005.6.
>
> **D-035 note (2026-12-01).** The global map `timelimit` is no longer a ceiling
> in parallel-TFFA mode and no longer seeds a new match: the globals are
> ignored entirely (D-035), so a match starts `0/0` and dropping below every
> defined size restores `0/0`.

Date: 2026-09-11. Status: accepted (user directive). Evidence: SDK
`g_main.c:316-321` (cvar registration of `fraglimit`/`timelimit`/
`capturelimit`), `g_main.c:2801-2895` (win conditions), `g_main.c:3566-3715`
(`G_RunFrame` → `G_UpdateCvars`), engine `qcommon/cvar.cpp:921-950`
(`Cvar_Update` copies the string), `server/sv_game.cpp:541-549` (`G_CVAR_SET`);
`crate::teamlock::on_run_frame` (round-start snapshot).

## Context

The team-lock feature (D-004) defines the shape of a round at the reconnect
burst that follows a map load/map_restart. Operators want the limits of a match
to follow that shape: a `2 vs 2` may want a short `timelimit` and a low
`fraglimit`, a `5 vs 5` something else. No such feature exists in the original
proxy.

The engine lets a game-module trap set any cvar (`G_CVAR_SET` = 7,
`Cvar_Set`). The game registers `fraglimit`/`timelimit`/`capturelimit` as its
own cvars (`g_main.c` cvar table) and refreshes them every frame through
`G_UpdateCvars` at the end of `G_RunFrame`, so a value written from the game's
`GAME_RUN_FRAME` entry is visible to the game's own win-condition checks
(`g_main.c:2815`, `:2878`) on the following frames.

## Decisions

### D-005.1 — Single string cvar, applied at round start

One cvar, `proxy_sv_teamSizeRules`, holds every rule:

```text
set proxy_sv_teamSizeRules "2:20:30:5,3:15:40:0"
```

Rules are separated by spaces/commas/semicolons; each is
`size:timelimit:fraglimit:capturelimit`. This keeps the cvar table small
(one entry) instead of ~45 per-size cvars. The value is read from the proxy's
`vmCvar_t` mirror after the usual per-frame `trap_Cvar_Update`.

### D-005.2 — Reconcile every frame, independent of the lock boolean

The rules run on every `GAME_RUN_FRAME` (`rules::on_run_frame`, called from the
proxy's `vmMain` dispatch next to `teamlock::on_run_frame`). They are **not**
gated on `proxy_sv_lockTeamsAfterXSecs`: the roster is recomputed each frame and the
effective rule follows it, so a match that becomes `2 vs 2` mid-game adopts the
`2 vs 2` limits. The feature remains gated on the master `proxy_sv_enable`
switch (the whole handler only runs while the proxy is enabled).

To keep this cheap and quiet, the proxy remembers the rule it last wrote
(`ProxyState::last_team_rule`) and only issues `trap_Cvar_Set` when the effective
decision changes (a different rule, or a restore). An uneven roster keeps the
previous state, so it does not flap between the two teams' sizes. The state is
fresh on each map load/`map_restart` (the native game DLL is unloaded and
reloaded), so a new round always applies its rule once.

### D-005.3 — Nearest smaller size, no clamp, restore below the smallest

`select(rules, N)` picks the defined size nearest to and not above `N`
(5 → 4 → 3 → …; a `5 vs 5` rule never applies to a `4 vs 4`). When `N` is below
every defined size (1 vs 1 with rules starting at 2), no rule matches and the
proxy restores the `timelimit`/`fraglimit`/`capturelimit` values that were in
effect before it first overrode them.

The base values are captured once per round, lazily, immediately before the
first rule is applied (`capture_base_limits`), and written back when the roster
drops below the smallest rule (`restore_base_limits`). If the proxy never
applied a rule, there is nothing to restore and the limits are left untouched.
Because game cvars persist across maps (they are not reset on a map load), the
override is also undone on `GAME_SHUTDOWN` (`restore_on_shutdown`), so a rule
value cannot leak into the next map. Within a rule, an empty or `-` field is
left untouched; the rule is taken as a whole (no per-field fallback to a smaller
size).

Only even rosters of at least one per team (`red == blue >= 1`) are considered.
The one-per-team floor keeps the all-spectator/FFA case (`0 vs 0`) from applying
or restoring team-size limits while still honoring an explicit `1:...` rule.
Uneven rosters keep the previously applied rule (no flapping).

### D-005.4 — Set only the fields the matched rule defines

For each of `timelimit`, `fraglimit`, `capturelimit` the proxy issues
`trap_Cvar_Set` only when the matched rule defines it. All three are written
regardless of gametype; the game itself decides which limit applies (`fraglimit`
for `< GT_SIEGE`, `capturelimit` for `>= GT_CTF`).

### D-005.5 — Parallel TFFA: one rule when every populated match agrees

*Status: superseded by D-005.6 (the shared-cvar limitation it works around no
longer applies). Kept as the record of the pre-D-032 decision.*

While `proxy_parallel_tffas_enable` runs parallel matches on the same GT_TEAM
map, the three limits are still one set of server-wide cvars, so only one rule
can be in effect. The roster the rules read is therefore the per-match playing-client
census (`tffa::match_team_counts`: connected clients on RED/BLUE grouped by
`client_match`), not the sum of all matches:

- a match with no playing clients is ignored — an empty main while the players
  are in a created 2 vs 2, or a match left spectating only;
- every populated match must be `N vs N` for the same `N`; then the rule for
  `N` applies, with the same downward fallback and restore-below-smallest as
  D-005.3. Two 2 vs 2 matches therefore read as 2 vs 2, not as the 4 vs 4 sum
  the whole-server census would produce;
- a populated match that is itself uneven, or populated matches of different
  sizes, keep the previously applied rule (`Action::None`), the same no-flap
  rule as an uneven whole-server roster. When nothing has been applied yet they
  leave the pristine limits untouched.

`proxy_sv_lockTeamsAfterXSecs` works per instance while TFFA is on (D-004.6);
the size rules run independently, because they can now derive a meaningful size
from the instances.
`decide` (whole-server) is unchanged for TFFA-off; `decide_matches` is the
parallel-mode decision and is unit-tested without the engine.

### D-005.6 — Parallel TFFA: rule per match (revision, 2026-11-30)

*Status: accepted (user directive). Applies to parallel-TFFA mode only;
whole-server mode (instancing off, or a gametype that is not `GT_TEAM`) keeps
D-005.1–D-005.4 exactly as they were.*

D-032 made `timelimit`/`fraglimit` per match. The rules follow: every active
match is reconciled against **its own** playing-client roster
(`tffa::match_team_counts`), not against a server-wide agreement:

- a match with no playing clients (`0 vs 0`, an empty main, or a match left
  spectating only) is skipped;
- an uneven populated match keeps whatever rule (or in-match `rcon`/`callvote`
  choice) is already in force, like the uneven whole-server roster;
- a populated `N vs N` match selects the rule for `N` with the same downward
  fallback as D-005.3 and writes it to `TffaMatch::time_limit`/`frag_limit`;
- dropping below every defined size restores that match's **creation**
  defaults (`base_time_limit`/`base_frag_limit`, `0/0` under parallel TFFA,
  D-035), not a per-server captured base;
- `capturelimit` is not applied in TFFA mode (`GT_TEAM` has no capture limit).

The last rule applied to a match is remembered in `TffaMatch::team_rule`; the
reconciler only writes when that rule changes, so the per-frame roster wobble
does not overwrite an in-match `rcon timelimit`/`fraglimit` or a passed
`callvote` while the size stays the same. After a change,
`tffa::on_rule_limits_changed(id, size)` tells that match's players and
watchers what the new limits are (`^3TFFA N: size rules updated (N vs N) -
timelimit X, fraglimit Y.`, or `size rules cleared` when no rule applies) and
re-pushes the per-viewer timer/limits (`CS_LEVEL_START_TIME`,
`CS_SERVERINFO`). The line uses the same "unlimited" wording as the in-match
`rcon timelimit`/`fraglimit` reply.

Nothing global is written in TFFA mode: the administrator's own
`timelimit`/`fraglimit` cvars stay untouched (and ignored while the feature is
on, D-035), and a rule can no longer end the whole map. New matches start
`0/0` and the per-match reconciler follows each roster from the next frame.
Main is a match like any other and follows its own roster.

**Runtime observation (ad-hoc, 2026-11-30).** Six synthetic clients with
`proxy_sv_teamSizeRules "1:5:50:0,2:9:90:0"`: main at 1 vs 1 and a created
match at 1 vs 1 both read `tl 5m, fl 50` through their own in-match `rcon`
query; after the created match reached 2 vs 2 it read `tl 9m, fl 90` while main
stayed `5m/50`. The map's global limits remained `0/0`, so nothing global was
written. Main received `^3TFFA 0: size rules updated (1 vs 1) - timelimit
5, fraglimit 50.^7`, and the created match received the same line for its own
1 vs 1 and then `^3TFFA 1: size rules updated (2 vs 2) - timelimit 9, fraglimit
90.^7`; the server log showed exactly those three rule changes, no repeats. (The
query prints `matches[slot].time_limit/frag_limit`; the `decide_match` unit
test covers the same rule table, and `rule_change_message` its wording.)

## Consequences

- New proxy cvar `proxy_sv_teamSizeRules` (default empty, so the feature is a
  no-op until configured) and a new `G_CVAR_SET` trap helper (`syscall::cvar_set`).
- Parsing/selection/decision live in `rust/src/rules.rs` and are unit-tested
  without the engine (`parse`, `select`, `decide`); `on_run_frame` is the only
  engine-touching path and reads the cvar/state under short locks before issuing
  the trap calls lock-free.
- The proxy captures the server limits before its first override
  (`ProxyState::base_limits`) and restores them when the roster drops below every
  rule, so it does not leave a stale rule value in place. A value it set stays
  until the roster resolves to a different rule, a restore, or an admin change.
- In parallel TFFA the reconciler writes each **match's own** limits from that
  match's roster (D-005.6), so different instances can follow different size
  rules and nothing global is mutated. Mixed/uneven matches keep their previous
  rule.
