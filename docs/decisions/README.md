# Decision records

- `0001-bootstrap-core.md` — bootstrap core + trap interceptions milestone:
  scope, the i386 stack-alignment solution, and deferred items.
- `0002-scope.md` — feature scope (wanted / not-wanted lists) and the
  minimal-alteration principle: inject code at call sites and inside functions,
  never rewrite whole game functions.
- `0003-hook-layer.md` — hook-layer decisions: two verified-no-op rewrites
  dropped (`SV_ExecuteClientMessage`, `SV_PacketEvent`), the indirect-call
  encoding fix for engine addresses, and the netStatus packet-identity
  deviation.
- `0004-team-lock.md` — Rust-only `proxy_sv_lockTeamsAfterXSecs` (TDM/CTF):
  reconnect-burst round start, per-instance grace delay with its own start per
  match (a join cancels the lock), even-roster caps at expiry, `SetTeam`
  enforcement, and the TDM/CTF scope.
- `0005-team-size-rules.md` — Rust-only `proxy_sv_teamSizeRules`: per-team-size
  `timelimit`/`fraglimit`/`capturelimit` overrides at round start, nearest
  smaller size fallback, independent of `proxy_sv_lockTeamsAfterXSecs`; with parallel TFFA each
  match follows the rule for its own size (D-005.6).
- `0006-parallel-tffa.md` — parallel TFFA matches: per-match score copies,
  per-viewer `scores`/`cs` rewrites, physics isolation via trace
  interception, per-match team chat, per-instance world entities, per-match
  spawn-point occupancy and per-event snapshot attribution (sounds, shields,
  obituaries, effects); the `map_restart` reliable-burst guard (D-006.12),
  the per-viewer `CS_PLAYERS` refresh dedup (D-006.13) and the `loaddefered`
  flush that makes cgame load the models its per-viewer `CS_PLAYERS` change
  deferred, keeping players' skin and animation after an instance switch
  (D-006.14).
- `0007-map-change-module-pinning.md` — map-change crash: rcon commands run
  inside our `SVC_RemoteCommand` wrapper, the engine `dlclose`s the proxy
  mid-call, and the stale return faults. Fix: pin the module for the process
  lifetime and reset per-session state at `GAME_INIT`.
- `0008-nav-load-leak.md` — map-change / `map_restart` nav-graph leak:
  `CNavigator::Load` appends without clearing, and the port's
  `CNavigator::Load` hook runs after the forwarded `GAME_INIT` already loaded
  the nav data. Fix: free through the always-active `G_NAV_LOAD` syscall arm.
- `0009-taystjk-scoreboard-deaths.md` — TaystJK compatibility: advertise
  `taystJKinfo` bit 7 (`TAYSTJK_INFO_SCORE_DEATHS`) in the server info and
  append `PERS_KILLED` as the 15th `scores` int only to clients whose userinfo
  advertises `taystJKcgflags` bit 0 (`TAYSTJK_CGFLAG_SCORE_DEATHS`, cgame from
  `30fc5979b`); every other client keeps the 14-int layout.
- `0010-netstatus-timenudge.md` — netStatus `timeNudge` estimator (D-007):
  model-based estimation of the never-transmitted `cl_timeNudge` as a range,
  the magic `sv_fps` table deleted, the correction terms re-derived from
  engine source (cmd-stamp staleness, message-vs-packet ack delay, the
  `CL_AdjustTimeDelta` clock gap) and the ground-truth harness; the
  `proxy_sv_netStatusDebug` cvar the plan proposed was dropped at the user's
  request (no estimator internals at runtime).
- `0011-player-mute.md` — admin `mute`/`unmute` console (rcon) commands: claimed
  at `GAME_CONSOLE_COMMAND`, target by client number or name (exact, then unique
  prefix, colour codes ignored), per-slot flag cleared on disconnect and carried
  across `map_restart`, enforced by dropping `say`/`say_team`/`tell`/`voice_cmd`
  in `GAME_CLIENT_COMMAND`; `proxy_sv_muteMode` selects off / stock (drop + tell)
  / silent (the speaker sees their own line, nobody else receives it, no notice).
- `0012-spectator-team-overlay.md` — spectator team overlay feed: the pristine
  game only sends `tinfo` (the roster `cg_drawTeamOverlay`/`CG_TEAMINFO` draw
  from) to teammates, so the proxy sends the stock six-int roster for the
  followed player's team to a following spectator once per second
  (`proxy_sv_spectatorTeamOverlay`, default on); team-scoped and
  parallel-TFFA-instance-scoped, stock-cgame compatible by construction.
- `0013-crash-diagnostics.md` — opt-in `proxy_sv_debugLog` trace: blocked
  commands, client commands/userinfo, rcon/download/query attempts and client
  lifecycle, flushed to `proxy_debug.log` before dispatch for crash
  attribution; the new `SV_ExecuteClientCommand` entry-wrapper detour.
- `0014-client-pps-limit.md` — per-client incoming packet-rate limiting
  derived from the client's measured FPS:
  `proxy_sv_enableClientPpsLimit` / `proxy_sv_globalMaxPps` (default 100,
  hard ceiling; the enforced limit is the highest
  `f / ceil(f / globalMaxPps)` over `FPS ± 2`) /
  `proxy_sv_clientPpsLog`; `SV_Netchan_Process` entry wrapper, the shared
  `fps_pps` calculation (same as the netStatus table), one-second measurement
  windows, deterministic evenly-spread drops (never a tail drop), fail-open
  guards for short/stale command streams, and edge-triggered logging (starts /
  stops being over the limit). The
  accounting also runs while only the netStatus table is on, and the table's
  `packets/s` cell renders the same `over_limit` verdict: red, showing the
  effective rate with the limiter on and `<actual>/<limit>` (red actual,
  default limit colour) with it off — see D-014.6.
- `0015-void-timenudge.md` — opt-in server-side `cl_timeNudge`
  neutralisation (D-015): `proxy_sv_voidTimeNudge` rewrites each usercmd's
  `serverTime` by the estimator's setting when the reported range clears 0 by
  the `proxy_sv_timeNudgeMargin` margin (clamped to ±30, 1 ms per command ramp,
  two-reading confirmation), and `proxy_sv_voidTimeNudgeLog` reports the
  non-zero / back-to-zero transitions without applying the shift; the engine's
  duplicate filtering keeps the raw stamps (`lastUsercmd.serverTime` restored
  after `SV_ClientThink`).
- `0016-player-ignore.md` — player `/ignore`/`/unignore` client commands: the
  same target shape as `rcon mute` (shared `player_target` resolver), a
  per-client slot mask on `ClientEntry::ignored`, cleared on disconnect in both
  directions and carried across `map_restart`; enforced in the
  `G_SEND_SERVER_COMMAND` trap with the speaker taken from the synchronous
  `GAME_CLIENT_COMMAND` acting scope, gated by `proxy_sv_enableIgnore` (default
  off).
- `0017-file-ban-list.md` — file-backed IP bans (`proxy_sv_enableBanFile` /
  `proxy_sv_banFile`): the file is the only source of truth, `addip`/`removeip`
  edit real IPv4 CIDR ranges and persist atomically, `listip`/`reloadbans`,
  the connect gate uses the engine-forced `ip` userinfo and returns the stock
  `Banned.`; the pristine `g_banIPs` is never written (its 256-byte mirror
  fatally drops the server above ~25 entries).
- `0018-engine-call-and-stack-faults.md` — four pre-existing runtime faults
  found while verifying D-017: direct `call <absolute>` to engine addresses
  under ASLR (fixed with `engine_fn!`), `RandomState`/`hashmap_random_keys`
  movaps, `HashMap`/hashbrown `_mm_load_si128`, and `std::fs::read`/`try_statx`
  movaps — the last three because prebuilt `std` keeps SSE2 paths while the
  engine enters the module with a 4-byte-aligned stack (D-001). Includes the
  rule for future engine-reachable code.
- `0019-guid-bans-and-ban-command.md` — `ja_guid` ban registry
  (`proxy_sv_enableGuidBan` / `proxy_sv_guidBanFile`) kept in its own strictly
  validated file (a client-asserted value can only add a GUID, never an IP
  range), enforced at connect, plus `rcon ban <client|name>`: IP through the
  active `addip`, GUID when enabled, then kick; `addguid`/`removeguid`/
  `listguid`; `reloadbans` reloads both registries.
- `0020-shipped-banlist.md` — the ready-made cloud/hosting/VPN range list
  (`rust/proxy_bans.txt`) and its generator (`tools/update_banlist.py`):
  provider feeds plus the X4BNet datacenter aggregate, reserved space
  stripped, adjacent ranges merged, a consumer-ISP guard that refuses a broken
  source, and a parse test that fails if the shipped file stops loading.
- `0021-anti-macro.md` — opt-in anti-macro input guard (`proxy_sv_antiMacro` /
  `proxy_sv_antiMacroLog` / `proxy_sv_antiMacroView`): the server cannot see
  opposing key states
  (`CL_CreateCmd` sums and clamps them), so the guard watches sign reversal of
  `forwardmove`/`rightmove`/`upmove`, the `yaw`/`pitch` deltas and the attack
  bits, and freezes a channel when a **run** of reversals (chained within 200 ms)
  is beyond a hand — four reversals at ≤3 commands (movement) or ≤65 ms (view,
  which must also look like a held key rather than a mouse wiggle and clear a
  2° swing floor), or frame-exact `wait` holds (time spread ≤10 ms) — plus a
  3 s *wary* period that catches
  the next burst sooner; run-based because a bind is a short burst, and rate-based
  because randomised wait counts keep the mean. Includes the
  `proxy_sv_antiMacroLog` transition/statistics levels, a never-notify rule,
  opt-in view freezing (`proxy_sv_antiMacroView`, default off: hand mouse play
  is not reliably separable from a key wiggle), and thresholds to be checked
  with the log-only mode first.
- `0022-fov-cap.md` — opt-in `proxy_sv_maxFov` visibility cap: stock clients
  never report `cg_fov`, so the proxy caps the entity stream instead — players
  outside a `maxFov`-degree cone around the viewer are hidden per viewer with
  the client's mind-trick bit plus a 1 % `iModelScale` (dead ones with
  `EF_NODRAW`), keeping footsteps, swings and the saber hum at the true
  position; the test samples the whole body box and a drawn saber's blade, and
  `proxy_sv_maxFovMargin` enlarges the volume by world units to soften border
  contacts. The shared entity state is restored right after
  `SV_SendClientSnapshot` copies the snapshot. Thrown sabers stay as-is; Force
  Sight and a custom client that strips both fields are documented limits.
- `0023-anti-wallhack.md` — anti-wallhack (`proxy_sv_antiWallHack`) that reuses
  D-022's hide path instead of the original C++ origin-moving approach: line of
  sight from the third-person camera
  (`proxy_sv_antiWallHackCameraRange`, clamped by the client's camera-collision
  trace), a world-unit body margin (`proxy_sv_antiWallHackMargin`),
  `MASK_OPAQUE` traces, spectator/bot/Force-Sight exemptions, the shared
  apply/restore point, and per-instance TFFA trace filtering.
- `0024-coinflip-vote.md` — `callvote coinflip`: a proxy-claimed vote that uses
  the game's own `Cmd_Vote_f`/`CheckVote` machinery (30 s tally, pass/fail,
  three-second execution delay); the vote string is the private
  `proxy_coinflip`, and its `EXEC_APPEND` execution is replaced by a random
  `svsay` `Heads`/`Tails` announcement to everyone.
- `0025-parallel-duels.md` — parallel duels on `GT_DUEL`
  (`proxy_parallel_duels_enable`): courts from the shared D-006 instancing
  core, the shuffle/bump/FIFO ladder, per-round resolution and carry through
  the proxy's own `map_restart`, per-viewer duel HUD/W-L board, and the
  stock-duel suppression hooks (LogExit, CheckIntermissionExit,
  AdjustTournamentScores, the TEAM_FREE gate, credit compensations); the
  `SetTeamQuick` and restart-classification evidence/deviations.
- `0026-tffa-cvar-rename.md` — the `proxy_tffa_*` → `proxy_parallel_tffas_*`
  cvar rename, the legacy spellings kept as registered aliases, the
  canonical-unless-default resolution rule, and why a last-write-wins alias
  cannot be built from the engine's `modificationCount`.
- `0027-server-demos.md` — server-side demo recording and publication: the recovered `.dm_26` format (protocol 26, 49 demos, fixture, reference-client symbols), the no-fake-client recorder (shadow state, engine `MSG_*` encoders, no `svs.clients`/`svs.snapshotEntities`), `PMF_FOLLOW` and viewer identity, instances/chat/scoreboard (including the per-match timer/limits now mirrored into each TFFA stream), the built-in HTTP server (JSON `/demos`), retention and the accepted guards, the join-time download hint and player-command notice (the intermission link block and the in-game `/demos` command were removed, D-027 §10), and the verification status.
- `0028-ping-equalize.md` — ping equalisation (`proxy_sv_pingEqualize`): the
  slowest in-game player's `cl->ping` as the target (capped at 0..=250 ms), a
  negative `serverTime` offset composed with the D-015 timeNudge shift so fast
  players' inbound moves are processed as late as the slowest player's;
  500 ms refresh, 10 ms deadband and immediate retarget on roster/cap changes;
  1 ms-per-usercmd ramp both ways; `ps.ping` overwritten with the effective
  ping (the stock cgame does not draw it), `eff` netStatus column,
  `proxy_sv_pingEqualizeLog` preview when off, the prediction-window cap
  rationale and the open real-client measurement.
- `0029-demo-listing-metadata.md` — `/demos` metadata: map, gametype,
  final players (score/team/ping), team scores and segment duration, decoded
  from the closed demo by a bit-level `MsgReader` (the inverse of the
  Phase 1 writer) that stops before the snapshot bodies; the HTTP-side cache,
  the spectator/team filters, and the limits (segment time, no match clock).
- `0030-team-shuffle.md` — the `callvote shuffle <players per team>` vote
  (`proxy_sv_teamShuffle`, `proxy_sv_teamShuffleMinTeamSize`): the 30 s
  `/ready` window, the pristine-`SetTeam` spectator reset, the balanced
  equal-team placement rule (parallel TFFA when on, main only otherwise), the
  realization/capacity fallback and the one studied difference from the
  requested 19-player example.
- `0031-instance-local-team-notices.md` — the stock `BroadcastTeamChange`
  centre print (`X joined the red/blue team`, `joined the spectators`,
  `joined the battle`) is scoped to the joining player's instance while
  parallel matches run: the subject is captured around the pristine `SetTeam`
  call and the connect forward, and the `G_SEND_SERVER_COMMAND` trap fans the
  `cp` out to that match's viewers instead of the whole server.
- `0032-per-instance-limits.md` — per-match TFFA `fraglimit`/`timelimit`,
  in-instance `rcon` and `callvote`, and per-instance `map_restart`: each match
  has its own clock (the server-seeded defaults are superseded by D-035), the
  rcon sender's `effective_match` (or the voting match) is the only target, the
  stock vote box is driven per viewer, a local restart resets tallies,
  respawns players and rebuilds a created instance's world, and each viewer's
  client gets its match's `CS_LEVEL_START_TIME` and a `CS_SERVERINFO` copy with
  that match's `timelimit`/`fraglimit`.
- `0033-match-intermission.md` — a match that reaches its limit enters its own
  intermission instead of returning to spectator: the stock board and READY
  markers per viewer (`pm_type = PM_INTERMISSION`, `STAT_CLIENTS_READY`,
  `CS_INTERMISSION`, `DeathmatchScoreboardMessage`), the stock ready/exit rule
  scoped to the match, and a local restart of that match only.
- `0034-spectate-only-join.md` — a spectate-only TFFA join: `tffa_join` and
  `tffa_list` are removed, an instance is entered by following one of its
  players and typing `/team red|blue`, and `tffa_password <password>` registers
  the password a protected match's team join then uses.
- `0035-tffa-ignores-global-limits.md` — parallel TFFA ignores the server
  `fraglimit`/`timelimit`: the shared limit no longer ends the map (restarting
  every instance) and no longer seeds a new match, which starts `0/0` and is
  configured in-place (`rcon`/`callvote`/`proxy_sv_teamSizeRules`); the cvars
  keep their value for when the feature is off.
