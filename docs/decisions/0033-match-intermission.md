# 0033 — Per-match intermission and local restart

Date: 2026-11-30. Status: accepted (user directive). Supersedes the
"finished match returns to spectator" end path of D-006/D-032 for a match that
reaches its own limit. Evidence: SDK `g_main.c` (`BeginIntermission`,
`MoveClientToIntermission`, `CheckIntermissionExit`), `g_active.c`
(`ClientThink_real`'s intermission early return, `ClientIntermissionThink`),
`g_cmds.c` (`DeathmatchScoreboardMessage`), `bg_public.h` (`pmtype_t`,
`STAT_CLIENTS_READY`, `CS_INTERMISSION`), `cg_draw.c` (`CG_Draw2D` draws the
board only on `PM_INTERMISSION`), `cg_scoreboard.c` (the READY marker); the
exported `DeathmatchScoreboardMessage__FP9gentity_s` in the shipped module.

## Context

D-032 gave every parallel TFFA match its own fraglimit, time limit and clock.
When a match reached one of them the proxy used the D-006 path: a one-second
damage-void window, an announcement and stats tables, then its members were
moved to spectator, the slot deactivated and a roster remembered for the next
`map_restart`.

The operator wants the stock intermission instead, **per match**: the match's
players and watchers see the normal intermission board, ready up the normal way,
and the match then restarts — without moving anyone out and without touching
any other match.

## Decisions

### D-033.1 — Entry

After the D-032 one-second end delay (`end_queued_at`) the match no longer
finishes. `enter_match_intermission(slot)`:

- keeps the match `active` and its final `red`/`blue` and per-player scores;
- sets `intermission_at = level.time`, clears the pending end and any vote;
- announces the result and the ready key **to the match's viewers only**
  (`instance_print`), and prints the proxy's end-game tables to the match's
  members and **its own** spectators (D-032 `print_tffa_match_stats_in`);
- sends each viewer the game's final board (`DeathmatchScoreboardMessage`,
  which the existing per-viewer `scores` rewrite turns into that match's board);
- pushes per-viewer `CS_INTERMISSION = 1` and the match's timer/limits;
- freezes every player and watcher of the match (D-033.2).

Other matches are not touched: `level.intermissiontime` is never set, no other
client's state is written, and only the match's viewers receive the config
changes.

### D-033.2 — Freeze and ready

The client must have `playerState_t.pm_type == PM_INTERMISSION`: cgame's
`CG_Draw2D` draws the intermission board only for that value. The proxy writes
it every frame (after the game frame, so the snapshot carries it) for every
effective viewer of the match, together with `STAT_CLIENTS_READY` (the READY
markers `cg_scoreboard.c` draws).

Without the global `level.intermissiontime` the pristine `ClientThink_real`
would run and reset `pm_type = PM_NORMAL` every think. The proxy's existing
`ClientThink_real` detour therefore skips the pristine body for a client whose
effective match is in intermission — the same effect the stock's
`level.intermissiontime` early return has — and reads `pers.cmd.buttons`
instead:

- a **new** `BUTTON_ATTACK`/`BUTTON_USE_HOLDABLE` press marks the client ready
  (exactly `ClientIntermissionThink`'s edge rule);
- `TffaState::inter_buttons` remembers the previous buttons and is seeded when
  the intermission starts, so a key held at the end is not a ready press;
- bots and clients outside the match never mark ready.

Spectators of the match are frozen and can ready too, as in the stock global
intermission; a spectator who switches away is restored (D-033.4).

### D-033.3 — Exit, then a local restart

`evaluate_intermission_exit` is the stock `CheckIntermissionExit` over the
match's own viewers:

- never before five seconds;
- bots are not counted as ready or not-ready;
- all human viewers ready → exit;
- nobody ready → wait (the ten-second timer is cleared, as stock does);
- otherwise ten seconds after the first ready press → exit;
- a match with no human viewer (bot-only) exits at the five-second minimum, so
  it cannot hang forever.

On exit the proxy restores `pm_type` (`PM_NORMAL` for a player,
`PM_SPECTATOR` for a spectator), sends `CS_INTERMISSION = 0`, and calls
`request_restart(slot)` (D-032): the next frame start resets the match's tallies
and clock, rebuilds a created instance's world and respawns its players. Main
goes through the same intermission; its local restart resets scores and
respawns only (its world is the real map). A fraglimit/timelimit on main no
longer ends, promotes or restarts the map — the server-console `map_restart`
and the global `map_restart`/map change remain.

### D-033.4 — Scope and cleanup

- `CS_INTERMISSION` is sent per viewer, and the global `CS_INTERMISSION`
  broadcast (a real map-wide end) is left in place (`push_client_time` sends 1
  when either the match or the global intermission is active).
- A client marked by the proxy (`TffaState::inter_pm`) whose effective match
  leaves the intermission (exit, match close, disable, follow change) gets its
  `pm_type` and READY stat restored, and its per-viewer intermission flag
  cleared.
- A client slot that disconnects or is reused loses its ready bit and frozen
  flags.
- Disabling the feature restores every frozen client before the overlay is
  dissolved.
- A local restart requested while the **global** map intermission is running is
  dropped (the map is ending).
- The match's intermission is not listed by a player command (`tffa_list` was
  removed by D-034); players see the stock board and READY markers.

### D-033.5 — Legacy path

The D-006 "finished match returns to spectator" path
(`move_match_to_spectator`, the main promotion, the remembered roster) is no
longer called for a match reaching a limit. Its functions are kept with
`#[allow(dead_code)]` (their unit tests still pin the map-carry mechanics); a
real `map_restart` still carries every open match. D-032's per-instance
`map_restart` is the restart the intermission triggers.

## Consequences

- A match ending no longer affects the others: its players keep their match,
  its board is theirs, and only its own restart follows.
- The stock client does the presentation: `pm_type` drives the board,
  `STAT_CLIENTS_READY` the READY markers, `CS_INTERMISSION` the intermission
  state, and the exported scoreboard message supplies the final `scores`.
- The stock exit rule needs a human to ready; a bot-only match exits at 5 s. A
  human match where nobody readies waits indefinitely (stock behaviour).
- The intermission keeps the timer frozen at the match's elapsed time; the local
  restart resets it.
- Writing `pm_type`/`STAT_CLIENTS_READY` and skipping `ClientThink_real` is
  game-memory work like the existing duel HUD/ping writes; it needs a runtime
  check with real clients.

## Verification

Unit tests (`cargo test`, 597 passing):

- `intermission_ready_is_an_attack_or_use_press` (edge, held, release, alt);
- `intermission_exit_rule_mirrors_the_stock` (minimum, all ready, 10 s, wait,
  bot-only, inactive);
- `damage_is_void_inside_a_matches_end_delay` extended for `intermission_at`.

Not runtime-verified. The experiment: two matches with real clients, one hits
its fraglimit; its players see the stock board and READY markers, ready with
attack, exit after the rule, and only that match restarts; the other match's
clients see and feel nothing; a spectator of the first follows its board and
is restored afterwards. The same on main (scores+respawn, map stays).
