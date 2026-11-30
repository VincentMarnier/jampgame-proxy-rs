# 0032 — Per-instance TFFA limits, votes and restarts

Date: 2026-11-30. Status: accepted (user directive). Evidence: SDK
`g_cmds.c` (`Cmd_CallVote_f`, `Cmd_Vote_f`), `g_main.c` (`CheckVote`,
`G_InitGame`), engine `sv_main.cpp` (`SVC_RemoteCommand`), engine
`sv_ccmds.cpp` (`SV_MapRestart_f`), cgame `cg_servercmds.c` / `cg_draw.c`
(the stock vote box), the D-006 per-match overlay, the D-024 proxy-vote
machinery and the D-025 duel round clock.

> **D-033 note (2026-11-30).** A match that reaches its limit no longer moves
> its members to spectator: it enters its own intermission and restarts locally
> (D-033). The per-instance restart described here is the restart that
> intermission triggers; the "finished match" spectator/return-roster path is
> legacy.
>
> **D-035 note (2026-12-01).** Rule 2 below ("a new TFFA starts with the
> server's limits") and the server `timelimit`'s role as the global map
> ceiling are superseded while parallel TFFA is on: the globals are ignored
> (D-035). A new match starts `0/0` and is configured in-place; the server
> limit no longer ends the map or forces sudden death. With the feature off
> the original behaviour is unchanged.

## Context

Operators run a long-lived `GT_TEAM` map with parallel TFFA matches (D-006) and
want the server itself to never end (`timelimit 0`, `fraglimit 0`) while each
match is played to its own limits. The limits must be controllable **inside**
the match — by an rcon admin who is in or watching it, or by a vote of its own
players — and `map_restart` must be scoped the same way. A rejected earlier
draft (the two `proxy_parallel_tffas_fragLimit`/`timeLimit` admin cvars) did not
do that and is not in the tree.

User directive (2026-11-30):

1. every TFFA has its own `fraglimit` and `timelimit`, with its own clock;
2. a new TFFA starts with the server's limits at creation;
3. an in-instance `rcon fraglimit`/`timelimit` changes only that match;
4. `callvote fraglimit`/`timelimit`/`map_restart` is shown only to that match
   and only its votes count;
5. `rcon map_restart` and `callvote map_restart` restart only that match;
6. a per-match `map_restart` is a full instance reset: tallies and clock zero,
   players respawn, and the instance's doors/items are rebuilt (main, being the
   real map world, gets tallies and respawn only);
7. changing a match's `timelimit` keeps the original clock start.

## Decisions

### D-032.1 — Per-match state, no new cvar

`TffaMatch` gains `frag_limit`, `time_limit` (minutes), `started_at` and `vote`.
There is no proxy cvar: the limits are properties of the match, seeded from the
server's `fraglimit`/`timelimit` when the match is created (`cmd_create`) or,
for main, at `GAME_INIT` (`reset_round`). Carried created matches keep their
limits across `map_restart`; main is re-seeded from the server at each
`GAME_INIT`. `0` means no fraglimit / no per-match expiry (the clock still runs
and is what the client displays).

The per-frame limit handler now reads each active match's own values. The
`any_limits` early-out scans the table instead of the old global `fraglimit`.
The match's clock starts on the first frame it has a **playing** client (the
D-025 shape, `level.time` as the only epoch), whether or not a time limit is
set — it is also the elapsed time every viewer's HUD shows (D-032.5) — and a
time limit change does not move `started_at` — the "keeps the original start"
rule the user chose.

The server `timelimit` keeps its old role as the global **map ceiling**
(`timelimit_expired`, `map_ends_at_timelimit`, `finish_map_keeping_matches`);
a per-match clock expiry only ends that match. `proxy_sv_teamSizeRules` applies
its rules **per match** in TFFA mode (D-005.6): it writes a match's
`time_limit`/`frag_limit` from that match's own roster and never touches the
global cvars, so it neither seeds new matches nor changes the map ceiling.

### D-032.2 — In-instance `rcon` is attributed to the sender's match

`SVC_RemoteCommand` already validates `sv_rconpassword` and runs in the
connectionless command context, where `Cmd_Argv(2..)` is the payload. The proxy
hook (`hooks/engine_sv.rs`) now maps the source `netadr_t` (the same 20 bytes as
`netchan.remoteAddress`) to a client slot, takes that client's
**`effective_match`** (their own match, or the one a spectator is following),
and for a valid password intercepts exactly:

- `fraglimit <0-9999>`, `timelimit <0-9999>` — set that match's field. With no
  argument the match's current value is printed; a malformed value is refused.
- `map_restart` — queue that match's local restart.

The address scan is capped at the live `sv_maxclients`: the engine allocates
`svs.clients` for that many `client_t` (≈325 KiB each), not for `MAX_CLIENTS`,
so probing a higher slot reads far past the allocation. The comparison itself
follows `NET_CompareAdr` (`net_chan.cpp:436`): for an IPv4 source only `ip` and
`port` are compared. The unused `ipx[10]` bytes of a packet source are not
initialised by the network layer, so a raw 20-byte comparison missed the client
and let the global command through.

The original `SVC_RemoteCommand` is not called for those payloads, so the
global cvar and the real map stay untouched. Every other rcon payload
(`map`, `nextmap`, `status`, …) is forwarded unchanged. A source that is not a
connected client (the dedicated console, a spoofed address, a NAT address that
does not match the netchan address) keeps the global meaning — the server
console is still how an admin changes the defaults and performs a real
`map_restart`. The reply is a `print` to the issuing client (the engine's rcon
redirect is not opened because the original is skipped).

### D-032.3 — `callvote` is per instance

`GAME_CLIENT_COMMAND` claims `callvote fraglimit <n>`, `callvote timelimit <n>`
and `callvote map_restart` while parallel TFFA is on. Everything else
(`callvote map`, `nextmap`, `kick`, `shuffle`, …) keeps its old path.

The vote is **proxy-owned per match** (`TffaMatch::vote`), so several matches
can vote at the same time, and it does not touch `level.voteTime` or the
stock `CheckVote`. It mirrors the stock rules (`g_allowVote`, no vote already
running in that match, the caller must be playing — not a spectator — and
auto-votes yes):

- 30 s window (`VOTE_TIME_MS`), then failed;
- pass when `yes > voters / 2`, fail when `no >= voters / 2`, where `voters` is
  the number of the match's **connected non-bot clients on a playing team** at
  that frame (the pristine `numVotingClients` rule; late joiners and leavers
  move the denominator);
- a passed vote is applied after the stock 3 s execution delay.

The box is the stock one: the proxy sends per-viewer `cs` for
`CS_VOTE_TIME`/`CS_VOTE_STRING`/`CS_VOTE_YES`/`CS_VOTE_NO` (indices 8/9/10/11)
so only the match's players and watchers see it, and `vote yes`/`vote no` is
counted only for them. `TffaState::vote_shown` remembers which match's box each
viewer holds; it is re-synced every frame, on a join/follow change, on vote
start/end, and after the engine broadcasts the stock vote configstrings (a
global vote must not hide an instance vote). A viewer without an instance vote
sees the stock/global box exactly as before.

### D-032.4 — Per-instance `map_restart`

`request_restart(slot)` queues the slot in `TffaState::local_restart` and, for a
created match, queues its world for release. At the next `GAME_RUN_FRAME` start
(after `drain_world_releases`, between game frames) `apply_pending_restarts`:

1. for a created match, calls `realize_instance` so the instance's doors,
   plats, triggers and items are re-created from the map's originals;
2. zeroes the match's `red`/`blue`, clock, end delay and vote, and every
   member's proxy score;
3. sends each playing member through the pristine `SetTeam` to spectator and
   back to their own team, which is the game's own respawn path (the
   `ClientSpawn` hook still scopes spawn-point selection to their instance),
   then clears their per-match stats (`reset_slot_stats`);
4. re-pushes the per-viewer `CS_SCORES1/2` reset.

Main is the real map world and has no clone set to rebuild, so it gets the
score/respawn half only; a real map restart remains the server console's
`map_restart` (which carries the created matches, D-006.8). A pending vote is
dropped by a restart.

### D-032.5 — Client presentation: each viewer's own clock and limits

The stock client is used unchanged. Two per-viewer configstring overrides make
it behave as if the match were the whole server:

- `CS_LEVEL_START_TIME` (21 in the SDK tree; the `codemp` header's 22 belongs
  to its divergent configstring block) is sent as the match's `started_at`, so
  `CG_DrawTimer`'s `cg.time - cgs.levelStartTime` counts the match's elapsed
  time;
- `CS_SERVERINFO` (index 0) is the server's own string with `timelimit` and
  `fraglimit` replaced by the match's values. `CG_ParseServerinfo` re-reads
  both when the configstring changes, and the stock 5-min/1-min announcer
  (`cg_playerstate.c`) and the one/two/three-frag announcer use them, together
  with the already per-viewer `CS_SCORES1` tally.

The overrides are pushed when a viewer's effective match changes (join, follow,
match switch), when the match's clock starts, when rcon/vote changes a limit,
on a restart, and after the engine broadcasts the global
`CS_SERVERINFO`/`CS_LEVEL_START_TIME` (a serverinfo cvar change or a map
spawn); `GAME_CLIENT_BEGIN` re-queues them after the new gamestate, and
disabling the feature restores the engine's own values. The per-viewer `cs`
respects the reliable-window deferral (D-006.12); a long serverinfo is framed
in the engine's own `bcs0/1/2` chunks so the value is not truncated.

Limits: the stock client has no "time left" field — it draws elapsed time and
plays the announcers; a real countdown needs a client mod. The client's
`cg.timelimitWarnings`/`cg.fraglimitWarnings` flags are reset only by
`CG_Init`, so a viewer who switches matches may miss an already-fired warning;
the timer is unaffected.

The match's `fl`/`tl` are no longer listed by a player command
(`tffa_list` was removed by D-034); they drive the per-viewer `CS_SERVERINFO`.

## Consequences

- `0/0` on the server console plus `rcon`/`callvote` inside each match gives the
  requested rotation: the map never ends on time, each match ends on its own
  clock/tally, and the map keeps running.
- `proxy_sv_teamSizeRules` follows each match in TFFA mode (D-005.6): it writes
  a match's own limits from that match's roster and leaves the global cvars and
  the map ceiling alone. With instancing off it keeps the whole-server behaviour.
- `rcon map_restart` from an in-game admin is now the local restart; a real map
  restart is the server console's (or `rcon map <current>`). This is the
  requested "only the targeted TFFA" semantics.
- Main is still the map's own game: when its own limit ends it and no other
  match is running, the pre-existing main path ends/restarts the map. A server
  that must never restart keeps main unplayed (or its limits at `0`).
- A main-slot local restart cannot regenerate the real map world (items stay
  as they are), unlike a created instance.
- Re-cloning a created instance rebuilds from main's **current** mover state;
  if main's doors moved, the fresh clones inherit that position. Main is
  normally idle on these servers (the instance-capable use case).
- No ABI change: proxy state and per-viewer `cs` only; no game-ABI struct is
  modified.

## Verification

Unit tests (`cargo test`, 595 passing):

- `a_match_clock_starts_with_play_and_expires_after_its_minutes`;
- `rcon_claims_only_the_instance_commands`;
- `limit_arguments_are_optional_and_bounded`;
- `vote_outcomes_mirror_the_stock_majority`;
- `vote_display_uses_the_stock_box_string`;
- `the_client_timer_base_is_the_matches_own_start`;
- `the_per_view_serverinfo_carries_the_matches_limits`;
- `configstring_indices_match_the_sdk` (SDK `CS_LEVEL_START_TIME = 21`);
- `configstring_updates_use_the_engines_chunking` (`bcs0/1/2` framing);
- `promoting_a_created_match_keeps_the_other_ids_rosters` extended for the
  limits/clock/vote carry;
- `a_full_map_change_drops_a_remembered_roster` extended for the clock/vote
  reset.

Not runtime-verified. The experiments that would close the open points:

1. a bots-only server with `timelimit 0`/`fraglimit 0`, two created matches,
   `rcon timelimit`/`fraglimit` from a client in each and from the server
   console, checking the global cvars do not move and only the targeted match
   ends;
2. the same with `callvote fraglimit`/`timelimit`, checking the box reaches
   only that match and the other instance's votes do not count;
3. `rcon map_restart`/`callvote map_restart` in a created match, checking the
   scores, the respawn, and that the instance's door/item state came back
   without affecting the other instance or the map;
4. an rcon admin whose source address is NATed/shared, to confirm the
   address→client mapping falls back to the global command (expected);
5. two real clients in different matches with different `timelimit`/
   `fraglimit`: the stock timer counts each match's own time and the 5-min/
   1-min and one-frag announcers fire from that match's limits.

Runtime note (2026-11-30): the first build of the rcon attribution crashed on
the first in-client `rcon timelimit`: it scanned `MAX_CLIENTS` slots of
`svs.clients`, which the engine allocates for `sv_maxclients` (default 8), and
each `client_t` is ≈325 KiB, so the scan read megabytes past the array. A second
build found the sending client's address but still ran the command globally:
the byte-for-byte address comparison included the packet source's uninitialised
`ipx` bytes. The scan is now capped at the live `sv_maxclients` and compares
`NET_CompareAdr` semantics; a synthetic client on a `GT_TEAM` server produced
`rcon from … -> slot Some(4)`, `rcon TimeLimit -> TFFA 0`, and no global
`timelimit` change. The rebuilt proxy also survives an external `rcon status`
and a bot-only per-match intermission cycle.
