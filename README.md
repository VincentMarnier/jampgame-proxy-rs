# jampgame-proxy-rs

Proxy between the server engine and the game module of the game STAR WARS™
Jedi Knight - Jedi Academy™. This is the Rust rewrite of
[jampgame_proxy](https://github.com/VincentMarnier/jampgame_proxy), which
itself extends yberion's original work
[JKA_YBEProxy](https://github.com/Yberion/JKA_YBEProxy).

The proxy is a drop-in replacement for the game module `jampgamei386.so`: the
engine loads it, it transparently forwards everything to the original module,
and adds features and security hardening on top.

Project website: <https://vincentmarnier.github.io/jampgame-proxy-rs/>.

## Features

**Built-in security hardening** (active unless the master switch
`proxy_sv_enable` is turned off):

- `getstatus` flood protection (`ipAuthorize`/DDoS removal)
- q3infoboom exploit guard
- bugged-model force and model path length clamp
- anti-cheat kicks, forcepowers validation
- `\r\n`/`;` command injection blocking in client messages and chat
- download path validation

**Optional features** (cvars):

| cvar                                  | default | description                                                                                   |
|---------------------------------------|---------|-----------------------------------------------------------------------------------------------|
| `proxy_sv_enable`                     | 1       | master switch: when `0`, detach every hook and forward everything to the original game module (RCON keeps working, with the engine's pristine 500 ms gate) |
| `proxy_sv_muteMode`                   | 1       | `mute`/`unmute` behaviour: `0` disabled, `1` drop the player's chat and tell them, `2` silent (their own line is echoed back to them, nobody else receives it, no notice); see [Player mute](#player-mute) |
| `proxy_sv_enableIgnore`               | 0       | let any player hide another player's chat from their own client with `/ignore`/`/unignore`; see [Player ignore](#player-ignore) |
| `proxy_sv_enableBanFile`              | 0       | file-backed IP ban list: `addip`/`removeip` edit `proxy_sv_banFile`, `listip` prints it, `reloadbans` re-reads it, and every connect is checked against it (IPv4 addresses and CIDR ranges; see [IP bans](#ip-bans)) |
| `proxy_sv_banFile`                    | `proxy_bans.txt` | ban file path, relative to the server's working directory or absolute; ignored while `proxy_sv_enableBanFile 0` |
| `proxy_sv_enableGuidBan`              | 0       | file-backed `ja_guid` ban registry (separate file and cvar from the IP list); `rcon ban <player>` adds the target's GUID, `addguid`/`removeguid`/`listguid` manage it (see [GUID bans](#guid-bans)) |
| `proxy_sv_guidBanFile`                | `proxy_guid_bans.txt` | GUID ban file path, relative to the server's working directory or absolute; ignored while `proxy_sv_enableGuidBan 0` |
| `proxy_sv_debugLog`                   | 0       | crash-diagnostics trace: `0` off, `1` suspicious/blocked events, `2` every client command/userinfo/lifecycle event; writes `proxy_debug.log` (see [Crash diagnostics](#crash-diagnostics)) |
| `proxy_sv_maxCallVoteMapRestartValue` | 60      | maximum value allowed on a `callvote map_restart`                                               |
| `proxy_sv_modelPathLength`            | 64      | maximum model path length accepted from clients                                                 |
| `proxy_sv_enableNetStatus`            | 0       | compute and make accessible each player's network status (`netStatus` prints the [net status](#net-status) table); when `0` the feature is completely inert — no collection, no computation, no table |
| `proxy_sv_enableEndGameStats`         | 1       | print the personal/global/best-player stats tables at the end of a game                         |
| `proxy_sv_antiHpTeller`               | 0       | prevents HP tellers usage                                                                       |
| `proxy_sv_minJumpTime`                | 0       | minimum time (in ms) a player should be allowed to jump (anti low-jump scripting)               |
| `proxy_sv_lockTeamsAfterXSecs`        | 0       | grace delay in seconds (`0` = off) before a TDM/CTF round's teams lock: teams stay open for that long; a join in an instance cancels its lock for the round, otherwise the even roster is capped at its size; with parallel TFFA every instance runs its own window (see [Team lock](#team-lock)) |
| `proxy_sv_teamSizeRules`              | (empty) | per-team-size `timelimit`/`fraglimit`/`capturelimit` override, reconciled as the roster changes, independent of `proxy_sv_lockTeamsAfterXSecs` (see below); with parallel TFFA each match follows the rule for its own size (see [Per-team-size rules](#per-team-size-rules)) |
| `proxy_parallel_tffas_enable`         | 0       | run parallel self-organized TFFA matches on one GT_TEAM map (`tffa_create`; enter another match by spectating one of its players and using `team red`/`team blue`, with `tffa_password` for a protected one); damage/scoreboard/visibility/sounds-and-effects/team chat isolated per match, global chat stays server-wide; the server's global `fraglimit`/`timelimit` are ignored, each match owns its limits (see below); the pre-rename `proxy_tffa_enable` still works as an alias |
| `proxy_parallel_tffas_maxMatches`     | 8       | maximum parallel TFFA matches (alias `proxy_tffa_maxMatches`) |
| `proxy_parallel_tffas_maxGroupSize`   | 12      | maximum players per TFFA match, both teams combined (alias `proxy_tffa_maxGroupSize`) |
| `proxy_sv_coinflip`                   | 1       | allow the `/callvote coinflip` vote; when `0` the game rejects the unknown vote name and the join notice omits it |
| `proxy_sv_teamShuffle`                | 0       | allow the `callvote shuffle <players per team>` vote: it sends everyone to spectator, opens a 30 s `/ready` window, then spreads the ready players over equal-team games (parallel TFFA when enabled, the main game otherwise); see [Team shuffle](#team-shuffle) |
| `proxy_sv_teamShuffleMinTeamSize`     | 2       | smallest team a shuffle may create; with the default `2` a shuffle never makes a 1v1, and too few ready players simply stay spectators |
| `proxy_parallel_duels_enable`         | 0       | run a parallel duel ladder on one GT_DUEL map: several 1v1 courts at once, winners move up and losers down between rounds, first to `duel_fraglimit` wins (see [Parallel duels](#parallel-duels)) |
| `proxy_sv_spectatorTeamOverlay`       | 1       | send the team overlay's HP/armor roster to spectators following a player (works with TaystJK's `cg_drawTeamOverlay` and the stock `team info` HUD; see [Spectator team overlay](#spectator-team-overlay)) |
| `proxy_sv_enableClientPpsLimit`       | 0       | per-client incoming packet-rate limiter: the maximum allowed pps is an integer downscale of the client's measured FPS ± `proxy_sv_clientPpsFpsMargin`, capped by `proxy_sv_globalMaxPps`; excess packets are dropped evenly through the next second, not at its tail (see [Client packet rate](#client-packet-rate)) |
| `proxy_sv_globalMaxPps`               | 100     | global hard ceiling on accepted packets per second per client (`0` = no ceiling); the per-client FPS-derived limit is capped to it |
| `proxy_sv_clientPpsFpsMargin`         | 2       | half-width, in FPS, of the uncertainty band around the measured FPS used to derive the packet-rate limit: the highest limit over `FPS - margin ..= FPS + margin` wins, so the band can only raise it; `0` uses the measured FPS alone (see [Client packet rate](#client-packet-rate)) |
| `proxy_sv_clientPpsTolerance`         | 1       | packets/second of slack added **after** the FPS band and the global ceiling: with `1`, a client sending 101 packets/s is accepted when the derived limit is 100; `0` enforces the exact limit (see [Client packet rate](#client-packet-rate)) |
| `proxy_sv_clientPpsLog`               | 0       | log client packet-rate limit transitions (starts using too many packets / back under the limit); works on its own without the limiter |
| `proxy_sv_voidTimeNudge`              | 0       | neutralise a player's non-zero `cl_timeNudge` on the server: when the estimated range clears 0 by the configured margin, shift their usercmds' clock by the estimated setting (see [Time nudge neutralisation](#time-nudge-neutralisation)) |
| `proxy_sv_voidTimeNudgeLog`           | 0       | log `cl_timeNudge` non-zero / back-to-zero transitions; works on its own (reports the shift without applying it) |
| `proxy_sv_timeNudgeMargin`            | 2       | margin, in milliseconds, added to the `cl_timeNudge` estimate's confidence range and required between that range and 0: a range must clear 0 by the margin (its minimum for a positive reading, its maximum for a negative one) before it counts as a non-zero setting, so `[0.3..6.1]` with `2` stays "consistent with 0"; `0` reports the statistical interval alone (see [Time nudge neutralisation](#time-nudge-neutralisation)) |
| `proxy_sv_pingEqualize`               | 0       | cap, in milliseconds, on the server-side delay added to the fastest players' inbound moves so everyone plays at the slowest player's ping (see [Ping equalisation](#ping-equalisation)); `0` = off, clamped to `250` |
| `proxy_sv_pingEqualizeLog`            | 0       | log ping-equalisation target changes and per-player engage/release transitions; works on its own (previews what the maximum supported cap would apply) |
| `proxy_sv_antiMacro`                  | 0       | freeze a usercmd channel while a burst of reversals runs faster than a hand can (movement every 1-3 commands, view ≥ 15/s, or frame-exact `wait` holds): the macro signature behind scripted ground-strafe acceleration and turn-key view wiggling; hand play is untouched and the player is never told (see [Anti-macro guard](#anti-macro-guard)) |
| `proxy_sv_antiMacroLog`               | 0       | `1` log anti-macro lock/release transitions, `2` add the statistics of locked channels, `3` the statistics of every channel with a reversal (diagnostic); works on its own (reports what would be frozen) |
| `proxy_sv_antiMacroView`              | 0       | `0` observe/log the view verdict but never freeze `yaw`/`pitch` (hand mouse play is too close to a key wiggle at the wire level); non-zero freezes a locked view |
| `proxy_sv_antiMacroMinReversals`      | 4       | reversals in a run needed for the rate test; raising it is the main false-positive brake (see [Anti-macro guard](#anti-macro-guard)) |
| `proxy_sv_antiMacroAxisMaxMeanCmds`   | 3       | movement channels: maximum mean interval, in commands, for a rate verdict |
| `proxy_sv_antiMacroViewMaxMeanMs`     | 65      | view channels: maximum mean interval, in milliseconds, for a rate verdict |
| `proxy_sv_antiMacroAttackMaxMeanMs`   | 60      | attack channel: maximum mean interval, in milliseconds, for a rate verdict |
| `proxy_sv_antiMacroMaxHoldSpreadMs`   | 10      | hold-spread test: maximum difference, in milliseconds, between a run's shortest and longest hold (the `wait`-exactness signature); lower is stricter |
| `proxy_sv_antiMacroViewStepPercent`   | 75      | view key-shape test: minimum mean/peak per-command step percentage; `0` disables the shape gate |
| `proxy_sv_antiMacroViewMinSwing`      | 364     | view key-shape test: minimum swing between reversals in `ANGLE2SHORT` units (`364` ≈ 2°); `0` removes the floor |
| `proxy_sv_maxFov`                     | 0       | maximum `cg_fov` value a viewer can benefit from: players outside the corresponding view frustum are hidden for that viewer while their footsteps, swings and saber hum keep playing; `0` = off (see [FOV cap](#fov-cap)) |
| `proxy_sv_maxFovAspect`               | 1.7777778 | screen aspect used to turn `proxy_sv_maxFov` into the rendered view frustum (16:9 default, matching OpenJK/TaystJK's `cg_fovAspectAdjust 1`; use `1.3333334` for 4:3/stock clients or higher for ultrawide) |
| `proxy_sv_maxFovCameraRange`          | 100     | third-person camera setback (world units) assumed by the frustum test; `100` matches the stock `cg_thirdPersonRange`, `0` tests from the player's eye (first-person-strict) |
| `proxy_sv_maxFovMargin`               | 0       | world-unit margin added to every side of the FOV test volume: a player whose body or drawn saber comes within that distance of the frustum stays visible, so edge contacts do not pop in/out; `0` = exact frustum (see [FOV cap](#fov-cap)) |
| `proxy_sv_antiWallHack`               | 0       | hide a player from a viewer when no line of sight reaches any part of their body or drawn saber; uses the same hide as the FOV cap, so footsteps, swings and saber hum keep playing; `0` = off (see [Anti-wallhack](#anti-wallhack)) |
| `proxy_sv_antiWallHackMargin`         | 0       | world-unit margin added around the sampled body box for the line-of-sight test: a player whose silhouette is within that distance of a clear line stays visible, so cover-edge contacts do not pop in/out; `0` = exact body box (see [Anti-wallhack](#anti-wallhack)) |
| `proxy_sv_antiWallHackCameraRange`    | 100     | maximum third-person camera setback (world units) used as the start of the line-of-sight traces; a wall behind the viewer pulls it in exactly like the client's camera collision does; `100` matches the stock `cg_thirdPersonRange`, `0` traces from the player's eye (first-person-strict) |
| `proxy_sv_enableDemoRecord`            | 0       | record server-side demos (`.dm_26`) of the game, one file per instance; see [Server-side demos](#server-side-demos) |
| `proxy_sv_demoDir`                    | `demos` | output directory for recorded demos |
| `proxy_sv_enableHttp`                  | 0       | start the proxy's own HTTP listener (needs `proxy_sv_enableDemoDownload`; no route → no socket) |
| `proxy_sv_httpBind`                   | `127.0.0.1` | listener bind address |
| `proxy_sv_httpPort`                   | 8090    | listener port |
| `proxy_sv_enableDemoDownload`          | 0       | enable the demo HTTP routes and the join-time download hint |
| `proxy_sv_demoUrl`                    | (empty) | public base used to build demo links (e.g. `https://example.com`); empty uses `http://<proxy_sv_httpBind>:<proxy_sv_httpPort>` (wildcard bind → `127.0.0.1`). Set it from a config file: the engine treats `//` as a comment in a console `set` |
| `proxy_sv_demoRetentionHours`          | 24      | delete matching demo files older than this at each game boundary (`0` = keep forever) |
| `proxy_sv_demoMaxFileMB`               | 128     | close a segment at this size and continue with the next segment number (`0` = no cap) |
| `proxy_sv_demoMinFreeMB`               | 512     | pause recording and close segments while the demo filesystem has less free space (`0` = off) |
| `proxy_sv_demoIntermissionSecs`        | 3       | seconds of the intermission to record after the game ends (so the demo shows the final scores) before the files are closed; `0` closes immediately. Keep it below the engine's 4 s duel / 5 s other intermission |

Note: this Rust version deliberately drops some cvars present in the original
C++ proxy (`proxy_sv_pingFix`, `proxy_sv_sabersFps`,
`proxy_sv_disableKillCmd`). `proxy_sv_antiWallHack` is supported again, but by a
new implementation that reuses the FOV cap's hide path (D-023), not the
original origin-moving one.

### Join message

The first time a player connects, the proxy prints one framed block in that
player's console: a rule, its version, then (while
`proxy_sv_enableDemoDownload` is on) the demo page URL
(`<proxy_sv_demoUrl>/demos`, or the listener's own address), then each proxy
command available on that server on its own line with a short explanation,
only while its feature is enabled, and a closing rule.

- `/ignore <player>` — hide that player's chat from you
- `/unignore <player>` — show that player's chat again
- `/tffa_create [password]` — open a parallel TFFA match
- `/tffa_password <password>` — set the password for a protected TFFA match
- `/netStatus` — show every player's network status
- `/callvote coinflip` — start a coin-flip vote

This is console text (`print`), never chat, and a reconnect after a map change
does not repeat it.

Demo file URLs are never printed in game: the download hint only names the page
where the finished files are listed.

### Player mute

`rcon mute <player>` silences a player's chat; `rcon unmute <player>` gives it
back. `<player>` is either the client number `status` shows (`rcon mute 0`) or
any part of the player's name — case- and colour-code-insensitive, exact first,
then a prefix, then the fragment wherever it sits in the name (`rcon mute ade`
finds `Darth Vader`). Names with spaces work as typed (`rcon mute darth vader`);
a fragment shared by several players is answered with the candidates and their
numbers, and a bare `rcon mute` prints the usage and who is currently muted.

A muted player keeps playing normally: only `say`, `say_team`, `tell` and the
voice menu's `voice_cmd` are covered. Mutes are per client slot, cleared when
the player leaves, and kept across a `map_restart`; a full map change starts
with nobody muted. Like every proxy feature they need `proxy_sv_enable 1`, and
the same commands work in the dedicated server's own console.

`proxy_sv_muteMode` selects what a mute does:

- `1` (default) — the stock mute: the four commands are dropped before the game
  sees them and the player is told they are muted each time they try to chat;
- `2` — silent mute: the player's `say`/`say_team`/`tell` are still processed by
  the game, so their own chat line appears in their client as usual, but it is
  delivered to nobody else; no mute or per-message notice is sent, so they have
  no way to tell. `voice_cmd` is dropped silently (it has no chat line to echo);
- `0` — the feature is off: `mute`/`unmute` only answer that it is disabled,
  and no chat is filtered (a slot that still carries a flag is left untouched
  until the feature is turned back on).

In silent mode the server console/log still records the player's line
(`G_Say`'s own `say:` log), which keeps moderation auditable.


### Player ignore

Any player can hide another player's chat from their own client:
`/ignore <player>` silences that player **for them only**, and
`/unignore <player>` brings them back. `<player>` uses the same target shape
as `rcon mute`: the client number `status` shows (`/ignore 3`) or any part of
the name, case- and colour-code-insensitive, exact first, then a prefix, then
the fragment wherever it sits in the name (`/ignore ade` finds `Darth Vader`).
A fragment shared by several players is answered with the candidates and their
numbers instead of guessing; `/ignore` on its own prints the usage and who you
are currently ignoring.

The ignored player is not affected: they keep playing and their lines still
reach everyone else, and they are never told. Only client chat is covered
(`say`, `say_team` and `tell`, including the localized variants); the voice
menu's `voice_cmd` is a sound event, not a chat line, and stays with the admin
mute. Ignores are per client slot and last for the session: they are cleared
when either player leaves (so the next player in a reused slot is not silently
ignored) and kept across a `map_restart`; a full map change starts with nobody
ignored.

The feature is off by default: set `proxy_sv_enableIgnore 1` in the server
command line or at runtime with `rcon proxy_sv_enableIgnore 1`. While it is
off, `/ignore` answers that the feature is disabled and no chat is filtered;
lists already set stay dormant and work again when it is turned back on. Like
every proxy feature it also needs `proxy_sv_enable 1`.


### Coin flip

`/callvote coinflip` starts a normal vote like any other: the vote UI shows
`coinflip`, everyone gets 30 seconds to vote, and the caller automatically
votes yes. When the vote passes, the server announces `Heads` or `Tails` to
everyone in chat through `svsay` (as `Server: Coin flip: Heads!`). The side is
drawn from `/dev/urandom`, with a clock/counter fallback if that device is
unavailable. The usual vote rules apply (`g_allowVote`, one vote at a time,
the caller's vote limit, and no spectator votes outside duel). The feature is
enabled by default; set `proxy_sv_coinflip 0` to turn the vote off (the join
notice then omits it). Like every proxy feature it also needs
`proxy_sv_enable 1`.


### IP bans

The stock `addip` keeps its filters in memory and mirrors them into the
`g_banIPs` cvar. That cvar is a 256-byte `vmCvar_t` mirror, and the engine's
`Cvar_Update` treats a longer value as fatal: about 25 addresses fit, and
overrunning the limit logs `Cvar_Update: src g_banIPs length N exceeds
MAX_CVAR_VALUE_STRING`, shuts the game down, and leaves the over-long value in
`jampserver.cfg` so the next start fails too. The built-in list is therefore
only usable for a handful of exact addresses.

With `proxy_sv_enableBanFile 1` the proxy takes the ban list over:

- `addip <ip[/prefix]>` adds an exact address or a **CIDR range**
  (`addip 84.17.32.0/19`) and writes it to `proxy_sv_banFile`;
  `removeip <ip[/prefix]>` removes it; `listip` prints the loaded list;
  `reloadbans` re-reads the ban files after a hand edit. All four work over
  rcon and on the dedicated server's console.
- Every connect is checked at `GAME_CLIENT_CONNECT` against the engine's
  real `ip` (the value `SV_DirectConnect` forces into the userinfo), and a
  listed address is refused with the stock `Banned.` message before the player
  enters the game. Bots and LAN/loopback clients are never checked.
- The file is the only source of truth: `addip`/`removeip` write it before the
  change is committed, so a failed write leaves the file and the loaded list in
  agreement. The list is loaded at startup and whenever the two cvars change.

The file is plain text: one address or CIDR range per line, `#` starts a
comment. Host bits are masked (`84.17.32.5/19` is stored as `84.17.32.0/19`),
an exact address means `/32`, and a `/0` (ban everyone) is refused. Invalid
lines are skipped with a console warning naming the line. A missing file is an
empty list, not an error.

```
# proxy_sv_banFile — one entry per line
84.17.32.0/19
203.0.113.7
```

A ready-made cloud/hosting/VPN list ships at `rust/proxy_bans.txt` (tens of
thousands of ranges). Copy it next to your server, point `proxy_sv_banFile` at
it and enable `proxy_sv_enableBanFile`. It is a snapshot: regenerate it with
`tools/update_banlist.py` (Python 3, standard library only), which re-fetches
the AWS, Google Cloud, Azure, Oracle Cloud, DigitalOcean, Linode and Vultr
feeds plus the [X4BNet](https://github.com/X4BNet/lists_vpn) VPN+datacenter
aggregate, strips reserved space, merges adjacent ranges, and refuses to write
a list that would cover a consumer ISP wholesale. The proxy only enforces the
ranges, it does not detect VPNs by itself — so any other blocklist can be
dropped into the file as well.

Notes:

- `addip`/`removeip` rewrite the file in canonical (sorted, deduplicated) form,
  so hand-written comments are not preserved by those two commands. `reloadbans`
  never rewrites it.
- With `proxy_sv_enableBanFile 0` (the default) the whole feature is off: the
  pristine `addip`/`removeip`/`listip` handlers run exactly as before, and no
  connect is checked.
- A pre-existing `g_banIPs` from an older configuration is still enforced by the
  game module's own `ClientConnect`. When the proxy loads a ban file it prints a
  one-line warning if `g_banIPs` is non-empty; move those entries to the file and
  run `set g_banIPs ""`.
- IPv4 only (the engine is IPv4), like the rest of the ban path.

### GUID bans

Some modern clients add a `ja_guid` key to their userinfo. A GUID ban is a
separate, optional registry (`proxy_sv_enableGuidBan`, default `0`) with its own
file (`proxy_sv_guidBanFile`, default `proxy_guid_bans.txt`).

`ja_guid` is **client-asserted**: the player controls the value and can change
it. A GUID ban is therefore a deterrent (it keeps a known install out
cheaply), not a security boundary; a cheater can pick a fresh value and rejoin.
It is never stored in the IP ban file and never shares it:

- the IP file only ever receives IPv4 addresses/CIDR ranges (through `addip` or
  the `ban` command's IP half);
- a GUID line is a strict token (printable ASCII, no whitespace, `#`, `\` or
  `"`, 1-64 characters, compared and stored lower-case), so a crafted userinfo
  value can only ever add a GUID, never an address range.

```
# proxy_sv_guidBanFile — one token per line
0123456789abcdef0123456789abcdef
```

Commands (rcon or the dedicated console):

- `ban <clientNumber|playerName>` — the all-in-one admin command. It resolves
  the target like `mute` (slot, exact name, unique prefix, or name fragment),
  then:
  1. bans the target's **IP** through `proxy_sv_banFile` when
     `proxy_sv_enableBanFile 1`; when that is off it queues the pristine
     `addip <ip>` instead;
  2. bans the target's **`ja_guid`** when `proxy_sv_enableGuidBan 1` and the
     client sends one (a stock client has none: that is reported and the IP
     ban still happens);
  3. kicks the target with the stock `Banned.` reason.
- `addguid <guid>`, `removeguid <guid>`, `listguid` — manage the registry by
  hand (e.g. to undo a wrong `ban`, or add a value an admin collected outside
  the game).
- `reloadbans` — re-reads both ban files after a hand edit.

Enforcement happens at `GAME_CLIENT_CONNECT`, before the game sees the client:
a listed `ja_guid` is refused with `Banned.`. Like the IP list it applies to
the next connect (or the reconnect after a map change); a player already in the
game when you add their GUID is only kicked by `ban`, not by editing the file.
The reply to `ban` names what was added and why anything was skipped.

### Crash diagnostics

`proxy_sv_debugLog` turns on a trace meant to identify a player who crashes the
dedicated server. Set it at runtime with `rcon proxy_sv_debugLog 2` (or
permanently with `+set proxy_sv_debugLog 1` in the server command line) and
reproduce the crash:

- `0` (default) — off. Nothing is collected or formatted.
- `1` — suspicious events only: commands the proxy blocked (anti-cheat,
  crash guards, chat/command injection, oversized callvote), userinfo fields
  forced back to safe values, rcon attempts (password redacted), rejected
  downloads, oversized `getstatus`/`getinfo` queries and malformed client
  messages.
- `2` — everything in `1`, plus every client command with its full text and
  length, every `userinfo` update, and client connect/begin/disconnect events.

Each line records the server time (`t=`, the engine's `svs.time`), the wall
clock (`unix_ms=`), the client slot, its name and remote address where
available. Client bytes are escaped (`\n`, `\r`, non-printables as `\xNN`) so a
malicious command cannot forge log lines. Lines are written and flushed to
`proxy_debug.log` in the server's working directory *before* the command is
handed to the engine/game, so the last line survives a segmentation fault; they
are also printed to the server console (and therefore `qconsole.log` when
`logfile` is on). The rcon password is never written.

Use it only while investigating: level `2` is intentionally verbose, and a
busy server will produce a lot of lines. A typical report is the last few
`clientcmd`/`userinfo` lines before the server died, plus the client name and
IP. If the file cannot be created, the proxy says so once on the console and
keeps logging to the console only.


### TaystJK scoreboard deaths

While `proxy_sv_enable` is `1`, the proxy advertises `taystJKinfo 128`
(`TAYSTJK_INFO_SCORE_DEATHS`) in the server info and, for clients that opt in,
appends each player's death count as a 15th int to the `scores` command. That
is what [TaystJK](https://github.com/taysta/TaystJK)'s cgame uses to show an
up-to-date K/D on the tab scoreboard; the stock game module only sends 14 ints
and never advertises the key. The death count is the game's own
`ps.persistant[PERS_KILLED]`, read when the scoreboard is sent.

The deaths field is sent per client, and only to a client whose cgame
advertises it: the proxy appends the 15th int only when the recipient's
userinfo carries `taystJKcgflags` bit 0 (`TAYSTJK_CGFLAG_SCORE_DEATHS`, TaystJK
cgame builds from commit `30fc5979b`, 2026-10-23). Every other client — older
TaystJK builds, stock JKA, JA+, jaPRO — receives the pristine 14-int message,
so mixed rosters work: updated clients see K/D, older ones keep a correct
scoreboard instead of having the whole roster collapse onto one team. The
`taystJKinfo 128` server info key stays advertised because that is what tells a
capable cgame to parse the 15-int layout; cgames without support ignore it.

### Spectator team overlay

With `proxy_sv_spectatorTeamOverlay 1` (the default), a spectator who is
following a player receives the same team information the players themselves
get: name, health, armor, weapon and powerups for the followed player's team,
refreshed once per second. That is what makes
[TaystJK](https://github.com/taysta/TaystJK)'s `cg_drawTeamOverlay` (including
the bar styles 5/6) show live HP while spectating; the stock game module only
sends this data to teammates, so a spectator's overlay stays empty or keeps
stale values.

It is the stock `tinfo` message in its usual format, so it works with the
latest TaystJK cgame as shipped and with unmodified clients — nothing has to be
installed client-side. Two limits are worth knowing:

- the overlay is drawn while the spectator **follows a player** (the point of
  view the cgame uses comes from that player); in free-fly spectating the
  client hides it, which cannot be changed from the server;
- when the spectator switches to a player on the other team, that team's
  roster arrives immediately; otherwise it refreshes once per second, exactly
  like a teammate's overlay.

`proxy_sv_spectatorTeamOverlay 0` stops the feed; only the master switch
`proxy_sv_enable` and team gametypes are needed on top of it.

### Net status

With `proxy_sv_enableNetStatus 1`, the `netStatus` command prints
one table row for every connected player to the requesting client (rate-limited
to once per 500 ms, bots excluded):

```text
ping  eff    rtt   jit  fps packets/s     timeNudge snaps   rate name
---- ---- ------ ----- ---- --------- ------------- ----- ------ ---------------
   0    0    0.0   0.0   60        30 [-17.9..-10.5]    20  25000 client0
   0    0    0.0   0.0   60 ^1      100^7 [-17.9..-10.5]    20  25000 client0
   0    0    0.0   0.0   60 ^1   100^7/73 [-17.9..-10.5]    20  25000 client0
```

* **ping** — the player's ping as the game reports it on the scoreboard.
* **eff** — the ping the player actually plays at when
  [ping equalisation](#ping-equalisation) is on: `ping` plus the delay the
  server adds to their inbound moves. Without the feature (or for a player who
  is already the slowest, or serves as the cap's straggler) it matches `ping`;
  `-` for a slot with no ping reading.
* **rtt** — round-trip time: how long a message needs to travel to the
  player's game and back, in milliseconds. This is the "real" ping — the one
  the server measures itself. Lower is better; on the same machine it reads 0.
* **jit** — jitter: how much that round-trip time wobbles between messages.
  A steady line to the player shows a small number; a flaky one (wifi,
  congestion, a bad route) shows a large one. 0 means rock steady.
* **fps** — how many moves per second the player's game produces (its frame
  rate). A typical player is 30-125; a very fast PC might show 200.
* **packets/s** — how many packets per second the player's game sends, counted
  from every incoming packet (the same counter the
  [packet-rate limiter](#client-packet-rate) uses), so it also sees
  empty/duplicate packets that carry no moves. A packet bundles those moves, so
  this is how often the game flushes them: a player on `cl_maxpackets 30` sends
  ~30, while a player on the same machine (where the game skips the packet
  limiter) sends one per frame, i.e. packets/s = fps. When the player uses more
  than the limiter allows, the value turns red. With
  `proxy_sv_enableClientPpsLimit 1` the value shown is the **effective** rate —
  what the limiter lets through (200 observed with a limit of 100 reads `100`)
  — and it is red whenever the player is being limited. With the limiter off
  there is no effective rate, so the red actual rate is followed by the rate
  that would be enforced, in the normal colour: `100/73` means "sending 100,
  limited to 73". Until the first second of traffic has been measured, the
  older count of packets carrying moves is shown instead.
* **timeNudge** — the player's `cl_timeNudge` setting, which the client never
  tells the server, so it is **estimated** from the clock its moves are
  stamped with and reported as a range: the likely interval, e.g.
  `[-17.9..-10.5]` means "between -17.9 and -10.5" (true value -15 here).
  `-` means there is not enough data yet. Values are never clamped to ±30:
  a reading outside that range is evidence of a modified client. The value is
  coloured:
  - **white** when 0 is inside the range or within the configured margin of it
    (consistent with the default setting, even when the printed range excludes
    0);
  - **yellow** when the range clears 0 by the margin but is not entirely
    outside the legal clamp (the player is confidently using a non-zero
    setting);
  - **red** when the whole range is outside the client's ±30 clamp
    (`max < -30` or `min > 30`), i.e. the reading cannot come from a stock
    client.

  With `proxy_sv_voidTimeNudge` active, the column instead shows the value the
  server enforces: `0` for every player, in **red** on the players whose range
  clears 0 by the margin (their timenudge is being voided), white on the rest.
* **snaps** — how many times per second the server sends this player a view of
  the game (their `snaps` setting, capped by the server's `sv_fps`).
* **rate** — the player's bandwidth setting (bytes per second the game is
  allowed to use).
* **name** — the player.

### Time nudge neutralisation

`cl_timeNudge` is a client-side setting that shifts the clock the player's game
stamps into its moves: a negative value makes the client run "ahead" of the
server. It is never transmitted, but the [net status](#net-status) estimator
recovers it. With `proxy_sv_voidTimeNudge 1`, the proxy uses that estimate to
put the game back on the neutral clock: when the reported range **excludes 0 by
more than the configured margin** (so the player is confidently using a non-zero
setting) every usercmd's `serverTime` is shifted by the estimated setting before
the game processes it. The client keeps its own setting; the server stops
accepting the timing advantage.

Details worth knowing:

- The shift is the rounded estimate, clamped to ±30 ms — the 2003 release
  client's own `cl_timeNudge` clamp. A reading beyond that is left uncorrected
  rather than amplified.
- It engages only after two consecutive refreshed ranges clear 0 by the margin
  (about one second), because the first window after a connect can still contain
  startup artifacts, and it needs the ~5 s estimation window to settle. A range
  that contains 0, or stays within the margin of it, disengages immediately.
- The range includes a configurable margin, `proxy_sv_timeNudgeMargin`
  (default `2` ms, the historical bias floor). It absorbs the estimator's
  unobservable residual and network noise, and it is also applied to the end of
  the range facing 0: the range must clear 0 by the full margin (its minimum for
  a positive reading, its maximum for a negative one) before the setting is
  acted on or marked in the table. With the default `2`, a reading printed as
  `[0.3..6.1]` is still treated as zero, while `[-17.9..-10.5]` is acted on.
  Raising the margin makes the decision more conservative (a nudge must be
  larger to be acted on); `0` removes the zero guard and reports the statistical
  interval alone, which is the most sensitive and the most exposed to a bad
  reading.
- The applied shift moves by 1 ms per command in either direction, so engaging
  or disengaging never drops a move (a 30 ms jump would fail the game's
  `msec < 1` guard) or creates one oversized movement frame. The player's
  timeline is shifted by the same total amount either way.
- Only the server side is corrected: the player's own prediction and rendering
  still run on their shifted clock, but the game no longer processes their
  moves on it.
- While the feature is active the netStatus table's `timeNudge` column shows
  what the server enforces: `0` for every player, **red** on the players being
  voided (their estimated range clears 0 by the margin) and white on the rest (a
  player with no settled estimate keeps `-`). The estimator itself still reads
  the raw command stamps, so the red marks and the log follow the player's real
  setting.
- It needs `proxy_sv_enable 1` like every feature, but not
  `proxy_sv_enableNetStatus`.

`proxy_sv_voidTimeNudgeLog 1` logs transitions, like the packet-rate log:

```text
----- proxy-rs: timeNudge non-zero: estimate=[-17.0..-11.1] shift=-14 client=2 name="..." adr="..."
----- proxy-rs: timeNudge back to zero: estimate=[-1.2..3.1] client=2 name="..." adr="..."
```

It works on its own: with `proxy_sv_voidTimeNudge 0` it still reports the shift
the feature *would* apply, without rewriting any command. A client that stays
on the same side of zero is silent.

### Ping equalisation

A player with a low ping sees the world sooner and has their moves processed
sooner than a player with a high ping. `proxy_sv_pingEqualize` removes that
difference on the **input** side: the server delays the fast players' inbound
moves so that everyone's commands reach the game as late as the slowest
in-game player's, up to a configurable cap. The server can only add delay, so
players are pulled *up* to the slowest player's ping; the slowest player is
never made faster.

- The target is `min(cap, slowest in-game player's ping)`. With a single player
  (or a LAN-only match) the target is their own ping and nobody is delayed. A
  player slower than the cap does not raise the target: everyone else is
  pulled to the cap and that player keeps their own ping.
- The target is per game instance: with [parallel TFFA matches](#parallel-tffa-matches)
  or [parallel duels](#parallel-duels) each match equalises its own roster, so
  a slow player in one match never delays another (the main match is one
  roster; with those features off the whole server is one roster).
- `cap` is the cvar value in milliseconds, clamped to `0..=250`. The limit is
  the client's prediction window: it can only replay its last 64 usercmds, and
  beyond that its prediction freezes ("exceeded PACKET_BACKUP on commands").
  At `cl_maxpackets 125` that window is about 512 ms including the round trip,
  so 250 ms leaves margin. Do not expect values above 250 to be accepted.
- The target refreshes at most every 500 ms from the engine's ping (already an
  average), moves only when it changes by at least 10 ms, and retargets
  immediately when players join/leave/spectate or the cap changes.
- The delay is real and split like a network path. Half of it is a **view**
  delay: the server sends each padded player's snapshots with their `serverTime`
  shifted back (ramping one millisecond per snapshot, so the client's own clock
  walk follows it), so that player's whole clock — view included — lags,
  exactly as a slower link's would. The other half is an **action** delay: the server
  holds that many milliseconds of the player's commands in a queue and
  processes one held command per arriving one, so the game's state and its
  `ps.commandTime` are genuinely behind. Client prediction keeps working
  because the state and its clock agree; shifting only the command timestamps
  would make the client replay moves the server had already applied (the first
  attempt did, and a real client felt it immediately).
- Only the action half is paid for out of the client's 64-command prediction
  buffer, so it is capped at `48 x the player's command interval - 50 ms` and
  the view half takes the rest. That keeps a 500-commands-per-second client
  (whose 64-frame buffer is only 128 ms) inside its ring; without the split,
  the lagometer flashes "Connection Interrupted".
- The queue depth is the action half rounded to the command interval, and it
  moves at most one command per 100 ms: engaging or disengaging skips (or
  catches up) one command at a time, never a burst. Setting
  `proxy_sv_pingEqualize 0` drains the queue and removes the view shift;
  `proxy_sv_enable 0` detaches the hook layer and drops the queues, as with
  every feature behind the master switch.
- Only the **input** path is equalised. Snapshots are still sent to each player
  as soon as their bandwidth allows, so a low-ping player's view stays fresher
  than a natural high-pinger's; the equaliser does not hide that difference.
- The server-side scoreboard ping (`ps.ping`) is overwritten with the effective
  value for every delayed player, so the `scores` string and the end-of-game
  ping log report it. The stock cgame has its scoreboard ping column commented
  out, so the number is visible on clients/mods that render it; the
  [net status](#net-status) table's `eff` column always shows it, and
  `status`/rcon `status` keep the real engine ping.
- Spectators, connecting clients and bots are never delayed. A localhost/LAN
  player whose measured ping rounds to 0 is a player like the others and is
  delayed too (their 0 reading is not a missing one).
- It needs `proxy_sv_enable 1` like every feature, but not
  `proxy_sv_enableNetStatus`.

`proxy_sv_pingEqualizeLog 1` logs target changes and per-player
engage/release transitions; `2` adds a once-per-second per-player diagnostic
line (`view`/`action` split, queue depth, command interval, applied delay):

```text
----- proxy-rs: pingEqualize target=110 (slowest client=3 ping=180 capped)
----- proxy-rs: pingEqualize client=0 delay=75 ping=20 target=95
----- proxy-rs: pingEqualize client=0 delay=0 (released)
```

It works on its own: with `proxy_sv_pingEqualize 0` it previews what the
maximum supported cap would apply (the lines carry a `(preview)` suffix)
without rewriting any command. The per-player engage line reports the target
delay; the release line follows once the delay has actually ramped to zero.

### Client packet rate

`proxy_sv_enableClientPpsLimit 1` activates the per-client incoming packet-rate
limiter. The maximum allowed pps is computed per client from their **estimated
FPS** and the global ceiling:

```text
limit = max over f in FPS-margin ..= FPS+margin of
            min(f / ceil(f / proxy_sv_globalMaxPps), proxy_sv_globalMaxPps)
        + tolerance
```

The FPS estimate is uncertain, so the formula is evaluated over a band and the
**highest** result is used; the uncertainty can only raise the limit, never
lower it. The half-width of that band is `proxy_sv_clientPpsFpsMargin`
(default `2` FPS, the historical fixed value; `0` uses the measured FPS
alone). `proxy_sv_clientPpsTolerance` (default `1`) is then added **after** the
ceiling: it is the slack between the derived limit and what a legitimate client
actually sends. With the defaults, a derived limit of `100` accepts `101`
packets/s, and a client whose FPS is measured at `98` is accepted at `101` too
(the ±2 band lifts `98` to the `100` ceiling, the tolerance covers the last
packet). Set it to `0` to enforce the exact limit. This makes the accepted rate
an exact `1/K` fraction of the client's rate (`K = ceil(f / globalMaxPps)`) plus
the fixed slack, so the eviction pattern is a clean "drop one out of every K
packets":

| FPS | global max | samples | limit |
|---|---|---|---|
| 60 | 100 | 58..62 → 58..62 | 63 |
| 100 | 100 | 98..102 → 98,99,100,50,51 | 101 |
| 144 | 100 | 142..146 → 71,71,72,72,73 | 74 |
| 250 | 100 | 248..252 → 82,83,83,83,84 | 85 |

The FPS is computed by the same function as the netStatus table
(`netstatus_est::fps_pps`), so both agree. `proxy_sv_globalMaxPps 0` removes
the ceiling and the highest sample (`FPS + margin`) is used; if the FPS is not
yet trustworthy, only the global ceiling plus the tolerance is enforced (and
`0` there means fail open). Raising `proxy_sv_clientPpsFpsMargin` makes the
limiter more tolerant of
a bad FPS reading (a higher limit); lowering it tightens the limit.

The netStatus table renders the same verdict: its `packets/s` cell comes from
this counter (all incoming packets, not only packets carrying moves) and an
over-limit client is red. With this feature on the cell shows the **effective**
rate the limiter lets through (200 observed with a limit of 100 reads `100`,
red); with it off there is no effective rate, so the limit follows in the
default colour (`100/73`, only `100` red), showing what would be enforced
without pretending it is. The counter runs while either this feature or
`proxy_sv_enableNetStatus` is on; packets are only actually dropped when this
feature is on.

A stock client sends at most one packet per generated usercmd (one per rendered
frame; `cl_maxpackets` can only make it send fewer), so a client sending more
packets than its frame rate can explain — duplicated/empty packets — is the
shape this catches. Genuinely new usercmds raise the measured FPS and therefore
the limit; limiting the command rate itself is a separate concern.

- The rate is measured over one-second windows and the limit follows the
  client's FPS refreshed once a second. Until the client's command stream
  covers a full window (`< 0.9 s`, e.g. just connected), the FPS is not
  trusted; only the global ceiling applies, and with no ceiling the limiter
  fails open.
- A client inside its limit is never touched. Above it, the excess is dropped
  **evenly through the next second**: with a limit of 63 and a client sending
  100, the proxy accepts 63 and drops 37 interleaved (about two accepted, one
  dropped), never "the last 37".
- The first second after a connect (and after a 2 s silence) is measurement
  only, so handshake/reconnect bursts are not filtered.
- Being dropped is exactly a lost UDP packet to the engine, so the netchan and
  the client's `cl_packetdup` redundancy handle it like any other loss.
- The feature does not require `proxy_sv_enableNetStatus`; it uses the same
  per-usercmd feed internally for the FPS estimate.

With `proxy_sv_clientPpsLog 1`, the server logs **transitions** for each client,
not every second:

- one line when the client is first seen above its limit;
- one line when a completed window brings it back under;
- another line if it starts again.

A client that stays on the same side of its limit is silent.

```text
----- proxy-rs: pps over limit: rate=100 limit=62 fps=60 window_ms=1000 client=2 name="..." adr="..."
----- proxy-rs: pps back under limit: rate=40 limit=62 fps=60 window_ms=1000 client=2 name="..." adr="..."
```

The log works on its own: it keeps the packet accounting and the FPS feed
running without `proxy_sv_enableClientPpsLimit`, so it reports the verdict the
limiter *would* apply (the same one the netStatus table shows). While the cvar
is `0` no transition state is kept, so enabling it reports the next over-limit
window. `proxy_sv_enable 0` detaches the hook, so the whole feature is off with
the master switch.

### Anti-macro guard

`proxy_sv_antiMacro` (default `0`, off) targets config-file macros that produce
input a hand cannot: a movement axis, the view, or the attack button reversing
faster than a person can. Two examples it is aimed at are the scripted ground
strafe (A/D alternation every few commands, which feeds `PM_Accelerate` a fresh
`wishdir` each frame) and the turn-key view wiggle used against the saber's
per-frame position update.

The server never sees "both keys held": `CL_CreateCmd` sums the movement keys
before sending, so `+moveleft` with `+moveright` arrives as `rightmove == 0`.
What it does see is the sum's **sign changing between consecutive commands**.
That is the signal the guard watches, on `forwardmove`, `rightmove`, `upmove`,
the `yaw`/`pitch` deltas and the attack/alt-attack bits.

The unit is a **burst**, not a time window: reversals are chained into a *run*
while the gap to the previous one is at most 200 ms, and a longer gap starts a
new run. This matters because a bind is usually a fixed sequence — six holds,
five reversals, then a human gap until the key is pressed again. A window that
spans those gaps averages the burst away; a run does not.

Within a run, two independent tests are used:

- **rate** — the mean interval is shorter than a hand can sustain: at most 3
  **commands** for a movement axis (the acceleration payoff is per command), 65
  **ms** for the view (≈15 reversals/s) or 60 ms for the attack button. Four
  reversals are enough: three frame-exact intervals is already far beyond a hand,
  and randomising the wait counts changes neither the mean nor the payoff. A
  mouse can be wiggled faster than two turn keys can be mashed, so the view rate
  test also requires the run to look like a **held key**: the mean per-command
  step must reach 75 % of the peak (a held key is full-speed every command, a
  mouse wiggle accelerates and decelerates), and the run must swing at least 2°
  between reversals.
- **spread** — after four reversals, the hold durations are confined to a range
  of at most 10 **ms**. That is what a config `wait` produces at *any* rate and
  on any channel (it replays an exact frame count, so its hold time is exact); a
  hand's timing jitters by more than that. The range is measured in time rather
  than commands, because at the stock 85 fps a hand's jitter is under one
  command.

Once a channel has fired it stays **wary** for 3 s: the next burst fires after
only three reversals, so repeated presses are neutralised earlier and earlier.

The rate, spread and view-shape thresholds are configurable; their defaults are
the calibration above, so an untouched config behaves exactly as described:

| cvar | default | controls |
|---|---|---|
| `proxy_sv_antiMacroMinReversals` | 4 | reversals needed for a rate verdict (the main false-positive brake) |
| `proxy_sv_antiMacroAxisMaxMeanCmds` | 3 | movement: maximum mean interval in commands |
| `proxy_sv_antiMacroViewMaxMeanMs` | 65 | view: maximum mean interval in milliseconds |
| `proxy_sv_antiMacroAttackMaxMeanMs` | 60 | attack: maximum mean interval in milliseconds |
| `proxy_sv_antiMacroMaxHoldSpreadMs` | 10 | maximum hold spread in milliseconds (the `wait` signature) |
| `proxy_sv_antiMacroViewStepPercent` | 75 | minimum mean/peak step percentage (held-key shape) |
| `proxy_sv_antiMacroViewMinSwing` | 364 | minimum swing in `ANGLE2SHORT` units (≈2°) |

For the maximum-interval and spread thresholds, lowering the value makes the
guard stricter and raising it more tolerant; `proxy_sv_antiMacroMinReversals`
works the other way round (higher is stricter).
`proxy_sv_antiMacroViewStepPercent 0` and `proxy_sv_antiMacroViewMinSwing 0`
disable their respective view-shape gate. Values are clamped to ranges where the
tests still have a defined meaning (for example,
`proxy_sv_antiMacroMinReversals` is at least 1). The run structure (200 ms
chaining gap, 400 ms release), the wary shortcut, the hold count floors and the
noise floors are fixed.

Amplitude alone is not a verdict: at 200 fps the stock `cl_yawspeed 140` turns
0.7° per command for a hand and a macro alike, and a movement axis is `±127`
(run) or `46` (walk) either way. The view test does use a **2° swing floor**
(below it the oscillation is negligible and dominated by the 0.2° noise floor)
and the **shape** of the step over the run (the held-key bang-bang profile
above), but never the size as a positive signal.

The view verdict is **report-only by default**: `yaw`/`pitch` are observed and
logged but not frozen unless `proxy_sv_antiMacroView 1`. A hand can wiggle a
mouse faster and more regularly than it can mash turn keys, and the wire cannot
always separate that from a scripted key wiggle, so the default leaves the view
alone. Movement and attack are still frozen by `proxy_sv_antiMacro`.

Frozen means *held*, not zeroed: the command keeps the value of the last
command before the run, so the player keeps moving in the direction they already
chose while the reversal (and its acceleration or wiggle) stops. The guard keeps
reading the raw command, so a script that keeps reversing stays locked, and the
lock is released 400 ms after the last reversal. Nothing is sent to the player.

`proxy_sv_antiMacroLog 1` writes lock and release transitions to the server
console and works without the guard being enabled, so an operator can check the
thresholds against their own players before freezing anything. `2` adds the
figures of a locked channel; `3` adds every channel with a run, which is the
diagnostic mode:

```text
jampgame-proxy-rs: antiMacro client=2 name="..." adr="..." yaw locked
jampgame-proxy-rs: antiMacro debug client=2 name="..." adr="..." cmds=6041 yaw rev=4 mean=55ms/11cmd holds=11..11 holdms=55..55 step=127..127 swing=6deg locked=1
```

`cmds` proves the command feed is alive, `rev` counts reversals in the run,
`mean` is the mean interval, `holds` the shortest/longest hold in commands,
`holdms` the same range in milliseconds (the spread test runs on this), `step`
the mean/peak per-command view step (the key-shape test runs on this) and
`swing` the view swing in degrees. A `locked` transition is the verdict; with
`proxy_sv_antiMacroView 0` a view lock means "would freeze", not "froze".

Not covered: a single aim snap (one large angle jump is not a reversal), attack
timing that stays inside the game's own `weaponTime` gate, and a script that both
randomises its waits widely *and* runs at hand speed (it then looks like a hand
in both tests, and is correspondingly weaker).

### FOV cap

`proxy_sv_maxFov` (default `0`, off) caps the `cg_fov` value a client can
benefit from. Stock Jedi Academy never sends `cg_fov` to the server — it is a
cgame-only cvar — so the proxy cannot see who raised it. Instead it caps what
every viewer receives. A player outside the view frustum that corresponds to
the cap is hidden for that viewer; a client running a larger `cg_fov` sees no
more players than one at the cap, and the extra field is empty. Legitimate
values below the cap are unaffected, and the viewer's own entity is never
touched. The cap applies only to clients actually in the game: a free or
following spectator is never affected, and spectator entities are never
hidden. The test uses both the horizontal and vertical FOV, so looking up or
down does not hide players that are still on screen; above 45° of pitch the cap
pauses entirely, because the client's third-person camera pitch then diverges
too far from the server's aim for the server to know what is on screen.

`cg_fov` is not the rendered horizontal angle on modern clients: OpenJK and
TaystJK default to `cg_fovAspectAdjust 1`, which widens it for the screen
aspect (`fov_x = 2*atan(tan(cg_fov/2) * 0.75 * aspect)`). `proxy_sv_maxFov` is
therefore converted with `proxy_sv_maxFovAspect` (default 16:9) before the
frustum test, so `proxy_sv_maxFov 100` still covers `cg_fov 97` on a 16:9 screen
(where `cg_fov 97` renders as about 113°). Set it to `1.3333334` for 4:3
clients or stock behaviour, and to the actual aspect for ultrawide screens
(e.g. `2.3333334` for 21:9).

Third person matters too: the client renders from a camera up to
`cg_thirdPersonRange` (default 100) behind the player, so a close target at
the screen edge has a smaller bearing from the camera than from the player's
eye. `proxy_sv_maxFovCameraRange` (default `100`) shifts the test point back by
that many world units, which keeps close edge targets visible in third person,
and the frustum test uses the camera's pitch as well as its yaw;
set it to `0` for a first-person-strict server, or raise it if your players use
a larger `cg_thirdPersonRange`.

The test is not based on the player's feet coordinate alone. It samples the
whole body box from the game's own bounds (`{-15,-15,-24}` to `{15,15,40}`), so
a player whose feet are just off screen but whose head or side is still visible
stays visible. For a drawn, non-thrown saber it also samples the blade from hilt
to tip, using the server-side blade position: a saber reaching into the screen
comes into view with the player instead of popping in later. A corpse and a
thrown saber are tested on the body only.

`proxy_sv_maxFovMargin` (default `0`, off) enlarges the visible volume by that
many world units on every side, so a player whose body or saber is just outside
the cap still stays visible near the border. It is a distance, not an angle:
`32` means roughly one player width. The exact frustum (no margin) is the
cheapest and strictest setting; raise it if edge contacts still feel abrupt.

Hiding is instant: the player entity is marked `EF_NODRAW` for that viewer, so
cgame's `CG_Player` returns at the top instead of fading. The entity stays in
the snapshot, so its server events (footsteps, weapon/force sounds) still fire
at the true position. A per-viewer mind-trick bit and a 1% model scale remain
as layers for a client that ignores `EF_NODRAW`. `iModelScale` only scales the
model and its hand bolts, not the client-side saber blade length, so a drawn
saber is also marked `saberHolstered = 2` (hidden) and its native hum is
replaced by `s.loopSound` at the hilt's own sound index:

- walking/running footsteps (`EV_FOOTSTEP`, surface-aware) still play at the
  true position;
- the saber hum, swings, hits and unholsters still play (the hum is the
  entity loop at the hilt's own sound index, so a client that turns
  `cg_ambientSounds` off hears no entity loops at all, as with any other loop);
- a **thrown** saber is left visible and audible as-is.

The per-viewer changes are reverted immediately after the engine copies that
viewer's snapshot, so the server's shared game state is never left modified.

Two limits are worth knowing:

- a viewer with **Force Sight** active bypasses the stock mind-trick check; the
  entity is still `EF_NODRAW`, so nothing is drawn, and the 1% scale is there
  for a client that strips NODRAW too;
- a determined custom client can strip `EF_NODRAW`, ignore the mind-trick bit
  and normalise the model scale; removing the player entity from the packet
  would stop that, but it would also remove the client-side footsteps and saber
  hum;
- the replacement hum is an entity loop: TaystJK/OpenJK's `CG_EntityEffects`
  plays it even for `NODRAW`, but the stock 1.01 cgame skips loop sounds on
  `NODRAW`, so a stock client would lose the replaced hum (it never had the
  mind-trick instant hide either).

Set it at startup or at runtime:

```text
seta proxy_sv_maxFov 100
seta proxy_sv_maxFovMargin 32
```

or `rcon proxy_sv_maxFov 100`. Like every proxy feature it needs
`proxy_sv_enable 1`.

### Anti-wallhack

`proxy_sv_antiWallHack` (default `0`, off) hides a player from a viewer when
nothing of that player can be seen: the proxy traces a line from the viewer's
camera to every sample point of the player's body box and drawn saber, and if
all of them meet solid geometry the player is hidden for that snapshot. The
stock client never reports a wallhack, so — like the FOV cap — the proxy
removes what the cheat would read rather than trying to detect it. A wallhack
therefore shows empty space behind walls; a normal player sees no change.

The test uses the same sample points as the FOV cap: the centre and eight
corners of the game's body box (`{-15,-15,-24}` to `{15,15,40}`), plus hilt,
middle and tip of every active blade of a drawn, non-thrown saber. A player
whose head, side or blade is still visible therefore stays visible even when
their feet coordinate is behind cover. The trace uses `MASK_OPAQUE`, so solid
geometry (including brush movers such as doors), opaque liquids and terrain
block the view while water and non-opaque contents do not. It ignores the
viewer's own body.

The two visibility features compose. With only `proxy_sv_antiWallHack`, a
player behind a wall is hidden wherever they are; with both features on, a
player must be **inside the FOV cap and in line of sight** to be sent. A
viewer using Force Sight (`FP_SEE`, a stock power that intentionally shows
players through walls) is left alone, and so are bots and spectators.

`proxy_sv_antiWallHackMargin` (default `0`, off) grows the sampled body box by
that many world units on every side, so a player whose silhouette is partly
past the cover edge stays visible. It is a distance, not an angle; `8`–`16`
softens most edge contacts, `0` is the cheapest and strictest setting.

`proxy_sv_antiWallHackCameraRange` (default `100`) is the **maximum**
third-person camera setback, exactly like `proxy_sv_maxFovCameraRange`: the
client renders from up to `cg_thirdPersonRange` behind the player, so a trace
from the eye alone would hide players around a corner the client can still
see. When something is behind the player, the client does not keep the full
range: it traces its `±4`-unit camera box from the eye to the ideal location
and stops at the first hit (`cg_view.c:393-405`). The proxy performs the same
camera-collision trace with `MASK_CAMERACLIP` and uses its hit point, so a
camera that would sit inside a wall is pulled in to where the client's camera
really is. Set the cvar to `0` for a first-person-strict server, or raise it if
your players use a larger `cg_thirdPersonRange`. A camera trace that starts
inside solid geometry falls back to the eye rather than blanking the stream.

Hiding uses the FOV cap's path: `EF_NODRAW` (instant), the viewer's mind-trick
bit, a 1 % model scale and a hidden drawn blade, with the hum moved to
`s.loopSound`. The player entity stays in the snapshot, so footsteps, swings,
hits and the saber hum still play at the true position, and the shared game
state is restored immediately after the engine copies that viewer's snapshot.
A **thrown** saber is left visible and audible as-is. The same documented
limits as the FOV cap apply: a custom client that strips `EF_NODRAW` and
normalises the scale can still draw the entity, and the stock 1.01 cgame skips
entity loop sounds on `EF_NODRAW`.

Set it at startup or at runtime:

```text
seta proxy_sv_antiWallHack 1
seta proxy_sv_antiWallHackMargin 8
seta proxy_sv_antiWallHackCameraRange 100
```

or `rcon proxy_sv_antiWallHack 1`. Like every proxy feature it needs
`proxy_sv_enable 1`.

### Team lock

`proxy_sv_lockTeamsAfterXSecs` is the grace delay, in seconds, before a round's
teams lock (default `0`, off). When a round starts (map load or `map_restart`),
teams stay open for that many seconds so players can still join. If a player
joins a team in an instance during the window, that instance is **not** locked
for the round. If nobody joins, the roster is locked when the window expires:
each team is capped at its current size, provided the roster is even at that
moment (a `2 vs 2` locks at 2; an uneven `2 vs 3` is left alone). A cap is a
reservation: it does not shrink when players leave, so the freed slots stay
open for the same team. A join to a full, locked team is refused with a message
(an admin's `forceteam` is subject to the same cap while the lock is active).
`0` disables the feature entirely. This cvar replaces the former
`proxy_sv_lockTeams` minimum-team-size setting; old configs need the new name.

With `proxy_parallel_tffas_enable 1` the lock runs **per instance**: each match
times its own window from its own start, is snapshotted against its own roster,
and a join in one match cancels only that match's lock; a join is checked
against the caps of the match the player belongs to. A match created after the
round started starts its own window when it is created, instead of waiting for
the next round. Without parallel TFFA the whole server is the one (main)
instance.

### Per-team-size rules

`proxy_sv_teamSizeRules` overrides the limits for the size the round actually
started at. Rules are separated by spaces/commas and defined as
`size:timelimit:fraglimit:capturelimit`; an empty (or `-`) limit is left
untouched:

```text
set proxy_sv_teamSizeRules "2:20:30:5,3:15:40:0"
```

A round with no exact rule falls back to the nearest *smaller* defined size
(5 vs 5 → 4 vs 4 → 3 vs 3 → …). A roster below every defined size (e.g. 1 vs 1
with rules starting at 2) has no rule, so the server's original
`timelimit`/`fraglimit`/`capturelimit` values are restored. The effective rule
is reconciled every frame, so the limits adapt when the roster changes mid-match
(e.g. a game that becomes 2 vs 2 adopts the 2 vs 2 rules, and dropping back
below the smallest rule restores the server limits); they are only rewritten
when the effective decision actually changes. This works whether or not
`proxy_sv_lockTeamsAfterXSecs` is enabled.

With parallel TFFA matches, the rule follows each match's own roster: a
populated `N vs N` match applies the rule for `N` to **that match's**
`timelimit`/`fraglimit`, so two 2 vs 2 matches and a 3 vs 3 match can each run
with their own limits. Empty/spectator-only matches are skipped, and an uneven
match keeps its current rule. The rule is written only when it changes, so an
in-match `rcon`/`callvote` choice survives while the roster size stays the same;
when it does change, the match's players and watchers get a printed line with
the new limits (e.g. `TFFA 1: size rules updated (2 vs 2) - timelimit 9,
fraglimit 90.`; `size rules cleared` when no rule applies);
dropping below every defined size restores that match's limits from its
creation. `capturelimit` does not apply to `GT_TEAM`. Nothing global is written
while instancing is on: the server `timelimit`/`fraglimit` are ignored
(D-035) and a rule no longer ends the whole map. With instancing off, or a
gametype other than `GT_TEAM`, the original whole-server behaviour above
applies.

### Parallel TFFA matches

With `proxy_parallel_tffas_enable 1` (GT_TEAM only), players self-organize into
parallel matches on the same map: `tffa_create` opens a match, puts the
creator on its smaller side (red when it is empty) and joins it. There is no
match list and no join command: to enter another match, spectate one of its
players (the game's own `follow`/`follownext`) and type `/team red` or
`/team blue` (or `team free`) — you are moved there as a spectator and put on
the chosen team. To return to the main game, follow one of its players and
join a team the same way.
`tffa_create <password>` opens a **password-protected** match. A password only
gates joining a team (`/team red|blue`, `team free`): **anyone can spectate a
protected match without it**. A player who wants to play registers the
password once with `tffa_password <password>` — before following the match's
player or while spectating it — and their next `/team red|blue` there uses it.
Passwords are case-sensitive, up to 32 characters, and are never written to
the proxy log.
`tffa_create` works while playing: it moves the player to spectator first
(their character is killed), then opens and joins the match. A created match
with nobody in game there (everyone left or went spectator) closes itself; the
main game always stays. Auto team picks (`team free`, the client's
auto-join, `g_teamAutoJoin`) balance the match being joined rather than
the whole server, so one match's sides stay even.
Spectating follows the same rule: a spectator who watches a player of another
match (the game's own `follow`/`follownext`) and then types `/team red` or
`/team blue` joins **that** match, not the one they were
assigned to — they are moved there as a spectator first and then put on the
chosen team. A password-protected match refuses the team join until its
password is registered with `tffa_password`; spectating it stays open.
Each match is isolated: cross-match damage is
dropped, cross-match players (and their projectiles, sabers, kill feed, sounds
and effects — including landing and splash puffs) are hidden from snapshots, and
the scoreboard lists all matches' players — so
you can see who is where — with the other matches' players grouped as
spectators and the red/blue header plus each player's score taken from the
viewer's own match. Global chat is server-wide; team chat (`say_team`) stays
inside its own match, so blue in main cannot talk to blue in a created match.
Spectator chat is the exception: every spectator is on the same team, so a
spectator's `say_team` reaches the spectators of every match (how people
watching different games talk to each other). The stock join notice
(`X joined the red team`, a big centre print) stays inside the match it
announces too: joining another match does not interrupt yours, while your own
match still sees its players join, leave to spectator and come back. Each match
has its own rules: the server's global `fraglimit`/`timelimit` are ignored
while parallel TFFA is on (D-035), so a new match starts unlimited (`0/0`) with
its own clock, started by its first playing player — a main slot nobody plays
in does not start it, and the clock runs whether or not a time limit is set,
because it is also the time the client shows. An admin can change them
inside a match with `rcon fraglimit <n>`, `rcon timelimit <n>` or
`rcon map_restart`; the command applies only to the match the admin is in or
watching. From the server console, `fraglimit`/`timelimit` still change the
global cvars (which parallel TFFA ignores — useful when the feature is off),
and `map_restart` is the real whole-map restart. Players can use
`callvote fraglimit <n>`, `callvote timelimit <n>` and `callvote map_restart`:
the stock vote box is shown only to that match's players and watchers, only
their votes count (30 s window, a majority of the match's playing players —
bots and spectators do not count), and the result applies to that match. Other
votes (`map`, `kick`, …) stay global.
The stock client follows each player's own match: the HUD timer counts that
match's elapsed time, and the 5-min/1-min and one-frag announcers use that
match's limits (`cg.time - cgs.levelStartTime`, `cgs.timelimit`,
`cgs.fraglimit`, sent per viewer). The stock client has no "time left" field —
it shows elapsed time plus the announcers; a real countdown needs a client mod.
When a match hits its fraglimit or its own time limit, it keeps playing for one
second with its damage void — the base game's fraglimit delay, so the last kill
is not followed by an instant teleport — and then enters its **own
intermission**: its players and watchers stay in it, the stock intermission
scoreboard opens with the final tallies, and everyone readies with the normal
attack/use key (five-second minimum, exit when all are ready, or ten seconds
after the first ready). When that ends, only this match restarts: its tallies
and clock reset, its players respawn and (for a created match) its doors and
items are rebuilt. The other matches are never affected. A match tied at its
own time limit keeps playing (sudden death) until a frag separates the teams.
The main slot is an instance too: it enters the same intermission and restarts
itself (scores and respawn only — its world is the real map), so a
fraglimit/timelimit on main no longer reloads the map. The server's global
`fraglimit`/`timelimit` are ignored while parallel TFFA is on (D-035): they
never end the map, never push an untied match into sudden death and never give
a match a limit. Only a match's own limit ends it; a real map change
(`rcon map`/`nextmap` from the console) still rotates the map.
A real `map_restart`/map change still keeps the matches open: every player
reconnects into the match and team they were in (with its doors and triggers
rebuilt) and the scores start from zero. A full map change starts everyone in
the main game.
`proxy_sv_lockTeamsAfterXSecs` works per match while TFFA is on: each instance
runs its own window from its own start, is evaluated against its own roster and
a join cancels only its own lock (see [Team lock](#team-lock)).
`proxy_sv_teamSizeRules`
follows each match's own team size: a rule for `N` applies to every populated
`N vs N` match separately, so different instances can run different limits (see
[Per-team-size rules](#per-team-size-rules)); it no longer writes the global
limits, which parallel TFFA ignores anyway (D-035).
HUD team scores stay
global (per-match HUD would need a client mod). Setting
`proxy_parallel_tffas_enable` back to `0` closes every created match: its players are moved to spectator
with a message explaining why, the map's per-match copies go away, and
everyone keeps playing in the main game, whose score is kept instead of
being reset.

**The world is per match.** Doors, plats, elevators, buttons, triggers and map
items are duplicated for every match, so a door opened in one match is open only
there, a trigger fires only for its own match's players, and an item taken in one
match is still lying there in the others. The duplicate set is created with the
match (the map is measured at level start) and given back when it closes.
Entities the game creates *while the map runs* — a touch-openable door's trigger,
an asteroid field's rocks, a dropped weapon, a script's spawn — are attributed to
the match whose code created them, and the questions a match's world entities ask
about the world (collision, touch, `targetname` chains, blast radius and box
queries) see only their own match's copies plus everything shared: spawn points,
lights, static models and a player's own projectiles stay as they were. Spawn
points are shared, but a match picks among them without counting another match's
players: its spawn-in never runs out of spots because other matches are full, so
it never drops its players on top of each other. A map
whose interactive entities cannot be duplicated (an NPC or vehicle actor among
them) takes no parallel matches at all, and `tffa_create` is refused with a
message when the map's remaining entity slots cannot hold another whole set —
coverage is never traded for match count.

### Team shuffle

With `proxy_sv_teamShuffle 1`, any player may call
`callvote shuffle <players per team>` on a team gametype (`GT_TEAM` or
`GT_CTF`). The vote is a normal yes/no vote; when it passes, everyone is sent
to spectator and a 30-second window starts. A centre MOTD stays on screen for
the whole window — title, `/ready` invitation, team limit, ready count and a
live countdown — and a console line also invites players to type `/ready`;
only the players who do (and are still connected) are placed. The proxy's join
notice lists the vote when the feature is on.

Each game gets two equally sized teams, never larger than the vote's number
and never smaller than `proxy_sv_teamShuffleMinTeamSize` (default `2`, so no
1v1 is created). The largest even number of ready players is placed — an odd
one leaves exactly one spectator — using the fewest games and keeping the team
sizes as close together as possible. For example, with a team size of `4`:

| Ready | Games |
|-------|-------|
| 20    | 4v4, 3v3, 3v3 |
| 15    | 4v4, 3v3 (one spectator) |
| 12    | 3v3, 3v3 |
| 6     | 3v3 |
| 3     | none (minimum is 2v2), everyone spectates |

With `proxy_parallel_tffas_enable 1` the games use the main slot plus as many
created TFFA matches as needed (bounded by
`proxy_parallel_tffas_maxMatches` and the map's per-instance world capacity);
without it only the main game is filled, `20 ready → one 4v4`, and the rest
stay spectators. A shuffle starts everyone from a clean slate: scores, match
passwords and remembered rosters are dropped, and a player who joined a team
during the ready window is put back in spectator before the placement.

With `proxy_parallel_duels_enable 1` (`GT_DUEL` only), the map runs several
1v1 duels at once. Every connected player (and bot) is willing by default and
is shuffled into courts: court 1 plays in the main world, the others in
their own instance, so courts neither see, hit, hear nor collide with each
other. While only one willing player is online, that player waits in the arena
as in regular duel (they spawn and can warm up on the map until a partner
arrives), and the first round forms as soon as a second player joins. Each
court plays one duel to the server's `fraglimit`; the round ends
when every court is decided, the stock intermission shows the board, and a real
`map_restart` carries the ladder into the next round: winners move up a court,
losers move down, the top winner and bottom loser stay, and with an odd roster
(or a map that cannot host every court) the bench is a FIFO queue — one in, one
out per round; players who join later enter the queue and the ladder opens
more courts at the next round, up to what the map can host. Standings are kept for the whole ladder and shown as W/L on the
scoreboard, sorted by court with the bench last; each viewer also gets their
own court's duelist HUD and top score. The first player to `duel_fraglimit`
duel wins is champion, then a fresh ladder starts (`0` = endless).
A round's own `timelimit` (in minutes) decides unfinished courts by health +
shield (random on an exact tie); `fraglimit 0` removes the per-duel kill limit and
`timelimit 0` the round cap. A player who disconnects or explicitly uses `/team spectator`
mid-duel gives the opponent a walkover; everyone else stays in the ladder. When
a leaver shrinks the roster to an odd count, the ladder compacts: the
highest-ranked survivors keep their courts and the lowest-ranked player takes
the bench (a winner is never benched while a lower court keeps playing).
Opted-out spectators are marked `(Spec)` on the scoreboard, bench players
`(Bench)` and court players `(Duel N)`. The
stock repeating time-limit notice is replaced by one round-level message. A voted or rcon `map_restart` is an
admin restart — the ladder starts over with a fresh shuffle — while the proxy's
own round restart carries the ladder. Setting the cvar back to `0` returns
everyone to spectator and hands the map back to the stock duel tournament.
A full map change always starts a fresh ladder. The stock duel's automatic
pull-in, its global duelist/health configstrings and its own intermission/
win-limit handling are suppressed while the ladder runs, except that the pull
still spawns the one player waiting alone. Players cannot join a court with
`team free` (the ladder assigns courts); the lone waiting player is the only
one let into the arena that way.

### Server-side demos

The proxy can record the server's own demo stream, so a match can be reviewed
without a player having recorded it client-side. The view is the followed
player's POV (not a free camera): the lowest human player of the instance, in
the world and not spectating. A player leaving, joining spectators or moving to
another match switches the POV inside the same file; an empty instance closes
it and repopulation starts a new segment. All demo cvars default to off: a
server that does not opt in has no listener, no maintenance thread and no demo
files.

`proxy_sv_enableDemoRecord 1` writes one `.dm_26` file per instance:

- `main` for non-instanced gametypes, `tffa<N>` per parallel TFFA match and
  `duel<N>` per parallel duel court (`N` is 1-based; `tffa1` is the main slot's
  match);
- a segment ends with the `-1/-1` terminator and a new number starts after a
  map change, a `map_restart`, an empty instance, the size guard or a
  free-space pause.

Each file carries the instance's own players, entities, configstrings and the
game's own TAB scoreboard (stock 14-int layout), plus broadcast chat only
(never team chat, private `tell` or per-client `print`). A TFFA match's stream
also carries its own timer and limits (`CS_LEVEL_START_TIME`, the match's
`timelimit`/`fraglimit` in `CS_SERVERINFO`, and `CS_INTERMISSION`), so playback
shows the instance's clock and announcers rather than the map's. At the end of a
game the recorder keeps the intermission for a few seconds so the final scores
are in the demo, then closes the files.

#### Demo cvars

| cvar | default | meaning |
| --- | --- | --- |
| `proxy_sv_enableDemoRecord` | `0` | record server-side demos |
| `proxy_sv_demoDir` | `demos` | output directory (relative to the server process or absolute) |
| `proxy_sv_enableHttp` | `0` | start the built-in HTTP listener |
| `proxy_sv_httpBind` | `127.0.0.1` | listener bind address |
| `proxy_sv_httpPort` | `8090` | listener port |
| `proxy_sv_enableDemoDownload` | `0` | enable the demo routes and the join-time download hint |
| `proxy_sv_demoUrl` | (empty) | public base for links; empty uses `http://<httpBind>:<httpPort>` (wildcard bind shown as `127.0.0.1`) |
| `proxy_sv_demoRetentionHours` | `24` | delete matching files older than N hours at game boundaries; `0` = keep forever |
| `proxy_sv_demoMaxFileMB` | `128` | rotate a segment at this size; `0` = no cap |
| `proxy_sv_demoMinFreeMB` | `512` | pause recording while the demo filesystem has less free space; `0` = off |
| `proxy_sv_demoIntermissionSecs` | `3` | seconds of intermission to record before closing and announcing; `0` = immediately |

All proxy cvars need `proxy_sv_enable 1` (the default). A minimal config:

```cfg
set proxy_sv_enableDemoRecord 1
set proxy_sv_demoDir demos
set proxy_sv_enableHttp 1
set proxy_sv_httpBind 0.0.0.0
set proxy_sv_httpPort 8090
set proxy_sv_enableDemoDownload 1
set proxy_sv_demoUrl "https://demos.example.com"
```

`proxy_sv_demoUrl` must be set from a config file, not typed at the console:
the engine treats `//` as a comment and truncates the value to `http:`.

#### HTTP server

The proxy hosts the server itself; there is no external-hosting mode.
`proxy_sv_enableHttp 1` and `proxy_sv_enableDemoDownload 1` start a listener on
`proxy_sv_httpBind:proxy_sv_httpPort` (default `127.0.0.1:8090`). With either
download switch off there is no route and the listener is stopped entirely; a
bind failure (port in use, permission, invalid port) logs one line and leaves
the feature off until the cvars change, without blocking the game. It is plain
HTTP: terminate TLS and add authentication with a reverse proxy in front of it.

- `GET /demos` returns a JSON array of `{name, url, size, metadata}` for the
  finished, non-expired demo files. `metadata` reports the map, gametype,
  final players and scores, team scores and the segment's duration, decoded
  from each file (or `null` when it cannot be read).
- `GET /demos/<file>` downloads the file (`application/octet-stream`), with
  `Content-Length`; `HEAD` returns the headers only. A segment still being
  written is `404`.
- `/api/...` is reserved (`501`); everything else is `404`.
- Only files with the proxy's demo name pattern are served; traversal and
  symlink escapes are rejected. The server uses a bounded worker pool (four
  workers, eight queued connections, `503` when full), 8 KiB request headers,
  request/response timeouts and closes the connection after one request (no
  keep-alive, no `Range`).
- Demo file URLs are never printed in game. A first-time player gets the demo
  page URL once on join (see [Join message](#join-message)); the per-file
  download links live only in the `/demos` HTTP listing.

Retention (`proxy_sv_demoRetentionHours`) removes only matching demo files whose
embedded timestamp is old enough, and only at game boundaries; the maintenance
thread does the scan. The free-space and size guards stop or rotate recording
instead of filling the disk. `0` disables each guard; retention `0` keeps files
forever.

#### Demo limitations

- The recording is the subject's POV; there is no free camera.
- Team chat is not recorded, nor are private tells or per-client prints.
- RMG/terrain maps are not recorded (the variable gamestate tail is unsupported;
  no segment starts on such a map).
- A demo does not carry the map or its assets: the map must be installed on the
  client that plays it.
- The stock `/download` command cannot fetch demos: it serves files from the
  engine's game filesystem, not the proxy's demo directory; use the proxy's
  HTTP `/demos/<file>` route.
- With `sv_maxclients 32` there is no spare viewer slot, so a demo is a
  self-view. A POV change continues while the old subject's slot stays empty;
  if someone reconnects there, the file closes and a new one starts with the
  new subject.
- A player in a vehicle is skipped for those frames (the vehicle playerstate
  block is not implemented); recording resumes when they leave it.

## Usage

1. Rename the original `jampgamei386.so` of your server's gamedir to
   `jampgame_original.so`.
2. Get or build the proxy (see below) and put it in the place of the original
   `jampgamei386.so`.
3. Start the server as usual — the proxy loads the original module itself.

## How it works?

`linuxjampded` loads the proxy and uses it as any `jampgamei386.so`. The proxy
forwards all `vmMain` calls and game traps to `jampgame_original.so`. It hooks
selected engine and game functions (entry detours, call-site retargets and
inline patches) to inject its features without rewriting the original game
module, and reads the engine's memory layer (`serverStatic_t`/`server_t`,
cvar slots) to implement cvars and the net-status table.

```
linuxjampded ──dlopen──> jampgamei386.so (proxy) ──dlopen──> jampgame_original.so
                vmMain / syscall traps forwarded both ways,
                selected functions hooked by the proxy
```

## Building

The artifact is a 32-bit (`i686`) Linux shared object; the recommended build
route is the containerised dev environment (Docker). From `rust/`:

```sh
./dev.sh sh ./scripts/build.sh      # -> ./jampgamei386.so
```

See [`rust/README.md`](rust/README.md) for the full build, test and run
instructions (end-to-end engine test, persistent bot server).

## Contributing

Issues and pull requests are welcome.

