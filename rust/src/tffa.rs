//! Parallel self-organized TFFA matches on one `GT_TEAM` map.
//!
//! Match `0` is the **main TFFA**: every connected client belongs to it
//! unless they create/join another match; it is always active and its
//! fraglimit is enforced like any other match. Slots `1..=MAX_MATCHES` are
//! player-created. Setting `proxy_parallel_tffas_enable` back to `0` closes
//! every created match and returns its members to the main game as spectators,
//! with a message explaining why (D-006.9). The pre-rename spelling
//! `proxy_tffa_enable` keeps working as its alias (D-026). Scores are kept
//! proxy-side per match
//! (team tally + per-player copy); the game's global `level.teamScores` is
//! neutralised (see `on_add_score`) so pristine `CheckExitRules` never ends
//! the server early, and the `scores` trap rewrite substitutes the per-player
//! copies so alternative matches never show main-TFFA-era numbers. Every
//! match carries its own fraglimit and time limit, changed in-place by an
//! in-instance `rcon fraglimit`/`timelimit` or `callvote
//! fraglimit`/`timelimit` (`map_restart` too) — D-032. While parallel TFFA is
//! on, the server's global `fraglimit`/`timelimit` are **ignored** (D-035):
//! they neither seed a new match nor end the map, so a map-rotation
//! `timelimit` cannot restart every instance at once. A match nobody
//! configured runs unlimited (`0/0`).
//!
//! A match that reaches its limit enters its **own** intermission (D-033): it
//! stays active with its final tallies and players, its players and watchers
//! get the stock intermission board and ready up with the normal attack/use
//! key, and the match then restarts locally (scores/clock reset, players
//! respawned, a created instance's world rebuilt). Other matches keep playing
//! throughout; a real `map_restart` still carries every open match.
//!
//! Isolation:
//! - damage: `G_Damage`/`player_die` wrappers drop cross-match effects.
//! - visibility: `SV_AddEntitiesVisibleFromPoint` post-filter drops
//!   cross-match player/owned entities (kills ride as `EV_OBITUARY` temp
//!   entities, so the kill feed is hidden the same way).
//! - physics: the `G_TRACE`/`G_G2TRACE`/`G_TRACECAPSULE` traps flip
//!   `r.contents` of cross-match entities for the duration of the trace, so
//!   other matches neither body-block nor saber-clash (`trace_flips`).
//! - sounds: the `G_Sound`/`G_SoundTempEntity`/`G_TempEntity` detours stamp
//!   every temp entity with the match that created it (`sound_source`), and
//!   the snapshot filter drops cross-match `EV_GENERAL_SOUND`/
//!   `EV_ENTITY_SOUND`/`EV_PLAYER_TELEPORT_IN`/`EV_PLAYER_TELEPORT_OUT` events
//!   plus the predicted `EF_PLAYER_EVENT` combat events (`EV_FIRE_WEAPON`,
//!   `EV_SABER_ATTACK`, `EV_JUMP`, ...). Map/world sounds (`G_SoundAtLoc`,
//!   doors, NPC chatter) and `EV_GLOBAL_SOUND` broadcasts stay audible
//!   everywhere; item entities are per-instance clones (D-006.6), so their
//!   `EV_ITEM_RESPAWN` drops with the clone.
//! - effects: the owner-less positional effect temp entities
//!   (`EV_PLAY_EFFECT`/`EV_PLAY_EFFECT_ID`/`EV_PLAY_PORTAL_EFFECT_ID`, built by
//!   `G_PlayEffect`/`G_PlayEffectID`) are stamped like the sounds and dropped
//!   outside their own instance, so a player's landing sand puff or splash
//!   (`PM_CrashLandEffect`/`PM_WaterEvents` inside their `Pmove`) no longer
//!   plays in the other instances' matches. An effect built with no acting
//!   scope open stays a world effect, visible everywhere.
//! - scoreboard: `G_SEND_SERVER_COMMAND` trap rewrites `scores ...` per
//!   viewer with the per-player per-match score copies. The roster is unified
//!   (every connected client is listed, so players can see who is in which
//!   match); players of other matches are grouped as spectators through
//!   per-viewer `CS_PLAYERS` demotions re-pushed just before the scoreboard.
//! - team chat: the same trap drops per-viewer `tchat`/`ltchat` commands whose
//!   recipient is in another match (`team_chat_visible`), using the acting
//!   scope the `GAME_CLIENT_COMMAND` forward opens for the sender. Spectators
//!   are one team server-wide, so a spectator's team chat crosses matches (how
//!   people watching different games talk to each other) while a playing
//!   sender's stays inside its match. Global `chat` stays server-wide, and
//!   `tell` stays private as in base JKA.

use core::ffi::{CStr, c_char, c_int};

use crate::hooks::engine_sv::{read_i32, read_usize, write_i32};
use crate::sdk::{
    BUTTON_ATTACK, BUTTON_USE_HOLDABLE, CON_CONNECTED, CON_DISCONNECTED, CS_INTERMISSION,
    CS_LEVEL_START_TIME, CS_PLAYERS, CS_SCORES1, CS_SCORES2, CS_SERVERINFO, CS_VOTE_NO,
    CS_VOTE_STRING, CS_VOTE_TIME, CS_VOTE_YES, MAX_CLIENTS, MAX_GENTITIES, MAX_STRING_CHARS,
    MAX_TOKEN_CHARS, OFFSET_GCLIENT_PERS, OFFSET_GCLIENT_PS, OFFSET_GCLIENT_SESS,
    OFFSET_GENTITY_CLIENT, OFFSET_LEVEL_TEAM_SCORES_BLUE, OFFSET_LEVEL_TEAM_SCORES_RED,
    OFFSET_LEVEL_VOTE_DISPLAY_STRING, OFFSET_LEVEL_VOTE_NO, OFFSET_LEVEL_VOTE_TIME,
    OFFSET_LEVEL_VOTE_YES, OFFSET_PERS_CMD, OFFSET_PERS_CONNECTED, OFFSET_PS_PM_TYPE,
    OFFSET_PS_STATS, OFFSET_SESS_SESSION_TEAM, OFFSET_USERCMD_BUTTONS, PM_INTERMISSION, PM_NORMAL,
    PM_SPECTATOR, SIZEOF_GENTITY, STAT_CLIENTS_READY, TEAM_BLUE, TEAM_RED, TEAM_SPECTATOR,
};
use crate::state::{self, CVAR_TFFA_ENABLE, CVAR_TFFA_MAX_GROUP_SIZE, CVAR_TFFA_MAX_MATCHES};

// The shared per-instance core (D-025 extraction): the assignment slate,
// isolation gates, per-instance worlds, acting scope and per-viewer cs
// plumbing live in `crate::instances`. Re-exported here so the existing
// `tffa::…` call sites keep their names while the policy module shrinks.
pub use crate::instances::*;

/// The TFFA feature's own match ceiling (`proxy_parallel_tffas_maxMatches`),
/// kept at 8 while the shared instance slate grew to 16 for the duel ladder
/// (D-025).
pub const TFFA_MATCH_CAP: usize = 8;
/// Maximum length of a match password, in bytes. A password is one client
/// command argument (`trap_Argv`); quoting it (`tffa_create "my pass"`) allows
/// spaces, so the limit is on bytes, not words. Longer passwords are refused at
/// `tffa_create`/`tffa_password` rather than truncated.
pub const MAX_TFFA_PASSWORD: usize = 32;
/// `scores ...` entries carry 14 ints each (`g_cmds.c:64-74`); the second
/// int is `PERS_SCORE` (`g_cmds.c:65-66`).
const SCORE_ENTRY_INTS: usize = 14;
const SCORE_ENTRY_SCORE: usize = 1;

/// Whether parallel TFFA (the team-match policy) is active.
///
/// Instance-wide machinery (isolation gates, per-viewer `cs`, acting scopes,
/// per-instance worlds) is gated by [`state::instances_enabled`] instead, so
/// the shared core serves the parallel duel ladder too (D-025). The `tffa_*`
/// commands, team rules, passwords, promotion and team chat stay here.
pub fn enabled() -> bool {
    state::team_mode()
}

/// Whether a server command is a team chat message. `G_SayTo` sends `SAY_TEAM`
/// as `tchat` (plain) or `ltchat` (with a location prefix)
/// (`g_cmds.c:1511-1522`); global `chat`/`lchat` are not team chat.
///
/// Byte-level on purpose: the command carries the client's raw chat text, which
/// is whatever single-byte encoding the sender typed (a latin-1 `é` is `0xE9`,
/// not valid UTF-8). Gating on `str` made the whole `G_SEND_SERVER_COMMAND`
/// interception — team chat included — skip every non-UTF-8 message, which sent
/// accented team chat to every instance.
pub fn is_team_chat(command: &[u8]) -> bool {
    command.starts_with(b"tchat ") || command.starts_with(b"ltchat ")
}

/// Pure team-chat gate: a `tchat`/`ltchat` sent by a client in `sender_match`
/// may only reach a client in that same match. `SCOPE_NONE` (no attributable
/// sender) and out-of-range recipients (a broadcast) are left alone, so chat
/// generated outside a scoped client command keeps its old reach.
///
/// `sender_spectator` relaxes the split: every spectator is on the one
/// `TEAM_SPECTATOR` team of the whole server (`g_cmds.c:1489-1491`'s
/// `OnSameTeam`), and spectator chat is how people watching one match talk to
/// people watching another. A playing sender stays confined to its match.
pub fn team_chat_visible_in(
    sender_match: u8,
    sender_spectator: bool,
    recipient: c_int,
    client_match: &[u8; MAX_CLIENTS],
) -> bool {
    if sender_match == SCOPE_NONE
        || sender_spectator
        || !(0..MAX_CLIENTS as c_int).contains(&recipient)
    {
        return true;
    }
    client_match[recipient as usize] == sender_match
}

/// `team_chat_visible_in` against the live client table, with the speaker's
/// team read from game memory.
pub fn team_chat_visible(sender_match: u8, recipient: c_int) -> bool {
    let sender_spectator = sender_match != SCOPE_NONE && sender_is_spectator();
    state::with_state(|s| {
        team_chat_visible_in(
            sender_match,
            sender_spectator,
            recipient,
            &s.tffa.client_match,
        )
    })
}

/// Whether the client whose command is in flight (`GAME_CLIENT_COMMAND`, the
/// forward that runs `ClientCommand` → `G_Say`) is on the spectator team.
/// Unknown or absent (`-1`) is "not a spectator", so the fail-safe answer keeps
/// the per-match split in force.
fn sender_is_spectator() -> bool {
    let sender = crate::ignore::acting_sender();
    (0..MAX_CLIENTS as c_int).contains(&sender) && session_team_of(sender) == Some(TEAM_SPECTATOR)
}

/// Pure end-of-match damage gate: a hit is void while either end belongs to a
/// match serving its end-of-match delay (`TffaMatch::ending`). An absent end
/// (a non-player entity such as a door or the world) contributes nothing, so a
/// player in an ending match can neither deal nor take damage, while every
/// other instance keeps fighting. Mirrors pristine `G_Damage`'s
/// `level.intermissionQueued` early return (`g_combat.c:4520-4524`).
pub fn damage_void_in(
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    victim_match: Option<u8>,
    attacker_match: Option<u8>,
) -> bool {
    [victim_match, attacker_match]
        .into_iter()
        .flatten()
        .any(|m| {
            matches
                .get(m as usize)
                .is_some_and(|m| m.ending() || m.in_intermission())
        })
}

/// Whether a per-match score has hit the fraglimit.
pub fn fraglimit_hit(red: i32, blue: i32, fraglimit: i32) -> bool {
    fraglimit > 0 && (red >= fraglimit || blue >= fraglimit)
}

/// Per-match time limits are in minutes; `level.time` is milliseconds.
const MS_PER_MINUTE: i32 = 60_000;
/// Stock `VOTE_TIME` (`g_main.c`): how long a `callvote` stays open.
const VOTE_TIME_MS: i32 = 30_000;
/// Stock passed-vote execution delay (`level.voteExecuteTime = level.time + 3000`).
const VOTE_EXECUTE_MS: i32 = 3_000;

/// `TffaVote::kind` values (D-032).
pub const VOTE_KIND_NONE: u8 = 0;
pub const VOTE_KIND_FRAGLIMIT: u8 = 1;
pub const VOTE_KIND_TIMELIMIT: u8 = 2;
pub const VOTE_KIND_RESTART: u8 = 3;
/// `TffaState::vote_shown` sentinel: this viewer has not been given a vote box.
pub const VOTE_SHOWN_NONE: u8 = 0xFF;

/// Whether a match's own clock passed `minutes`. `started_at == 0` (never
/// played) and `minutes <= 0` (no per-match expiry; the clock still runs for
/// the HUD) are never expired. The subtraction wraps like the duel round clock
/// (`duel.rs`).
pub fn clock_expired(started_at: i32, now: i32, minutes: i32) -> bool {
    minutes > 0
        && started_at != 0
        && now.wrapping_sub(started_at) >= minutes.saturating_mul(MS_PER_MINUTE)
}

/// The clock value for the next frame: a match that has never been played
/// starts its clock the first frame it has a playing client, and keeps it
/// afterwards. Pure so "the clock starts with play, not with creation" is
/// unit-tested (a match created ahead of time, or an idle main slot on a map
/// that never restarts, must not start while empty).
fn start_clock(started_at: i32, populated: bool, now: i32) -> i32 {
    if started_at == 0 && populated {
        // 0 means "clock not started"; `level.time` is far past 0 in play.
        now.max(1)
    } else {
        started_at
    }
}

/// The server's current `fraglimit`/`timelimit` (negatives clamped to 0).
fn raw_server_limits() -> (i32, i32) {
    // SAFETY: engine syscall registered (GAME_INIT ran before any frame).
    unsafe {
        (
            crate::syscall::cvar_variable_integer_value(c"fraglimit").max(0),
            crate::syscall::cvar_variable_integer_value(c"timelimit").max(0),
        )
    }
}

/// The `fraglimit`/`timelimit` a **new** TFFA inherits.
///
/// Outside parallel TFFA it is the server's limits at creation, so a server
/// that already runs `fraglimit 30` / `timelimit 15` behaves as before. With
/// the feature on (`GT_TEAM` + `proxy_parallel_tffas_enable`) the globals are
/// ignored (D-035): a match starts unlimited (`0/0`) and its limits are set
/// in-place with `rcon`/`callvote`/`proxy_sv_teamSizeRules`. This keeps a
/// map-rotation `timelimit`/`fraglimit` from ending every instance.
fn server_limits() -> (i32, i32) {
    let (frag, time) = raw_server_limits();
    inherited_limits(frag, time, enabled())
}

/// The inheritance rule of [`server_limits`], pure so it is unit-tested
/// without an engine.
fn inherited_limits(frag: i32, time: i32, parallel_tffa: bool) -> (i32, i32) {
    if parallel_tffa {
        (0, 0)
    } else {
        (frag.max(0), time.max(0))
    }
}

/// What a per-instance vote shows in the stock vote box. `map_restart` is left
/// as the bare name because cgame localizes that prefix.
fn vote_display(kind: u8, value: i32) -> String {
    match kind {
        VOTE_KIND_FRAGLIMIT => format!("fraglimit {value}"),
        VOTE_KIND_TIMELIMIT => format!("timelimit {value}"),
        _ => "map_restart".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// scores trap rewrite
// ---------------------------------------------------------------------------

/// Rewrite a `scores ...` server command for `viewer`: unified roster — every
/// connected client is listed, the team header is the viewer's board match
/// red/blue, and each entry's `PERS_SCORE` is the per-match copy. Players of
/// other matches are shown as spectators by the per-viewer `CS_PLAYERS`
/// overrides (name prefixed `(TFFA N)`), which are re-pushed right before the
/// scoreboard is sent (`refresh_cs_players_for_scores`), so an outsider can
/// never be grouped into the viewer's RED/BLUE side.
/// Returns `None` when the input is not a scores command or does not parse
/// (caller then passes the original through).
pub fn rewrite_scores_for_viewer(text: &str, viewer: c_int) -> Option<String> {
    if !enabled() {
        return None;
    }
    let body = text.strip_prefix("scores ")?;
    let mut nums: Vec<i32> = Vec::with_capacity(3 + 32 * SCORE_ENTRY_INTS);
    for tok in body.split_whitespace() {
        nums.push(tok.parse::<i32>().ok()?);
    }
    if nums.len() < 3 {
        return None;
    }
    let entries = &nums[3..];
    if entries.len() % SCORE_ENTRY_INTS != 0 {
        return None;
    }
    let viewer_match = viewer_board_match(viewer);
    let (mred, mblue, player_scores) = state::with_state(|s| {
        let m = &s.tffa.matches[viewer_match as usize];
        (m.red, m.blue, s.tffa.player_score)
    });
    Some(filter_scores(mred, mblue, &player_scores, &nums[3..]))
}

/// Pure `scores ...` rewrite (no global state): keep every entry (unified
/// roster), substitute the per-match red/blue header and each player's
/// per-match score copy. Outsider-vs-own separation happens in the viewer's
/// client-side team data (the per-viewer `CS_PLAYERS` team override), so the
/// tab lists everyone while only the viewer's match players count as playing.
/// Entries naming an out-of-range client are kept untouched (the game never
/// emits one, and dropping data would be worse than passing it through).
pub fn filter_scores(
    red: i32,
    blue: i32,
    player_scores: &[i32; MAX_CLIENTS],
    entries: &[i32],
) -> String {
    let mut kept: Vec<i32> = Vec::new();
    let mut count = 0i32;
    for chunk in entries.chunks(SCORE_ENTRY_INTS) {
        if chunk.len() < SCORE_ENTRY_INTS {
            break;
        }
        kept.extend_from_slice(chunk);
        // Substitute the global PERS_SCORE with the per-match copy.
        let cn = chunk[0];
        if (0..MAX_CLIENTS as i32).contains(&cn) {
            kept[count as usize * SCORE_ENTRY_INTS + SCORE_ENTRY_SCORE] =
                player_scores[cn as usize];
        }
        count += 1;
    }
    let mut out = format!("scores {count} {red} {blue}");
    for v in kept {
        out.push_str(&format!(" {v}"));
    }
    out
}

/// Match whose scoreboard `viewer` sees. Normally the follow-aware
/// `effective_match`; while an intermission runs, the match captured just
/// before the pristine `BeginIntermission` stopped following
/// (`snapshot_intermission_boards`), so a spectator watching another match
/// keeps that match's final board instead of falling back to their own
/// (often empty) one and reading e.g. `TIED AT 0`. The captured match must
/// still be active (a finished match already had its tally reset); otherwise
/// the normal rule applies.
fn viewer_board_match(viewer: c_int) -> u8 {
    let effective = effective_match(viewer);
    if !(0..MAX_CLIENTS as c_int).contains(&viewer) {
        return effective;
    }
    state::with_state(|s| {
        let board = s.tffa.intermission_boards[viewer as usize];
        let board_active = s.tffa.matches.get(board as usize).is_some_and(|m| m.active);
        pick_board_match(effective, board, board_active, s.tffa.intermission)
    })
}

/// Pure board choice: during an intermission keep the match captured for the
/// viewer when it is still active, otherwise use the follow-aware match.
fn pick_board_match(effective: u8, board: u8, board_active: bool, intermission: bool) -> u8 {
    if intermission && board_active {
        board
    } else {
        effective
    }
}

/// Capture each connected viewer's follow-aware match before the pristine
/// `BeginIntermission` runs: it stops following (dropping the watched match)
/// before it sends the final `scores` message, so the scoreboard rewrite needs
/// the pre-move value (`viewer_board_match`).
pub fn snapshot_intermission_boards() {
    if !enabled() {
        return;
    }
    let viewers: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    let mut boards = [MAIN_MATCH; MAX_CLIENTS];
    for viewer in viewers {
        boards[viewer as usize] = effective_match(viewer);
    }
    state::with_state(|s| s.tffa.intermission_boards = boards);
}

// ---------------------------------------------------------------------------
// Per-viewer configstring overrides (`cs` via SendServerCommand)
// ---------------------------------------------------------------------------

/// Whether a `G_SEND_SERVER_COMMAND` text is a pristine fraglimit notice to
/// swallow while TFFA owns all fraglimit endings (companion to the `log_exit`
/// hook, which stops the intermission itself; this stops the spurious chat
/// line sent just before it): `print "Red|Blue <ed-ref>\n"` for team takes
/// and `print "<name>^7 <ed-ref>.\n"` for the per-player take. On the wire the
/// string-ed reference carries the `HIT_THE_KILL_LIMIT` key; player chat
/// travels as `say`/`chat`, never as game-originated `print "` with that key.
pub fn is_kill_limit_print(text: &str) -> bool {
    text.starts_with("print \"") && text.contains("HIT_THE_KILL_LIMIT")
}

/// Push per-viewer `CS_SCORES1/2` (the viewer's own match tallies) to every
/// connected client. Call after the game's `CalculateRanks` broadcast so the
/// global (neutralised/transient) values are corrected per viewer and the
/// mini HUD shows each match's own score instead of flapping `1-0`.
pub fn on_set_cs_scores() {
    if !enabled() {
        return;
    }
    // Follow-aware: spectating adopts the target's instance, so the HUD
    // follows who you watch.
    let viewers: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    let matches = state::with_state(|s| s.tffa.matches);
    for viewer in viewers {
        let vm = effective_match(viewer);
        let Some(m) = matches.get(vm as usize) else {
            continue;
        };
        // Per-component dedup (reliable-buffer guard): a frag changes exactly
        // one tally, so send a single `cs` instead of both — resending
        // unchanged scores to everyone overflows (every frag triggers
        // `CalculateRanks` twice plus this fresh push).
        let (cached_red, cached_blue) =
            state::with_state(|s| s.tffa.cs_scores_sent[viewer as usize]);
        if m.red != cached_red {
            send_single_cs_score(viewer, CS_SCORES1, m.red);
        }
        if m.blue != cached_blue {
            send_single_cs_score(viewer, CS_SCORES2, m.blue);
        }
    }
}

/// Per-viewer correction after the game itself broadcast `CS_SCORES1` or
/// `CS_SCORES2` (pristine `CalculateRanks` inside `AddScore`, connect,
/// disconnect, team change).
///
/// The engine broadcast just overwrote every client's HUD with the *global*
/// `level.teamScores` value — which is wrong for every match whose tally
/// differs. The `(red, blue)` dedup cache cannot see that overwrite (it only
/// tracks what *we* last sent), so a plain `on_set_cs_scores()` here would skip every viewer whose per-match tally
/// did not change — leaving innocent bystander matches stuck on the killer's
/// global bump. Instead compare each viewer's own match tally against the
/// broadcast value and re-push (single score) only where they differ, keeping
/// the cache pinned to the per-match tallies so the later fresh push (from
/// `on_add_score`, after the proxy bump) only re-sends the scorer's match.
pub fn on_set_cs_scores_broadcast(index: i32, value: &str) {
    if !enabled() {
        return;
    }
    let is_red = index == CS_SCORES1;
    let is_blue = index == CS_SCORES2;
    if !is_red && !is_blue {
        return;
    }
    let Ok(broadcast) = value.trim().parse::<i32>() else {
        // Unparseable broadcast: cannot compare, so invalidate and fall back
        // to a full push rather than leave HUDs stuck.
        state::with_state(|s| {
            for v in 0..MAX_CLIENTS {
                s.tffa.cs_scores_sent[v] = (i32::MIN, i32::MIN);
            }
        });
        on_set_cs_scores();
        return;
    };
    let viewers: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    let matches = state::with_state(|s| s.tffa.matches);
    for viewer in viewers {
        let vm = effective_match(viewer);
        let Some(m) = matches.get(vm as usize) else {
            continue;
        };
        let expected = if is_red { m.red } else { m.blue };
        if expected != broadcast {
            send_single_cs_score(viewer, index, expected);
        } else {
            // Broadcast already correct for this viewer: pin the cache to the
            // per-match tally (e.g. first broadcast after connect, when the
            // cache still holds the `(MIN, MIN)` sentinel) so later dedup
            // compares against reality.
            state::with_state(|s| {
                if (0..MAX_CLIENTS as c_int).contains(&viewer) {
                    let entry = &mut s.tffa.cs_scores_sent[viewer as usize];
                    if is_red {
                        entry.0 = m.red;
                    } else {
                        entry.1 = m.blue;
                    }
                }
            });
        }
    }
}

/// Re-push the `CS_PLAYERS` overrides (prefix + spectator team) for `viewer`
/// right before a `scores ...` message is forwarded.
///
/// The tab scoreboard groups entries by each client's `cgs.clientinfo[].team`,
/// which comes from `CS_PLAYERS`; an override sent when the base changed can be
/// lost (reliable-buffer pressure during connect/team churn, a gamestate
/// resync, or a base the viewer processed after it). When that happens an
/// outsider is grouped on the viewer's RED/BLUE side even though the proxy had
/// classified them as another match's player. Re-sending the overrides first
/// (reliable commands are ordered) makes the team data correct at the moment
/// the scoreboard is parsed, and it stays correct afterwards.
///
/// Only values the viewer does not already hold are queued
/// (`push_cs_players`): the payloads are full player info strings and a
/// populated multi-match server has dozens of playing outsiders per viewer, so
/// re-sending all of them on every scoreboard request queued kilobytes of
/// reliable commands to the one client that opened the board.
pub fn refresh_cs_players_for_scores(viewer: c_int) {
    if !state::instances_enabled() {
        return;
    }
    if !(0..MAX_CLIENTS as c_int).contains(&viewer) {
        return;
    }
    // Per-viewer and deduped: a TAB request pays for the repair, and the
    // intermission's server-initiated final board must also carry the fresh
    // W/L/labels (one viewer at a time — never the old all-viewer burst).
    let requested = crate::instances::take_score_request(viewer);
    let intermission = state::with_state(|s| s.tffa.intermission);
    if !requested && !intermission {
        return;
    }
    // Same board match the `scores` rewrite uses (follow-aware, and the
    // pre-intermission capture while the final board is built).
    let viewer_match = viewer_board_match(viewer);
    let (table, mut bases): ([u8; MAX_CLIENTS], [Vec<u8>; MAX_CLIENTS]) =
        state::with_state(|s| (s.tffa.client_match, s.tffa.cs_players_base.clone()));
    // Fall back to the live configstring for a slot whose base was assigned
    // while the feature was off (they are clientinfo sources too).
    for (slot, base) in bases.iter_mut().enumerate() {
        if base.is_empty() {
            if let Some(live) = get_live_cs_players(slot as i32) {
                *base = live.clone();
                state::with_state(|s| {
                    s.tffa.cs_players_base[slot] = live;
                });
            }
        }
    }
    for (slot, value) in desired_cs_players(viewer_match, &table, &bases) {
        push_cs_players(viewer, slot as usize, &value);
    }
}

/// `TeamCount` scoped to one instance, for the game's auto team pick
/// (`PickTeam` → `TeamCount`, `g_client.c:1294-1295`) and `SetTeam`'s
/// `g_teamForceBalance` check (`g_cmds.c:723-724`): both pass the joining
/// client, so counting only that client's instance balances the roster of the
/// match being joined instead of the whole level (base `TeamCount` counts every
/// connected client, so an instance's teams could be lopsided while the global
/// counts looked even). `None` when the count must stay pristine (feature off,
/// world not located).
pub fn instance_team_count(ignore_client_num: c_int, team: c_int) -> Option<c_int> {
    if !enabled() {
        return None;
    }
    let (g_entities, matches) =
        state::with_state(|s| (s.located_game_data.g_entities, s.tffa.client_match));
    if g_entities == 0 {
        return None;
    }
    // A caller with a client slot (`team free` → `PickTeam(clientNum)`, and the
    // force-balance check itself) counts that client's instance; a caller
    // without one (`-1`: the connect auto-join and bot creation) means main, the
    // instance every unassigned client belongs to.
    let instance = if (0..MAX_CLIENTS as c_int).contains(&ignore_client_num) {
        matches[ignore_client_num as usize]
    } else {
        MAIN_MATCH
    };
    // The roster is read from game memory like the pristine body
    // (`g_client.c:1240-1266`: `level.clients[i]`, reachable through
    // `g_entities[i].client`), then censused by the pure helper.
    let mut rows = [RosterRow::default(); MAX_CLIENTS];
    for (i, row) in rows.iter_mut().enumerate() {
        let ent = g_entities + i * SIZEOF_GENTITY;
        // SAFETY: ent is inside the g_entities array.
        let client = unsafe { read_usize(ent + OFFSET_GENTITY_CLIENT) };
        if client == 0 {
            continue;
        }
        // SAFETY: client is a valid gclient_t; both fields are plain ints.
        let connected = unsafe {
            read_i32(client + OFFSET_GCLIENT_PERS + OFFSET_PERS_CONNECTED) != CON_DISCONNECTED
        };
        // SAFETY: as above.
        let team_of = unsafe { read_i32(client + OFFSET_GCLIENT_SESS + OFFSET_SESS_SESSION_TEAM) };
        *row = RosterRow {
            connected,
            team: team_of,
            instance: matches[i],
        };
    }
    Some(count_instance_team(
        ignore_client_num,
        instance,
        &rows,
        team,
    ))
}

/// One roster entry: whether the slot is connected, its session team and its
/// proxy instance. `default()` is a disconnected main slot (its team is never
/// read).
#[derive(Clone, Copy)]
struct RosterRow {
    connected: bool,
    team: i32,
    instance: u8,
}

impl Default for RosterRow {
    fn default() -> Self {
        Self {
            connected: false,
            team: TEAM_SPECTATOR, // any value; `connected = false` skips it
            instance: MAIN_MATCH,
        }
    }
}

/// Live `(red, blue)` playing-client counts per match slot, indexed by match
/// id (`0` = main). Spectators and disconnected clients count for
/// nothing, and inactive slots stay `(0, 0)`, so the per-team-size rules
/// (`crate::rules`) can ignore a match nobody is playing in. Every slot is
/// reported, not only the populated ones, so the caller decides what an empty
/// match means. The whole table comes from one pass over the roster.
pub fn match_team_counts() -> [(i32, i32); TOTAL_MATCH_SLOTS] {
    let (g_entities, matches, active) = state::with_state(|s| {
        (
            s.located_game_data.g_entities,
            s.tffa.client_match,
            core::array::from_fn(|i| s.tffa.matches[i].active),
        )
    });
    if g_entities == 0 {
        return [(0, 0); TOTAL_MATCH_SLOTS];
    }
    let mut rows = [RosterRow::default(); MAX_CLIENTS];
    for (i, row) in rows.iter_mut().enumerate() {
        let ent = g_entities + i * SIZEOF_GENTITY;
        // SAFETY: ent is inside the g_entities array.
        let client = unsafe { read_usize(ent + OFFSET_GENTITY_CLIENT) };
        if client == 0 {
            continue;
        }
        // SAFETY: client is a valid gclient_t; both fields are plain ints.
        let connected = unsafe {
            read_i32(client + OFFSET_GCLIENT_PERS + OFFSET_PERS_CONNECTED) != CON_DISCONNECTED
        };
        // SAFETY: as above.
        let team = unsafe { read_i32(client + OFFSET_GCLIENT_SESS + OFFSET_SESS_SESSION_TEAM) };
        *row = RosterRow {
            connected,
            team,
            instance: matches[i],
        };
    }
    count_match_teams(&rows, &active)
}

/// The census itself (pure, so a test can fabricate the roster): connected
/// clients only, RED/BLUE only, grouped by match id. Spectators (`team` neither
/// RED nor BLUE) and inactive slots are not counted.
fn count_match_teams(
    rows: &[RosterRow; MAX_CLIENTS],
    active: &[bool; TOTAL_MATCH_SLOTS],
) -> [(i32, i32); TOTAL_MATCH_SLOTS] {
    let mut counts = [(0, 0); TOTAL_MATCH_SLOTS];
    for row in rows {
        if !row.connected {
            continue;
        }
        let id = row.instance as usize;
        if id >= TOTAL_MATCH_SLOTS || !active[id] {
            continue;
        }
        match row.team {
            TEAM_RED => counts[id].0 += 1,
            TEAM_BLUE => counts[id].1 += 1,
            _ => {}
        }
    }
    counts
}

/// The census itself (pure, so a test can fabricate the roster): the pristine
/// `TeamCount`'s filters — skip the ignored client, count clients that are
/// connected, on `team`, and in `instance`. TFFA is `GT_TEAM`, so the siege
/// `siegeDesiredTeam` arm of the pristine loop cannot apply.
fn count_instance_team(
    ignore_client_num: c_int,
    instance: u8,
    rows: &[RosterRow; MAX_CLIENTS],
    team: i32,
) -> c_int {
    let mut count = 0;
    for (i, row) in rows.iter().enumerate() {
        if i as c_int == ignore_client_num {
            continue;
        }
        if !row.connected || row.instance != instance || row.team != team {
            continue;
        }
        count += 1;
    }
    count
}

// ---------------------------------------------------------------------------
// AddScore accounting (called from the game wrapper after the pristine body)
// ---------------------------------------------------------------------------

/// Attribute `score` to the scorer's match (team tally + per-player copy)
/// and neutralise the global `level.teamScores` slot the pristine `AddScore`
/// just bumped, so the global fraglimit never fires early. No-op when the
/// feature is off.
pub fn on_add_score(ent_client_num: c_int, team: c_int, score: c_int) {
    if !enabled() || score == 0 {
        return;
    }
    if team != TEAM_RED && team != TEAM_BLUE {
        return;
    }
    // Pristine `SetTeam` suicides run under `g_dontPenalizeTeam`: the pristine
    // body skips the global bump by design, so any proxy accounting would
    // invent phantom points (subtract a point nobody added).
    if crate::original::dont_penalize_team() {
        return;
    }
    let mid = client_match(ent_client_num);
    state::with_state(|s| {
        if let Some(m) = s.tffa.matches.get_mut(mid as usize) {
            if team == TEAM_RED {
                m.red += score;
            } else {
                m.blue += score;
            }
        }
        if (0..MAX_CLIENTS as c_int).contains(&ent_client_num) {
            s.tffa.player_score[ent_client_num as usize] += score;
        }
    });
    neutralise_global(team, score);
    // The pristine body already ran `CalculateRanks` (which broadcast
    // `CS_SCORES1/2` and triggered per-viewer corrections with the *stale*
    // pre-frag tallies). Push fresh corrections now that the proxy tallies
    // include this frag, otherwise the mini HUD lags one frag behind.
    on_set_cs_scores();
}

/// Subtract `score` back from the global `level.teamScores` slot.
fn neutralise_global(team: c_int, score: c_int) {
    let level = crate::original::level_address();
    if level == 0 {
        return;
    }
    let slot = if team == TEAM_RED {
        level + crate::sdk::OFFSET_LEVEL_TEAM_SCORES_RED
    } else {
        level + crate::sdk::OFFSET_LEVEL_TEAM_SCORES_BLUE
    };
    // SAFETY: level is the game's level_locals_t; teamScores are plain ints.
    unsafe {
        let p = slot as *mut c_int;
        *p = (*p).wrapping_sub(score);
    }
}

/// Zero stale global points at frame start (before the game frame runs its
/// own `CheckExitRules`): only hooked `AddScore` bumps are neutralised
/// synchronously, so anything left over is a leak from an unhooked writer and
/// must not end the map spuriously.
fn clamp_global_scores() {
    let level = crate::original::level_address();
    if level == 0 {
        return;
    }
    // SAFETY: teamScores are plain ints in the game's level_locals_t.
    unsafe {
        let red = (level + crate::sdk::OFFSET_LEVEL_TEAM_SCORES_RED) as *mut c_int;
        let blue = (level + crate::sdk::OFFSET_LEVEL_TEAM_SCORES_BLUE) as *mut c_int;
        let (r, b) = (
            core::ptr::read_unaligned(red as *const c_int),
            core::ptr::read_unaligned(blue as *const c_int),
        );
        if r != 0 || b != 0 {
            core::ptr::write_unaligned(red, 0);
            core::ptr::write_unaligned(blue, 0);
        }
    }
}

// ---------------------------------------------------------------------------
// vmMain bookkeeping
// ---------------------------------------------------------------------------

/// `GAME_INIT`: reset the round — match tallies and per-player copies go to
/// zero, the main slot reopens.
///
/// `restart` is the `GAME_INIT` restart flag. A `map_restart` (`qtrue`) keeps
/// the overlay `state::reset_session` carried — which created matches were open
/// and which instance each client was in — so the players land back in their
/// matches; a full map change (`qfalse`) closes every created match and starts
/// from main, exactly like a fresh module load.
///
/// Scores, per-player copies, cs caches and the per-instance worlds are never
/// carried: they are per round / per map. The world bookkeeping is cleared
/// unconditionally because the pristine `GAME_INIT` memset the entity array
/// and respawned the map, so no clone and no tag survived it; the clones are
/// rebuilt for the carried instances by `restore_instances` once the hook layer
/// is attached, and `scan_world_entities` re-measures the map in between.
pub fn reset_round(restart: bool) {
    // `enabled()` and `max_matches()` take the state lock themselves: hoist
    // them (the lock is non-reentrant).
    let keep = restart && state::instances_enabled();
    let max = max_matches();
    // A new round's defaults (D-032/D-035): main is re-created with the
    // match defaults; with parallel TFFA on those are `0/0` (the server's
    // globals are ignored) and created matches carried across a `map_restart`
    // keep their own.
    let (default_frag, default_time) = server_limits();
    if enabled() {
        let (global_frag, global_time) = raw_server_limits();
        if global_frag != 0 || global_time != 0 {
            eprintln!(
                "----- proxy-rs: parallel TFFA ignores the server fraglimit ({global_frag}) / timelimit ({global_time}); each match owns its limits"
            );
        }
    }
    let mut kept = false;
    state::with_state(|s| {
        kept = reset_round_state(&mut s.tffa, keep, max);
        s.tffa.matches[MAIN_MATCH as usize].frag_limit = default_frag;
        s.tffa.matches[MAIN_MATCH as usize].time_limit = default_time;
        s.tffa.matches[MAIN_MATCH as usize].base_frag_limit = default_frag;
        s.tffa.matches[MAIN_MATCH as usize].base_time_limit = default_time;
        // A new round re-seeds main; the per-instance rules re-apply from the
        // new roster (D-005).
        s.tffa.matches[MAIN_MATCH as usize].team_rule = None;
        s.tffa.local_restart = 0;
        s.tffa.vote_shown = [VOTE_SHOWN_NONE; MAX_CLIENTS];
        s.tffa.time_shown = [VOTE_SHOWN_NONE; MAX_CLIENTS];
        s.tffa.time_resync = false;
        s.tffa.inter_buttons = [0; MAX_CLIENTS];
        s.tffa.inter_pm = [false; MAX_CLIENTS];
        // Re-latch the enable gate: an admin who set
        // `proxy_parallel_tffas_enable 0` before the restart must not see a
        // first-frame disable sweep for matches `reset_round_state` already
        // closed.
        let enable_on = state::cvar_integer_in(s, CVAR_TFFA_ENABLE) != 0;
        s.tffa.enable_latched = enable_on;
        // Per-instance worlds are per map (see above).
        s.tffa.entity_instance = [ENTITY_SHARED; MAX_GENTITIES];
        s.tffa.world_clone_cost = 0;
        s.tffa.world_clone_blocked = false;
        s.tffa.world_release = 0;
        s.tffa.world_cloned = 0;
        s.tffa.world_scanned = false;
        // Only a carried overlay needs the settle window: the engine runs its
        // frames before reconnecting the retained clients, and every preserved
        // created match would look member-less during them.
        s.tffa.restart_grace_frames = if kept { RESTART_SETTLE_FRAMES } else { 0 };
    });
    if kept {
        eprintln!(
            "----- proxy-rs: parallel TFFA kept across map_restart — instances are rebuilt once the hooks are up"
        );
    }
}

/// The match-table half of `reset_round`, split out so the carry rule is
/// unit-tested without an engine.
///
/// `keep` retains the overlay carried by `state::reset_session`; `max` is the
/// live `proxy_parallel_tffas_maxMatches` (an admin may have lowered it before
/// the restart). Retained matches keep no tallies.
///
/// Every client returns to its **home id** (`TffaState::home`): a game promoted
/// into the main slot was runtime-assigned to main, but its TFFA id never
/// changed, so TFFA 0 stays TFFA 0 and TFFA 1 stays TFFA 1 across the restart
/// (D-006.11). A created id that was open, finished (remembered roster) or
/// promoted is reactivated; its remembered members are assigned back to it and
/// their old team is scheduled in `pending_join` (D-006.10). Main stays open and
/// consumes its roster the same way. Returns whether any created match
/// survived, i.e. whether the post-restart grace window is needed.
fn reset_round_state(t: &mut state::TffaState, keep: bool, max: usize) -> bool {
    // Auto-joins are scheduled for the round being initialised only, and no
    // deferred begin/refresh may survive the round that queued it (D-006.12).
    t.pending_join = [REMEMBERED_NONE; MAX_CLIENTS];
    t.deferred_begin = [false; MAX_CLIENTS];
    t.pending_view_refresh = [false; MAX_CLIENTS];
    // Main hosts its own id again: the promoted game goes back to its slot.
    t.main_origin = MAIN_MATCH;
    if keep {
        // The runtime assignment is a slot, the home is the identity: undo every
        // promotion (and every finished match's return to main) here.
        for (cn, home) in t.home.iter().copied().enumerate() {
            t.client_match[cn] = home;
        }
    } else {
        // A full map change drops identities with the rest of the overlay.
        t.home = [MAIN_MATCH; MAX_CLIENTS];
        t.pass_ok = [MAIN_MATCH; MAX_CLIENTS];
        forget_all_given_passwords(t);
    }
    for (i, m) in t.matches.iter_mut().enumerate() {
        m.red = 0;
        m.blue = 0;
        // A new round starts from a fresh score: no match carries a pending
        // end-of-match delay across the restart.
        m.end_queued_at = 0;
        // Nor its own clock or an in-progress vote (D-032).
        m.started_at = 0;
        m.vote = state::TffaVote::default();
        // A new round has no per-match intermission (D-033).
        m.intermission_at = 0;
        m.inter_ready = [false; MAX_CLIENTS];
        m.inter_ready_since = 0;
        // A promoted game's slot is inactive at runtime but its identity still
        // has clients (assigned to main); it must come back as its own match.
        let has_home_members = t.home.iter().any(|home| *home as usize == i);
        if i == MAIN_MATCH as usize {
            m.active = true;
            // Main consumes its identity's roster: the players a finished main
            // game sent to spectator come back on their teams (D-006.11).
            if keep {
                for (cn, team) in m.remembered.iter().copied().enumerate() {
                    if team == REMEMBERED_NONE {
                        continue;
                    }
                    t.client_match[cn] = MAIN_MATCH;
                    t.home[cn] = MAIN_MATCH;
                    t.pending_join[cn] = team;
                }
            }
            m.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
            // Main hosts its own id again and is never password protected (a
            // promoted game keeps its password under its own identity slot).
            m.clear_password();
            continue;
        }
        // A created id survives when its match was open, when it finished
        // (remembered roster) or when its game lives on in the main slot after a
        // promotion (home members) — all inside the live limit.
        let survives = keep && i <= max && (m.active || m.has_remembered() || has_home_members);
        if survives {
            m.active = true;
            for (cn, team) in m.remembered.iter().copied().enumerate() {
                if team == REMEMBERED_NONE {
                    continue;
                }
                t.client_match[cn] = i as u8;
                t.home[cn] = i as u8;
                t.pending_join[cn] = team;
            }
            m.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
            continue;
        }
        // The id is gone: its clients cannot stay in it, they start in main
        // (their game-side team is restored separately by the base game's
        // session data on reconnect). Its remembered roster dies with it.
        m.active = false;
        m.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
        // The id is gone: its protection and everyone's authorisation to it die
        // with it, so a later match in this slot starts from its own password.
        m.clear_password();
        let id = i as u8;
        // A promoted id above the lowered limit has its clients assigned to
        // main, not to its slot, so both tables are checked here.
        for cn in 0..MAX_CLIENTS {
            if t.home[cn] == id {
                t.home[cn] = MAIN_MATCH;
            }
            if t.client_match[cn] == id {
                t.client_match[cn] = MAIN_MATCH;
            }
            if t.pass_ok[cn] == id {
                t.pass_ok[cn] = MAIN_MATCH;
            }
        }
    }
    t.player_score = [0; MAX_CLIENTS];
    t.owned_count = 0;
    t.rebuilt_stamp = 0;
    // The bases mirror the game's last `CS_PLAYERS` broadcasts; the new round
    // re-sends them as each client connects (and `send_all_overrides_to_client`
    // falls back to the live configstring meanwhile), so the old round's copies
    // must not be pushed as if they were current.
    t.cs_players_base = core::array::from_fn(|_| Vec::new());
    // The record of what each viewer holds is about the old gamestates: every
    // client reconnects into a fresh one after the restart.
    for viewer in t.cs_players_sent.iter_mut() {
        for slot in viewer.iter_mut() {
            slot.clear();
        }
    }
    // The reconnect's gamestate sets this again per client; until then a full
    // re-push must not assume the base strings are held.
    t.view_bases_from_gamestate = [false; MAX_CLIENTS];
    // Re-arm the score dedup so round-start 0-0 is pushed.
    t.cs_scores_sent = [(i32::MIN, i32::MIN); MAX_CLIENTS];
    // New round: fraglimit handling runs again.
    t.intermission = false;
    t.intermission_boards = [MAIN_MATCH; MAX_CLIENTS];
    t.matches
        .iter()
        .enumerate()
        .any(|(i, m)| i != MAIN_MATCH as usize && m.active)
}

/// The created matches `restore_instances` must rebuild after a carry: every
/// active one inside the live `proxy_parallel_tffas_maxMatches`. Ids above the
/// limit were already closed (and their members returned to main) by `reset_round_state`.
/// Pure so the selection is unit-tested.
fn restorable_instances(matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS], max: usize) -> Vec<u8> {
    (1..=max.min(TOTAL_MATCH_SLOTS - 1))
        .filter(|&i| matches[i].active)
        .map(|i| i as u8)
        .collect()
}

/// `GAME_INIT` post-pass, after the hook layer is attached: give every carried
/// created match its per-instance world back, so the instance a player returns
/// to is the same isolated place it was before the `map_restart` (door, plats,
/// triggers).
///
/// All-or-nothing per instance, as at creation: a match whose set cannot be
/// rebuilt is closed and its members return to main (they still reconnect into
/// the overlays that did come back).
///
/// Requires the `G_Spawn` detour and `G_LINKENTITY` trampoline, i.e. the hook
/// layer attached (`hooks::set_enabled` at the end of `GAME_INIT`), and the
/// pristine module loaded.
pub fn restore_instances() {
    if !state::instances_enabled()
        || crate::original::base() == 0
        || !crate::hooks::engine_sv::attached()
    {
        return;
    }
    let max = max_matches();
    let ids = state::with_state(|s| restorable_instances(&s.tffa.matches, max));
    if ids.is_empty() {
        return;
    }
    let mut restored = 0usize;
    let mut closed = 0usize;
    for id in ids {
        match realize_instance(id) {
            Ok(()) => restored += 1,
            Err(reason) => {
                closed += 1;
                eprintln!(
                    "----- proxy-rs: instance {id} could not be rebuilt after map_restart ({reason}) — closing it, its members return to main"
                );
                discard_instance(id);
            }
        }
        // The players have not reconnected yet (`GAME_CLIENT_CONNECT` comes
        // after the settle frames), so there is no view or team to refresh.
    }
    eprintln!(
        "----- proxy-rs: parallel TFFA after map_restart: {restored} instance(s) rebuilt, {closed} closed"
    );
}

/// Close one carried instance whose world could not be rebuilt: reset its slot
/// and return its members to main, without the broadcasts `close_instance`
/// makes (no client is connected yet at this point).
fn discard_instance(id: u8) {
    if id == MAIN_MATCH || id as usize >= TOTAL_MATCH_SLOTS {
        return;
    }
    crate::teamlock::clear_match(id);
    state::with_state(|s| {
        // Nothing of this instance is live (a failed rebuild unwinds its
        // clones), but a stale piece of the old round's bookkeeping must not
        // keep a tag alive.
        s.tffa.world_release |= 1u32 << id;
        let moved = close_instance_state(
            &mut s.tffa.matches,
            &mut s.tffa.client_match,
            &mut s.tffa.home,
            &mut s.tffa.pass_ok,
            &mut s.tffa.player_score,
            id,
        );
        // The members return to main: they must reconnect there as spectators,
        // not be auto-joined to the team the lost instance remembered.
        for cn in moved {
            if let Some(pending) = s.tffa.pending_join.get_mut(cn as usize) {
                *pending = REMEMBERED_NONE;
            }
        }
    });
}
/// Clear all TFFA state for a fresh first-time connect (the slot may have
/// been used by a different player before).
pub fn on_client_connect(client_num: c_int, first_time: bool) {
    // The reconnect burst that follows a `map_restart` runs after the engine's
    // settle frames (`SV_MapRestart_f`, `sv_ccmds.cpp:306-349`); its first
    // connect ends the grace window, so the next frame sweeps empty matches
    // normally. Cleared for a first-time connect too: a brand-new player on a
    // carried server means the burst is over (or never had anyone to bring
    // back).
    state::with_state(|s| s.tffa.restart_grace_frames = 0);
    if !first_time || !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return;
    }
    // A fresh client in this slot is not the previous occupant: no finished
    // instance may remember them, and no pending auto-join survives.
    forget_client_everywhere(client_num);
    state::with_state(|s| {
        s.tffa.score_requested[client_num as usize] = false;
        s.tffa.client_match[client_num as usize] = MAIN_MATCH;
        s.tffa.player_score[client_num as usize] = 0;
        s.tffa.cs_players_base[client_num as usize].clear();
        for slot in s.tffa.cs_players_sent[client_num as usize].iter_mut() {
            slot.clear();
        }
        s.tffa.cs_scores_sent[client_num as usize] = (i32::MIN, i32::MIN);
        s.tffa.viewer_match_cache[client_num as usize] = MAIN_MATCH;
        s.tffa.intermission_boards[client_num as usize] = MAIN_MATCH;
        s.tffa.view_bases_from_gamestate[client_num as usize] = false;
        s.tffa.deferred_begin[client_num as usize] = false;
        s.tffa.pending_view_refresh[client_num as usize] = false;
        s.tffa.vote_shown[client_num as usize] = VOTE_SHOWN_NONE;
        s.tffa.time_shown[client_num as usize] = VOTE_SHOWN_NONE;
        // A reused slot has not voted or readied in anything (D-032, D-033).
        for m in s.tffa.matches.iter_mut() {
            m.vote.voted[client_num as usize] = false;
            m.inter_ready[client_num as usize] = false;
        }
        s.tffa.inter_buttons[client_num as usize] = 0;
        s.tffa.inter_pm[client_num as usize] = false;
    });
}

/// Clear all TFFA state for a disconnecting client.
pub fn on_client_disconnect(client_num: c_int) {
    if !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return;
    }
    forget_client_everywhere(client_num);
    state::with_state(|s| {
        s.tffa.score_requested[client_num as usize] = false;
        s.tffa.client_match[client_num as usize] = MAIN_MATCH;
        s.tffa.player_score[client_num as usize] = 0;
        s.tffa.cs_players_base[client_num as usize].clear();
        for slot in s.tffa.cs_players_sent[client_num as usize].iter_mut() {
            slot.clear();
        }
        s.tffa.cs_scores_sent[client_num as usize] = (i32::MIN, i32::MIN);
        s.tffa.viewer_match_cache[client_num as usize] = MAIN_MATCH;
        s.tffa.intermission_boards[client_num as usize] = MAIN_MATCH;
        s.tffa.view_bases_from_gamestate[client_num as usize] = false;
        s.tffa.deferred_begin[client_num as usize] = false;
        s.tffa.pending_view_refresh[client_num as usize] = false;
        s.tffa.vote_shown[client_num as usize] = VOTE_SHOWN_NONE;
        s.tffa.time_shown[client_num as usize] = VOTE_SHOWN_NONE;
        // A reused slot has not voted or readied in anything (D-032, D-033).
        for m in s.tffa.matches.iter_mut() {
            m.vote.voted[client_num as usize] = false;
            m.inter_ready[client_num as usize] = false;
        }
        s.tffa.inter_buttons[client_num as usize] = 0;
        s.tffa.inter_pm[client_num as usize] = false;
    });
    // The slot is free: other viewers' stale prefixed views of it will be
    // refreshed when the game clears `CS_PLAYERS + n` (empty base). Push an
    // immediate restore so a stale `(TFFA N)` does not linger.
    if state::instances_enabled() {
        let viewers: Vec<c_int> = state::with_state(|s| {
            (0..MAX_CLIENTS as c_int)
                .filter(|v| s.clients[*v as usize].is_connected)
                .collect()
        });
        for viewer in viewers {
            push_cs_players(viewer, client_num as usize, b"");
        }
    }
}

/// Push the current per-viewer overrides to a client that just began
/// (it received the server gamestate with base strings; these corrections
/// apply its match's scores and prefixed outsiders).
///
/// A client a `map_restart` re-created a finished instance for also gets
/// auto-joined to the team it played for before the match ended (D-006.10);
/// that runs first so the overrides below are built from the final team and
/// instance.
pub fn on_client_begin(client_num: c_int) {
    if !state::instances_enabled() {
        return;
    }
    // The new gamestate carries the engine's own `CS_LEVEL_START_TIME` and
    // `CS_SERVERINFO`, overwriting the per-viewer values (or they were sent
    // before it): re-push them once the client is in the world (D-032).
    if (0..MAX_CLIENTS as c_int).contains(&client_num) {
        state::with_state(|s| s.tffa.time_shown[client_num as usize] = VOTE_SHOWN_NONE);
    }
    // The `map_restart` reconnect burst queues the game's own per-client
    // broadcasts for every retained client before anyone acknowledges them
    // (`SV_MapRestart_f`, `sv_ccmds.cpp:306-349`). Running the auto-join (a
    // pristine `SetTeam` → `ClientUserinfoChanged`/`ClientBegin`, three more
    // broadcasts to *every* client) and the override push here on top of that
    // burst is what overflowed the 128-slot reliable window with a populated
    // server, dropped clients and made real clients print
    // `CL_GetServerCommand: a reliable command was cycled out` (D-006.12).
    // Defer both to the first frame after the burst; the client is already
    // active (the pristine `ClientBegin` ran), so a frame's delay is invisible.
    let (burst, pressured) = (
        state::with_state(|s| s.tffa.restart_burst),
        reliable_pressure(client_num),
    );
    if burst || pressured {
        if (0..MAX_CLIENTS as c_int).contains(&client_num) {
            state::with_state(|s| {
                s.tffa.deferred_begin[client_num as usize] = true;
                if s.tffa.restart_burst {
                    s.tffa.restart_burst_connects = true;
                }
            });
        }
        return;
    }
    restore_pending_join(client_num);
    send_all_overrides_to_client(client_num);
}

/// Advance the `map_restart` burst state machine once per `GAME_RUN_FRAME`
/// (called from [`on_frame_start`], before the frame is forwarded).
///
/// `SV_MapRestart_f` reconnects every retained client in one engine frame and
/// then runs one trailing `GAME_RUN_FRAME` in the *same* engine frame, before
/// any client acknowledgement is read. The deferred work may therefore only
/// start on the `GAME_RUN_FRAME` after that trailing one. The sequence the
/// proxy observes is: settle frames (no `GAME_CLIENT_BEGIN`), the reconnect
/// loop (begins, no frame), the trailing frame (the first frame after a begin),
/// then the first real frame.
fn advance_restart_burst() {
    state::with_state(|s| advance_restart_burst_state(&mut s.tffa));
}

/// The state-machine half of [`advance_restart_burst`], split out so the
/// sequence is unit-tested without an engine.
fn advance_restart_burst_state(t: &mut state::TffaState) {
    if !t.restart_burst {
        return;
    }
    t.restart_burst_frames = t.restart_burst_frames.saturating_add(1);
    if t.restart_burst_connects && !t.restart_burst_trailing {
        // The engine's trailing settle frame: clients are reconnected but
        // nobody has acknowledged the burst yet.
        t.restart_burst_trailing = true;
        return;
    }
    let trailing_seen = t.restart_burst_trailing;
    let bounded = t.restart_burst_frames >= RESTART_BURST_MAX_FRAMES;
    if trailing_seen || bounded {
        // The burst is over. The per-client reliable-window check still keeps
        // the deferred work off until each client's acknowledgement of the
        // burst has been read (`Com_EventLoop` runs before the next frame's
        // `GAME_RUN_FRAME`), so the first real frame may safely start draining.
        t.restart_burst = false;
        t.restart_burst_connects = false;
        t.restart_burst_trailing = false;
        t.restart_burst_frames = 0;
    }
}

/// Run the `GAME_CLIENT_BEGIN` work a full reliable window deferred, plus any
/// `cs` correction dropped by [`send_cs_to_client`], for the clients whose
/// window now has room. Called once per game frame before the early returns in
/// [`on_run_frame_post`], so a pending auto-join/refresh is never starved by
/// the intermission or settle-window gates.
fn drain_deferred_client_work() {
    if state::with_state(|s| s.tffa.restart_burst) {
        return;
    }
    let candidates: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| {
                let i = *v as usize;
                s.clients[i].is_connected
                    && (s.tffa.deferred_begin[i] || s.tffa.pending_view_refresh[i])
            })
            .collect()
    });
    let mut budget = DEFERRED_BEGINS_PER_FRAME;
    for viewer in candidates {
        if budget == 0 || reliable_pressure(viewer) {
            continue;
        }
        let begin = state::with_state(|s| {
            core::mem::replace(&mut s.tffa.deferred_begin[viewer as usize], false)
        });
        // The refresh flag is cleared before the push so a correction that
        // trips the limit again re-arms it from `send_cs_to_client`.
        state::with_state(|s| s.tffa.pending_view_refresh[viewer as usize] = false);
        if begin {
            restore_pending_join(viewer);
        }
        send_all_overrides_to_client(viewer);
        budget -= 1;
    }
}

/// Bump the frame stamp so the owned-entity cache is rebuilt once per game
/// frame (called from `GAME_RUN_FRAME` before the frame is forwarded).
pub fn on_frame_start() {
    state::with_state(|s| s.tffa.frame_stamp = s.tffa.frame_stamp.wrapping_add(1));
    // Track the `map_restart` reconnect burst so the deferred per-viewer work
    // only starts on the first frame whose acknowledgements have been read
    // (D-006.12).
    advance_restart_burst();
    // `proxy_parallel_tffas_enable` turned off since the last frame (the cvar
    // mirror was just refreshed): dissolve every created match before the game
    // runs, so no frame plays with the isolation gates off while players are
    // still split across instances.
    //
    // The reverse edge matters for D-035: main was seeded with the server's
    // globals at `GAME_INIT` while the feature was off, and that seed must not
    // time out main after the feature is switched on.
    let (turned_off, turned_on) = state::with_state(|s| {
        let was_on = s.tffa.enable_latched;
        let now_on = state::cvar_integer_in(s, CVAR_TFFA_ENABLE) != 0;
        let off = enable_turned_off(&mut s.tffa.enable_latched, now_on);
        let on = !was_on && now_on;
        if on {
            reset_main_limits_for_parallel_tffa(&mut s.tffa);
        }
        (off, on)
    });
    if turned_off {
        disable_parallel_tffa();
    }
    if turned_on {
        push_time_to_instance(MAIN_MATCH);
    }
    // Closed instances give their clones back here, between game frames. Not
    // gated on `enabled()`: a disable queues its releases a moment before this
    // and `enabled()` is already false by then.
    drain_world_releases();
    // Per-instance `map_restart` (D-032): the queued instances have just given
    // their clones back, so a created one is rebuilt here and every member
    // respawned before the frame runs.
    apply_pending_restarts();
    if state::instances_enabled() {
        clamp_global_scores();
        // Defensive: a spawn recorded by a call that never reached its close
        // (nothing should) is classified rather than carried into the next map.
        flush_pending_spawns();
    }
}

/// Remember this frame's `proxy_parallel_tffas_enable` value and report a
/// non-zero → zero edge (an admin turned parallel TFFA off). Pure so the edge is unit-tested.
fn enable_turned_off(latched: &mut bool, now_on: bool) -> bool {
    let off = *latched && !now_on;
    *latched = now_on;
    off
}

/// `proxy_parallel_tffas_enable` was turned on mid-map: main becomes a parallel
/// TFFA match, so the limits it was seeded with at `GAME_INIT` (the server's
/// globals) no longer apply (D-035). No created match can exist here — a
/// disable closes every one — so main is the only seed to drop. Pure so the
/// mid-map edge is unit-tested.
fn reset_main_limits_for_parallel_tffa(t: &mut state::TffaState) {
    let m = &mut t.matches[MAIN_MATCH as usize];
    m.frag_limit = 0;
    m.time_limit = 0;
    m.base_frag_limit = 0;
    m.base_time_limit = 0;
    // The whole-server rule path never wrote this (it writes the cvars), but a
    // stale per-match rule from before a disable would look "already applied"
    // and keep main at `0/0`; let the per-frame reconciler re-apply it.
    m.team_rule = None;
    // A pending end queued by the inherited limit is cancelled before it
    // enters the damage-void window.
    m.end_queued_at = 0;
}

/// The created matches an admin disable closes: every active one. Main (id 0)
/// is implicit and stays. Pure so the selection is unit-tested.
fn created_matches_to_close(matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS]) -> Vec<u8> {
    matches
        .iter()
        .enumerate()
        .filter(|(i, m)| *i != MAIN_MATCH as usize && m.active)
        .map(|(i, _)| i as u8)
        .collect()
}

/// `proxy_parallel_tffas_enable` was turned off: hand the main game's score back
/// to the game, close every created match, and return its members to the main game as
/// spectators, telling each of them what happened. Main (id 0) stays — it is
/// the pristine map's own game.
///
/// Runs at `GAME_RUN_FRAME` start, before the frame is forwarded: from this
/// frame on `tffa::enabled()` is false, so every isolation gate is open and an
/// instance left standing would be visible, solid and damageable from main.
/// The per-viewer configstring overrides of the last TFFA frame (prefixed
/// outsider names, forced-spectator teams, per-match HUD tallies) are undone at
/// the end, so every client is back on the server's own strings.
fn disable_parallel_tffa() {
    let created = state::with_state(|s| created_matches_to_close(&s.tffa.matches));
    if !created.is_empty() {
        close_created_matches(&created);
    }
    // Main keeps playing, so the score the game owns again is main's: while the
    // overlay ran, `level.teamScores` was held at `0` and main's tally lived
    // proxy-side (D-006.3). Restoring it keeps the running score instead of
    // dropping the map to 0-0, and it is what the per-viewer HUD push below
    // carries to every client (they are all in main from here on).
    let (red, blue) = restore_main_global_scores();
    restore_pristine_views(red, blue);
    // A match intermission in progress ends with the overlay: restore the
    // clients' `pm_type` before the state is cleared (D-033).
    let frozen: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS)
            .filter(|cn| s.tffa.inter_pm[*cn])
            .map(|cn| cn as c_int)
            .collect()
    });
    for client_num in frozen {
        restore_client_pm(client_num);
    }
    state::with_state(|s| {
        // The stored bases and caches belong to the overlay that just ended: a
        // later re-enable falls back to the live server strings and starts with
        // a clean dedup.
        s.tffa.cs_players_base = core::array::from_fn(|_| Vec::new());
        for viewer in s.tffa.cs_players_sent.iter_mut() {
            for slot in viewer.iter_mut() {
                slot.clear();
            }
        }
        s.tffa.view_bases_from_gamestate = [false; MAX_CLIENTS];
        s.tffa.cs_scores_sent = [(i32::MIN, i32::MIN); MAX_CLIENTS];
        s.tffa.viewer_match_cache = [MAIN_MATCH; MAX_CLIENTS];
        s.tffa.intermission_boards = [MAIN_MATCH; MAX_CLIENTS];
        s.tffa.restart_grace_frames = 0;
        // The disable dissolves the overlay: a finished match's remembered
        // roster and every client's identity (D-006.10, D-006.11) must not bring
        // an instance back after a later re-enable. Main hosts its own id again.
        for m in s.tffa.matches.iter_mut() {
            m.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
            m.clear_password();
            // No match intermission survives the overlay either (D-033).
            m.intermission_at = 0;
            m.inter_ready = [false; MAX_CLIENTS];
            m.inter_ready_since = 0;
        }
        s.tffa.home = [MAIN_MATCH; MAX_CLIENTS];
        s.tffa.pass_ok = [MAIN_MATCH; MAX_CLIENTS];
        forget_all_given_passwords(&mut s.tffa);
        s.tffa.main_origin = MAIN_MATCH;
        s.tffa.pending_join = [REMEMBERED_NONE; MAX_CLIENTS];
        s.tffa.deferred_begin = [false; MAX_CLIENTS];
        s.tffa.pending_view_refresh = [false; MAX_CLIENTS];
        // Main keeps playing: a pending end-of-match delay from before the
        // disable must not void its damage after a later re-enable.
        s.tffa.matches[MAIN_MATCH as usize].end_queued_at = 0;
        // Nor does an old clock/vote survive the disable (D-032).
        s.tffa.matches[MAIN_MATCH as usize].started_at = 0;
        s.tffa.matches[MAIN_MATCH as usize].vote = state::TffaVote::default();
        s.tffa.local_restart = 0;
        s.tffa.vote_shown = [VOTE_SHOWN_NONE; MAX_CLIENTS];
        s.tffa.time_shown = [VOTE_SHOWN_NONE; MAX_CLIENTS];
        s.tffa.time_resync = false;
        s.tffa.inter_buttons = [0; MAX_CLIENTS];
        s.tffa.inter_pm = [false; MAX_CLIENTS];
        // Gameplay while the feature is off can spawn interactive entities no
        // tag covers, so a later re-enable must re-measure the map (the
        // measured tag set is what an instance clones).
        s.tffa.world_scanned = false;
    });
    // The per-viewer vote boxes belonged to the overlay too (D-032): give every
    // client the game's own stock vote state again.
    sync_vote_views();
    // The per-viewer timer/serverinfo overrides belong to the overlay as well
    // (D-032): restore the engine's own values.
    restore_global_time_views();
}

/// Close the `created` matches: announce each on the engine log, deactivate the
/// slots (queuing their per-instance worlds for release) and move their members
/// to the main game. A member who was playing is sent to the spectator team with
/// an explanation (see `disable_notice`); one who was already spectating is
/// returned to main with the shorter notice.
fn close_created_matches(created: &[u8]) {
    let (connected, playing) = client_census();
    // Members per match, taken before the close returns them to main.
    let groups: Vec<(u8, Vec<c_int>)> = state::with_state(|s| {
        created
            .iter()
            .map(|&id| {
                let members = s
                    .tffa
                    .client_match
                    .iter()
                    .enumerate()
                    .filter(|(i, m)| **m == id && connected[*i])
                    .map(|(i, _)| i as c_int)
                    .collect();
                (id, members)
            })
            .collect()
    });
    for (id, group) in &groups {
        let (red, blue) = state::with_state(|s| {
            let m = &s.tffa.matches[*id as usize];
            (m.red, m.blue)
        });
        eprintln!(
            "----- proxy-rs: parallel TFFA disabled — closed instance {id} ({red}-{blue}), {} member(s) sent to the main game",
            group.len()
        );
    }
    // The overlay goes first: from here on every proxy view of the server is the
    // main game's, and the per-viewer pushes below are the last TFFA-era writes
    // of this round.
    state::with_state(|s| {
        for (id, _) in &groups {
            s.tffa.world_release |= 1u32 << id;
            close_instance_state(
                &mut s.tffa.matches,
                &mut s.tffa.client_match,
                &mut s.tffa.home,
                &mut s.tffa.pass_ok,
                &mut s.tffa.player_score,
                *id,
            );
        }
    });
    // A closed instance's team lock goes with it, so a later match reusing the
    // slot does not inherit the old match's caps.
    for (id, _) in &groups {
        crate::teamlock::clear_match(*id);
    }
    // Spectator move and explanation. These call into the game (`SetTeam` →
    // `ClientUserinfoChanged` → `CS_PLAYERS`) and back into the proxy, so no
    // state lock may be held here.
    for (id, group) in &groups {
        for &cn in group {
            let was_playing = playing[cn as usize];
            if was_playing {
                // The same move as `/team spectator`: the player suicides and
                // respawns spectating. Refused only for a slot with no live
                // game entity, which has nothing to move.
                set_client_spectator(cn);
            }
            reset_slot_stats(cn);
            tell(cn, &disable_notice(*id, was_playing));
        }
    }
}

/// Hand the pristine team tallies back to the game with main's score, and
/// return that score. While parallel TFFA ran, `level.teamScores` was kept
/// neutralised (D-006.3) so the pristine `CheckExitRules` never fired early;
/// from the disable on the game owns them again, so `0-0` would read as a score
/// reset for the one remaining (main) game.
///
/// Safe with respect to `CheckExitRules`: main's tally is the value the proxy
/// itself compared against the shared `fraglimit` every frame, so a main game
/// that had reached the limit was already ended/promoted before a disable can
/// be observed at the next frame start.
fn restore_main_global_scores() -> (i32, i32) {
    let (red, blue) = state::with_state(|s| {
        let m = &s.tffa.matches[MAIN_MATCH as usize];
        (m.red, m.blue)
    });
    let level = crate::original::level_address();
    if level != 0 {
        // SAFETY: `level` is the game's `level_locals_t` (0 checked above).
        unsafe { write_global_team_scores(level, red, blue) };
    }
    (red, blue)
}

/// Write main's tally into the game's `level.teamScores` slots (the same fields
/// `neutralise_global` subtracts from). Split out from
/// `restore_main_global_scores` so the write is unit-tested on a scratch
/// buffer, and so it is obvious the disable restores *main's* score instead of
/// leaving the neutralised `0-0`.
///
/// # Safety
/// `level` must point to the game's live `level_locals_t`.
unsafe fn write_global_team_scores(level: usize, red: i32, blue: i32) {
    unsafe {
        core::ptr::write_unaligned(
            (level + crate::sdk::OFFSET_LEVEL_TEAM_SCORES_RED) as *mut c_int,
            red,
        );
        core::ptr::write_unaligned(
            (level + crate::sdk::OFFSET_LEVEL_TEAM_SCORES_BLUE) as *mut c_int,
            blue,
        );
    }
}

/// `print` text explaining a disable to one member of a closed match: the
/// players moved out of it are told they are spectators now and how to play
/// again, a member who was already spectating only that the match is gone.
fn disable_notice(match_id: u8, was_playing: bool) -> String {
    if was_playing {
        format!(
            "print \"Parallel TFFA was disabled by the server: match {match_id} was closed and you have been moved to spectator. Use /team red or /team blue to rejoin the main game.\n\""
        )
    } else {
        format!(
            "print \"Parallel TFFA was disabled by the server: match {match_id} was closed. You are now watching the main game.\n\""
        )
    }
}

/// Undo the per-viewer configstring overrides after a disable: every connected
/// client gets the server's own `CS_PLAYERS + n` strings and the `(red, blue)`
/// tallies the game owns again (main's), so no `(TFFA n)` prefix,
/// forced-spectator outsider or per-match HUD tally outlives the feature.
///
/// The engine's own `CS_SCORES1/2` configstrings are not touched: the next
/// pristine `CalculateRanks` (any frag, connect, team change) rewrites them from
/// the `level.teamScores` value just restored, and a client that connects
/// meanwhile gets them from that same call before its gamestate is sent.
fn restore_pristine_views(red: i32, blue: i32) {
    let connected = connected_clients();
    let viewers: Vec<c_int> = (0..MAX_CLIENTS as c_int)
        .filter(|v| connected[*v as usize])
        .collect();
    if viewers.is_empty() {
        return;
    }
    let bases: [Option<Vec<u8>>; MAX_CLIENTS] =
        core::array::from_fn(|slot| get_live_cs_players(slot as i32));
    let red = red.to_string();
    let blue = blue.to_string();
    for viewer in viewers {
        for (slot, base) in bases.iter().enumerate() {
            if let Some(base) = base {
                send_cs_to_client_bytes(viewer, CS_PLAYERS + slot as i32, base);
            }
        }
        send_cs_to_client(viewer, CS_SCORES1, &red);
        send_cs_to_client(viewer, CS_SCORES2, &blue);
    }
}

/// Whether the shared timelimit has expired, mirroring pristine
/// `CheckExitRules` (`g_main.c:2664-2677`): `timelimit > 0`, not warmup, and
/// `level.time - level.startTime >= timelimit * 60000`.
///
/// With parallel TFFA on the server timelimit is ignored (D-035): it neither
/// caps the map nor forces matches to sudden death, because each match owns
/// its clock (D-032).
fn timelimit_expired() -> bool {
    // SAFETY: engine syscall registered.
    let minutes = unsafe { crate::syscall::cvar_variable_integer_value(c"timelimit") };
    let level = crate::original::level_address();
    if level == 0 {
        return false;
    }
    // SAFETY: level is the game's level_locals_t; all three fields are ints.
    let (time, start, warmup) = unsafe {
        (
            read_i32(level + crate::sdk::OFFSET_LEVEL_TIME),
            read_i32(level + crate::sdk::OFFSET_LEVEL_START_TIME),
            read_i32(level + crate::sdk::OFFSET_LEVEL_WARMUP_TIME),
        )
    };
    global_timelimit_expired(minutes, time, start, warmup != 0, !enabled())
}

/// The pristine shared-timelimit rule of [`timelimit_expired`], pure so the
/// "parallel TFFA ignores the global ceiling" rule is unit-tested without an
/// engine. `globals_apply` is false when the server-wide limit does not govern
/// the round (parallel TFFA on).
fn global_timelimit_expired(
    minutes: i32,
    time: i32,
    start: i32,
    warmup: bool,
    globals_apply: bool,
) -> bool {
    if !globals_apply || minutes <= 0 || warmup {
        return false;
    }
    // i64: a large admin `timelimit` must not wrap the multiplication.
    i64::from(time) - i64::from(start) >= i64::from(minutes) * 60_000
}

/// `level.time` in milliseconds (0 when the level block is not located yet).
pub(crate) fn level_time() -> i32 {
    let level = crate::original::level_address();
    if level == 0 {
        return 0;
    }
    // SAFETY: level is the game's `level_locals_t`; `time` is an int.
    unsafe { read_i32(level + crate::sdk::OFFSET_LEVEL_TIME) }
}

/// Pristine `INTERMISSION_DELAY_TIME` (`g_local.h:41`): after `LogExit` queues
/// the end of the game, `CheckExitRules` keeps forwarding frames for one
/// second before `BeginIntermission` runs. The shipped binary compares against
/// `0x3e8` (`0x88b8c`). During that window pristine `G_Damage` returns early
/// ("don't allow any extra scoring", `g_combat.c:4520-4524`), which is the
/// "damage is void before the game ends" behaviour a per-match TFFA end keeps.
pub const END_DELAY_MS: i32 = 1000;

/// One frame's outcome decision for an active match: `Some(reason)` when the
/// match's end must be applied **this** frame, `None` while it is still
/// playing or still inside the end-of-match delay.
///
/// The first frame a limit is hit records `end_queued_at` (the pristine
/// `LogExit` → `BeginIntermission` delay). Later frames keep returning `None`
/// until [`END_DELAY_MS`] elapsed; the match then stays in the proxy tables
/// (and its scoreboard) until the caller finalises it. A limit that no longer
/// applies (an admin raised `fraglimit` inside the window) cancels the pending
/// end. Pure so the delay is unit-tested.
fn queued_finish(
    m: &mut state::TffaMatch,
    reason: Option<&'static str>,
    now: i32,
) -> Option<&'static str> {
    let Some(reason) = reason else {
        m.end_queued_at = 0;
        return None;
    };
    if m.end_queued_at == 0 {
        // `level.time` is far past 0 in play; the clamp only keeps 0 meaning
        // "not queued" on a fabricated/rewound clock.
        m.end_queued_at = now.max(1);
        return None;
    }
    (now - m.end_queued_at >= END_DELAY_MS).then_some(reason)
}

/// Any active match whose outcome is decided but whose end has not been
/// applied yet. The map must not run its final intermission while one is
/// pending (the matches still owe their one-second end window).
fn any_match_ending(matches: &[state::TffaMatch]) -> bool {
    matches.iter().any(|m| m.ending())
}

/// Why an active match ends this frame: its own fraglimit, or its own clock
/// once it expired **and the match is no longer tied**. A tied match keeps
/// playing (per-match sudden death); it ends as soon as a frag makes the teams
/// differ. `None` means it continues.
fn match_finish_reason(
    red: i32,
    blue: i32,
    fraglimit: i32,
    time_expired: bool,
) -> Option<&'static str> {
    if fraglimit_hit(red, blue, fraglimit) {
        Some("fraglimit")
    } else if time_expired && red != blue {
        Some("timelimit")
    } else {
        None
    }
}

/// Whether any active match still needs the map: tied **and** with at least
/// one playing client (a tied match left with spectators only can never
/// untie). Once this is false after the timelimit, every game is over and the
/// map restarts normally. D-032 shared-ceiling helper; under D-035 the server
/// timelimit never applies with parallel TFFA on, so nothing feeds it a
/// non-zero limit any more.
fn has_continuing_match(
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &[u8; MAX_CLIENTS],
    playing: &[bool; MAX_CLIENTS],
) -> bool {
    matches.iter().enumerate().any(|(id, m)| {
        m.active
            && !m.in_intermission()
            && m.red == m.blue
            && client_match
                .iter()
                .zip(playing)
                .any(|(cm, playing)| *playing && *cm == id as u8)
    })
}

/// Lowest-id active created match with connected members, for promoting into
/// the main slot when main ends. Pure so the closure path is unit-testable.
#[allow(dead_code)] // legacy return-to-spectator path, superseded by D-033
fn promotion_candidate(
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &[u8; MAX_CLIENTS],
    connected: &[bool; MAX_CLIENTS],
    max: usize,
) -> Option<(u8, i32, i32, Vec<c_int>)> {
    for i in 1..=max {
        if i >= matches.len() {
            break;
        }
        let m = &matches[i];
        if !m.active {
            continue;
        }
        // A match that already hit its limit is ending, not surviving: it must
        // not be promoted into the main slot on its way out.
        if m.ending() {
            continue;
        }
        let members: Vec<c_int> = client_match
            .iter()
            .enumerate()
            .filter(|(ci, mm)| **mm == i as u8 && connected[*ci])
            .map(|(ci, _)| ci as c_int)
            .collect();
        if members.is_empty() {
            continue;
        }
        return Some((i as u8, m.red, m.blue, members));
    }
    None
}

/// Migrate a promoted match's tallies and members into the main slot: main
/// carries the surviving game, the promoted id becomes an inactive empty slot,
/// and its members are assigned to main. The old main's members were already
/// sent to spectator before this runs (`move_match_to_spectator`), so both
/// groups end up in the surviving (main) game as players or spectators.
#[allow(dead_code)] // legacy return-to-spectator path, superseded by D-033
fn promote_into_main(
    matches: &mut [state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &mut [u8; MAX_CLIENTS],
    id: u8,
    red: i32,
    blue: i32,
    members: &[c_int],
) {
    let (
        frag_limit,
        time_limit,
        base_frag_limit,
        base_time_limit,
        team_rule,
        started_at,
        vote,
        intermission_at,
        inter_ready,
        inter_ready_since,
    ) = {
        let promoted = &matches[id as usize];
        (
            promoted.frag_limit,
            promoted.time_limit,
            promoted.base_frag_limit,
            promoted.base_time_limit,
            promoted.team_rule,
            promoted.started_at,
            promoted.vote,
            promoted.intermission_at,
            promoted.inter_ready,
            promoted.inter_ready_since,
        )
    };
    let main = &mut matches[MAIN_MATCH as usize];
    main.red = red;
    main.blue = blue;
    main.active = true;
    // The main slot now carries the promoted *continuing* game: its own
    // pending end (the reason it is being replaced) must not void the new
    // game's damage.
    main.end_queued_at = 0;
    // The surviving game keeps its own limits, clock and vote (D-032):
    // promotion is not a new match.
    main.frag_limit = frag_limit;
    main.time_limit = time_limit;
    main.base_frag_limit = base_frag_limit;
    main.base_time_limit = base_time_limit;
    main.team_rule = team_rule;
    main.started_at = started_at;
    main.vote = vote;
    main.intermission_at = intermission_at;
    main.inter_ready = inter_ready;
    main.inter_ready_since = inter_ready_since;
    let promoted = &mut matches[id as usize];
    promoted.red = 0;
    promoted.blue = 0;
    promoted.active = false;
    promoted.end_queued_at = 0;
    promoted.frag_limit = 0;
    promoted.time_limit = 0;
    promoted.base_frag_limit = 0;
    promoted.base_time_limit = 0;
    promoted.team_rule = None;
    promoted.started_at = 0;
    promoted.vote = state::TffaVote::default();
    promoted.intermission_at = 0;
    promoted.inter_ready = [false; MAX_CLIENTS];
    promoted.inter_ready_since = 0;
    // The promoted game continues as main; the slot it came from is free and
    // remembers nobody.
    promoted.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
    for cn in members {
        if let Some(slot) = client_match.get_mut(*cn as usize) {
            *slot = MAIN_MATCH;
        }
    }
}

/// A new TFFA may not be created once the shared timelimit expired: the map
/// is winding down (untied matches are closed, a tied one is in sudden death)
/// and must end, not grow a fresh game. Pure for the `cmd_create` test.
/// Retained from D-032; under D-035 the shared limit never expires with
/// parallel TFFA on, so creation is always allowed.
fn create_allowed(timelimit_expired: bool) -> bool {
    !timelimit_expired
}

/// One match's end-of-match facts, captured from the live game state before
/// anything is moved or reset: the connected members, the team each of them
/// played for, and the per-team name lists for the announcement. Shared by the
/// per-match finish path and by [`finish_map_keeping_matches`].
struct Finished {
    /// The TFFA id the game belongs to: `id` for a created match, and
    /// `TffaState::main_origin` for the main slot (a game promoted into it
    /// keeps its own id, D-006.11).
    identity: u8,
    red: i32,
    blue: i32,
    /// `"fraglimit"` or `"timelimit"` (for the end-of-match line).
    reason: &'static str,
    members: Vec<c_int>,
    red_names: Vec<String>,
    blue_names: Vec<String>,
}

/// Snapshot one match's end-of-match facts. `connected` keeps free slots out:
/// they default to main and would otherwise inflate a finish to 30 "members"
/// (reliable overflow + `SetTeam` on empty entities).
fn collect_result(
    state: &state::ProxyState,
    id: u8,
    red: i32,
    blue: i32,
    reason: &'static str,
    connected: &[bool; MAX_CLIENTS],
) -> Finished {
    let members: Vec<c_int> = state
        .tffa
        .client_match
        .iter()
        .enumerate()
        .filter(|(i, m)| **m == id && connected[*i])
        .map(|(i, _)| i as c_int)
        .collect();
    // Team split + names from the stored CS_PLAYERS bases (game `t` team +
    // `n` netname at last update).
    let mut red_names = Vec::new();
    let mut blue_names = Vec::new();
    for cn in &members {
        let base = &state.tffa.cs_players_base[*cn as usize];
        let team = if base.is_empty() {
            None
        } else {
            info_value_bytes(base, b"t")
                .and_then(|t| core::str::from_utf8(t).ok()?.parse::<i32>().ok())
        };
        let name = if base.is_empty() {
            format!("player{cn}")
        } else {
            // The announcement text is a `String`; the stored base is raw
            // bytes. Announcements keep the previous lossy rendering (a
            // legacy byte shows as U+FFFD there); the scoreboard itself gets
            // the raw value through the `cs` path.
            let raw = String::from_utf8_lossy(info_value_bytes(base, b"n").unwrap_or_default());
            announce_name(&raw)
        };
        match team {
            Some(TEAM_RED) => red_names.push(name),
            Some(TEAM_BLUE) => blue_names.push(name),
            _ => {}
        }
    }
    Finished {
        identity: if id == MAIN_MATCH {
            state.tffa.main_origin
        } else {
            id
        },
        red,
        blue,
        reason,
        members,
        red_names,
        blue_names,
    }
}

/// Human label for a game's TFFA id in announcements: always `TFFA <id>`,
/// including the main slot (`TFFA 0`). Which slot is "main" is an
/// implementation detail the players never need; a created match promoted into
/// the main slot keeps its own id (D-006.11).
fn match_label(identity: u8) -> String {
    format!("TFFA {identity}")
}

/// Whether the shared timelimit is ending the **whole map**: the limit expired
/// and no active match is still tied with a player who could untie it. Every
/// game is decided, so there is nothing left to play for; the map ends as a
/// whole (one intermission, every match intact) instead of ending match by
/// match, which would move each instance's players to main as spectators
/// before the final `scores` message and hand them main's board.
/// Pure so the choice is unit-tested. Retained from D-032; D-035 stops the
/// shared limit from ever expiring under parallel TFFA.
fn map_ends_at_timelimit(
    limit_expired: bool,
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &[u8; MAX_CLIENTS],
    playing: &[bool; MAX_CLIENTS],
) -> bool {
    limit_expired && !has_continuing_match(matches, client_match, playing)
}

/// Whether some active match is still inside its end-of-match window
/// ([`END_DELAY_MS`]): the map's final intermission must wait for it, exactly
/// like `any_match_ending` gates the per-match path.
fn any_match_waiting(matches: &[state::TffaMatch], now: i32) -> bool {
    matches
        .iter()
        .any(|m| m.ending() && now - m.end_queued_at < END_DELAY_MS)
}

/// End the map while keeping every match — and its members — intact: announce
/// each result, print the per-instance end-game tables, then run the pristine
/// intermission.
///
/// Used when the timelimit expired with no tied match left to play. Under
/// D-035 the server limit is ignored while parallel TFFA runs, so this is the
/// retained D-032 path and no longer reached from `on_run_frame_post`. The
/// per-match path (`move_match_to_spectator`) would deactivate each slot and
/// move its players into main as spectators before `BeginIntermission` builds
/// the final board, so every instance player would read main's scoreboard.
/// Here nothing is moved or reset: `snapshot_intermission_boards` captures each
/// viewer's own match and the `scores` rewrite shows its tallies, and the
/// `map_restart` carry (D-006.8) keeps the instances with their members, so the
/// next round starts in the same game instead of in main as a spectator.
fn finish_map_keeping_matches(connected: &[bool; MAX_CLIENTS]) {
    let results = state::with_state(|s| {
        (0..TOTAL_MATCH_SLOTS)
            .filter(|i| s.tffa.matches[*i].active)
            .map(|i| {
                let m = &s.tffa.matches[i];
                // A match that hit its fraglimit before the timelimit keeps
                // that reason; a tied slot nobody played in ends with the map.
                let reason =
                    match_finish_reason(m.red, m.blue, m.frag_limit, true).unwrap_or("timelimit");
                collect_result(s, i as u8, m.red, m.blue, reason, connected)
            })
            .collect::<Vec<Finished>>()
    });
    for f in &results {
        if f.members.is_empty() {
            continue;
        }
        eprintln!(
            "----- proxy-rs: TFFA {} ended ({}) {}-{} — map over, players keep their own final scoreboard",
            f.identity, f.reason, f.red, f.blue
        );
        let red_list = if f.red_names.is_empty() {
            "-".to_owned()
        } else {
            f.red_names.join(", ")
        };
        let blue_list = if f.blue_names.is_empty() {
            "-".to_owned()
        } else {
            f.blue_names.join(", ")
        };
        let label = match_label(f.identity);
        announce_to_all(&format!(
            "print \"{label} ended ({}): RED {} - BLUE {}. RED: {red_list} | BLUE: {blue_list}. Final scoreboard incoming.\n\"",
            f.reason, f.red, f.blue
        ));
        // Per-instance tables only: the pristine intermission below already
        // prints the standard tables for everyone (main included), as it does
        // for a solo-main finish.
        if f.identity != MAIN_MATCH {
            crate::hooks::game::print_tffa_match_stats(&f.members);
        }
    }
    crate::hooks::game::run_begin_intermission();
}

/// Per-frame: finish each match that hit its own fraglimit, or its own clock
/// (D-032). A tied match keeps playing (per-match sudden death) until a frag
/// separates the teams. The server-wide `timelimit`/`fraglimit` are ignored
/// under parallel TFFA (D-035), so no shared limit ends the map.
/// Sub-match instances are announced with final teams/scores, their members
/// moved back to main as spectators, stats printed to members + spectators.
/// When the main itself finishes, the lowest-id still-played TFFA becomes the
/// new main; with no other active TFFA the map ends via pristine intermission
/// (final scoreboard + standard stats for all). The retained D-032 shared-limit
/// branches ([`finish_map_keeping_matches`]) are no longer reached because
/// `timelimit_expired` is always false here.
/// Runs after the frame is forwarded so scores from this frame are visible.
pub fn on_run_frame_post() {
    // Make cgame load any player model its `CS_PLAYERS` correction deferred
    // (D-006.14). Before the gate/early returns below: the disable path
    // (`restore_pristine_views`) is a mass `CS_PLAYERS` change too.
    flush_deferred_model_loads();
    apply_pending_spectator_anim_flips();
    if !enabled() {
        return;
    }
    // Per-instance votes and their per-viewer box (D-032): run before the
    // intermission/settle early returns so a passed vote is applied and the
    // box is cleared when the map winds down.
    on_admin_frame(level_time());
    // Per-match intermissions (D-033): keep active ones frozen/boarded and
    // resolve ready/exit; restore clients whose match left theirs.
    on_intermission_frame(level_time());
    // Finish the `GAME_CLIENT_BEGIN` work the `map_restart` burst deferred, and
    // any `cs` correction it dropped, now that the clients have acknowledged
    // it (D-006.12). Before the intermission/settle early returns below, which
    // must not starve it.
    drain_deferred_client_work();
    // Game-follow changes adopt a new instance with no proxy command: when a
    // viewer's effective match moves (follow start/stop/switch, or a travel
    // that missed its explicit refresh), re-push prefixed names + scores so
    // the scoreboard follows who you watch.
    let viewers: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    // A global serverinfo/spawn broadcast overwrote the per-viewer timer and
    // limits; re-push every viewer's own match values.
    if state::with_state(|s| core::mem::take(&mut s.tffa.time_resync)) {
        push_all_client_times();
    }
    for v in viewers {
        let eff = effective_match(v);
        let known = state::with_state(|s| s.tffa.viewer_match_cache[v as usize]);
        if eff != known {
            refresh_cs_players_for_viewer(v);
        }
        // Per-viewer timer + limits (D-032): a join, a follow change or a match
        // switch points the stock client at that match's `level.time` base and
        // its `timelimit`/`fraglimit`.
        let shown = state::with_state(|s| s.tffa.time_shown[v as usize]);
        if shown != eff && push_client_time(v, eff) {
            state::with_state(|s| s.tffa.time_shown[v as usize] = eff);
            // A viewer who just joined/followed a match in intermission needs
            // the final board; a limit change during it does not (D-033).
            let in_intermission = state::with_state(|s| {
                s.tffa
                    .matches
                    .get(eff as usize)
                    .is_some_and(|m| m.in_intermission())
            });
            if in_intermission {
                send_board_to(v);
            }
        }
    }
    // The refresh loop above can queue new `cs` corrections after the flush at
    // the top of this function; load those deferred models in the same frame.
    flush_deferred_model_loads();
    // While an intermission runs (pristine timelimit exit or a solo-main
    // finish below) the map is ending: no more fraglimit handling.
    if state::with_state(|s| s.tffa.intermission) {
        return;
    }
    // Post-`map_restart` settle window: the engine runs its frames *before*
    // reconnecting the retained clients (`SV_MapRestart_f`, `sv_ccmds.cpp:306-349`),
    // so every carried created match is temporarily member-less. Skip the
    // sweep (and limit handling) until the first connect clears the window; a
    // genuinely abandoned match closes on the first frame after the burst.
    // The countdown is the fallback for a restart with nobody to reconnect.
    let grace = state::with_state(|s| {
        let left = s.tffa.restart_grace_frames;
        s.tffa.restart_grace_frames = left.saturating_sub(1);
        left
    });
    if grace != 0 {
        return;
    }
    // A finished match's auto-join is deferred past the restart burst
    // (D-006.12): its remembered members are still spectators, so the match
    // looks empty until the deferred `restore_pending_join` runs. Keep the
    // sweep (and limit handling) off until every scheduled auto-join has been
    // applied — the same protection the settle window gives the open matches.
    if state::with_state(|s| {
        s.tffa
            .pending_join
            .iter()
            .any(|team| *team != REMEMBERED_NONE)
    }) {
        return;
    }
    // Bind a spectator to the instance they follow (free roam keeps it), so
    // the only join path also owns the membership it implies (D-034).
    adopt_followed_instances();
    // A created match whose last player went spectator or disconnected has
    // nothing left to host: close it (main is implicit and never closes).
    // Runs before the limit early-return so it also holds with no limits.
    close_empty_created_matches();
    // Authoritative game-side census (includes bots and connecting clients).
    let (connected, playing) = client_census();
    let now = level_time();
    // A match's clock starts the first frame it has a playing client, not when
    // it is created: a match opened ahead of time, or main on a map that never
    // restarts, must not start while it has never been played. The clock runs
    // whether or not a time limit is set: it is also the elapsed time every
    // viewer's stock HUD shows for that match (D-032).
    let mut clock_started = 0u32;
    state::with_state(|s| {
        let table = s.tffa.client_match;
        let matches = &mut s.tffa.matches;
        for (id, m) in matches.iter_mut().enumerate() {
            if !m.active {
                continue;
            }
            let populated = table
                .iter()
                .zip(playing.iter())
                .any(|(cm, p)| *p && *cm as usize == id);
            let before = m.started_at;
            m.started_at = start_clock(m.started_at, populated, now);
            if before == 0 && m.started_at != 0 {
                clock_started |= 1u32 << id;
            }
        }
    });
    // The timer base changed: push it to the players and watchers whose stock
    // client is still counting from the old value.
    for slot in 0..TOTAL_MATCH_SLOTS {
        if clock_started & (1u32 << slot) != 0 {
            push_time_to_instance(slot as u8);
        }
    }
    // Per-match limits (D-032): each match's own fraglimit/time limit. With
    // parallel TFFA on the server `timelimit` is ignored (D-035), so
    // `limit_expired` only ever drives the whole-server path.
    let limit_expired = timelimit_expired();
    let any_limits = state::with_state(|s| {
        s.tffa
            .matches
            .iter()
            .any(|m| m.active && (m.frag_limit > 0 || m.time_limit > 0))
    });
    if !any_limits && !limit_expired {
        // No limit is in force. An admin who raised/disabled the limit inside
        // an end-of-match window keeps the match playing: cancel the pending
        // end so its damage is not void forever (the limit early-return would
        // otherwise skip the cancel pass below every frame).
        state::with_state(|s| {
            for m in s.tffa.matches.iter_mut() {
                m.end_queued_at = 0;
            }
        });
        return;
    }
    // First pass: decide which matches that hit a limit this frame are *newly*
    // ending (queue the pristine one-second end window) and which have been
    // ending long enough to be applied now. A match inside the window keeps
    // playing; its damage is void (`tffa::match_ending` in the `G_Damage`
    // gate), so the final kill is not immediately followed by a spectator
    // teleport — exactly like pristine `LogExit` → `BeginIntermission`.
    let mut newly_ending: Vec<(u8, &'static str, i32, i32)> = Vec::new();
    let mut due: Vec<u8> = Vec::new();
    state::with_state(|s| {
        let main_origin = s.tffa.main_origin;
        for (i, m) in s.tffa.matches.iter_mut().enumerate() {
            // A match serving its own intermission is not playing: its result
            // is already decided and the ready/restart pass owns it (D-033).
            if !m.active || m.in_intermission() {
                continue;
            }
            // The match's own clock ends it like the global timelimit ends an
            // untied match; a tied match keeps playing (per-match sudden
            // death), for both paths.
            let own_expired = clock_expired(m.started_at, now, m.time_limit);
            let reason =
                match_finish_reason(m.red, m.blue, m.frag_limit, limit_expired || own_expired);
            let was_ending = m.ending();
            let due_now = queued_finish(m, reason, now).is_some();
            if !was_ending && m.ending() {
                let identity = if i == MAIN_MATCH as usize {
                    main_origin
                } else {
                    i as u8
                };
                newly_ending.push((identity, reason.unwrap_or("fraglimit"), m.red, m.blue));
            }
            if due_now {
                due.push(i as u8);
            }
        }
    });
    for (id, reason, red, blue) in &newly_ending {
        eprintln!(
            "----- proxy-rs: TFFA {id} reached {reason} ({red}-{blue}) — damage void for {END_DELAY_MS} ms before the intermission"
        );
    }
    // Timelimit reached with no tied match left to play: every game is decided,
    // so the **map** ends. Finishing the matches one by one would move each
    // instance's players to main as spectators and deactivate their slot before
    // `BeginIntermission` builds the final `scores` message, so they would read
    // main's board instead of their own. Keep every match (and its members)
    // intact through the intermission instead: each viewer keeps their own
    // instance's final scoreboard, and the next `map_restart` carries the
    // instance with them (D-006.8) rather than dropping them into main.
    // An end-of-match window already running (`fraglimit`, or the timelimit
    // queue above) is served first — damage void, exactly like the pristine
    // exit delay. Retained from D-032: `limit_expired` is always false under
    // D-035, so the server `timelimit` no longer ends the map.
    {
        let (matches, table) = state::with_state(|s| (s.tffa.matches, s.tffa.client_match));
        if map_ends_at_timelimit(limit_expired, &matches, &table, &playing) {
            if any_match_waiting(&matches, now) {
                return;
            }
            finish_map_keeping_matches(&connected);
            return;
        }
    }
    // Each match that reached its limit enters its own intermission: it stays
    // active with its final tallies, its players and watchers are frozen on the
    // stock intermission board and ready up, and a local restart follows
    // (D-033). Other matches are untouched.
    for id in &due {
        let reason = state::with_state(|s| {
            let m = &s.tffa.matches[*id as usize];
            let expired = limit_expired || clock_expired(m.started_at, now, m.time_limit);
            match_finish_reason(m.red, m.blue, m.frag_limit, expired)
        });
        if let Some(reason) = reason {
            enter_match_intermission(*id, reason, &connected);
        }
    }

    // After the global timelimit the map lives only while at least one active
    // match is tied and still has playing members. A per-match intermission is
    // not playing and does not keep the map alive. When nothing continues,
    // every game is over: run the normal (global) intermission.
    if limit_expired {
        let (matches, table) = state::with_state(|s| (s.tffa.matches, s.tffa.client_match));
        if !has_continuing_match(&matches, &table, &playing_clients())
            && !any_match_ending(&matches)
        {
            crate::hooks::game::run_begin_intermission();
        }
    }
}

/// Send a server command to everyone (`-1`).
fn announce_to_all(text: &str) {
    let Ok(cmsg) = std::ffi::CString::new(text) else {
        return;
    };
    // SAFETY: engine syscall registered; cmsg NUL-terminated.
    unsafe { crate::syscall::send_server_command(-1, &cmsg) };
}

/// One name for the end-of-match announcement: no quotes/newlines (they
/// would break the `print "..."` wire format), truncated so the whole team
/// list cannot overflow the 1022-char reliable-command guard.
fn announce_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars().take(20) {
        match ch {
            '"' => out.push('\''),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    // Strip color escapes for the announcement (keeps it short + readable).
    let mut bytes = out.into_bytes();
    crate::utils::strip_color(&mut bytes);
    let n = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..n]).into_owned()
}

/// Send one client to a team through the pristine `SetTeam` body
/// (trampoline, not the wrapper → no recursion, no teamlock block: the proxy
/// only asks for spectator/red/blue on a match it just prepared). `team` is
/// the same C string `/team` takes. Returns false when the client has no live
/// game entity (a free slot's `ent->client` is null and the game body would
/// deref it) or the trampoline is not attached.
pub(crate) fn set_client_team(client_num: c_int, team: &CStr) -> bool {
    if crate::original::base() == 0 {
        return false;
    }
    // SAFETY: trampoline holds the pristine SetTeam body (attached at GAME_INIT).
    let tramp = crate::patch::GAME_HOOKS[5].original();
    if tramp == 0 {
        return false;
    }
    let g_entities = state::with_state(|s| s.located_game_data.g_entities);
    if g_entities == 0 {
        return false;
    }
    let ent = g_entities + client_num as usize * crate::sdk::SIZEOF_GENTITY;
    // SAFETY: ent is inside the g_entities array.
    if unsafe { read_usize(ent + OFFSET_GENTITY_CLIENT) } == 0 {
        return false;
    }
    let original: unsafe extern "C" fn(usize, *const c_char) =
        unsafe { core::mem::transmute(tramp) };
    // Scope the team change to this player for the stock `BroadcastTeamChange`
    // notice the pristine body emits (D-031).
    let notice = begin_team_notice(client_num);
    // SAFETY: ent points into g_entities; `team` is a static C string.
    unsafe { original(ent, team.as_ptr()) };
    end_team_notice(notice);
    true
}

/// Send one client to the spectator team through the pristine `SetTeam` body
/// (trampoline, not the wrapper → no recursion, no teamlock block: spectator
/// requests always pass). This is the same move `/team spectator` makes, so
/// the player suicides and respawns spectating.
pub(crate) fn set_client_spectator(client_num: c_int) -> bool {
    set_client_team(client_num, c"spectator")
}

/// Team shuffle (D-030): force every playing client to spectator, return every
/// assignment to main and close all created matches, so the ready window starts
/// from one clean slate. Scores, stats and remembered rosters are dropped (a
/// shuffle is a fresh round for everyone). Called from `crate::shuffle` both
/// when the vote passes and again when the ready window ends, so a player who
/// joined a team meanwhile cannot keep a place in the main game.
pub(crate) fn evacuate_to_spectator() {
    if state::with_state(|s| s.located_game_data.g_entities) == 0 {
        return;
    }
    let (connected, playing) = client_census();
    for (cn, playing) in playing.iter().copied().enumerate() {
        if playing {
            set_client_spectator(cn as c_int);
        }
    }
    state::with_state(|s| {
        for cn in 0..MAX_CLIENTS {
            s.tffa.client_match[cn] = MAIN_MATCH;
            s.tffa.home[cn] = MAIN_MATCH;
            s.tffa.pass_ok[cn] = MAIN_MATCH;
            s.tffa.player_score[cn] = 0;
            s.tffa.pending_join[cn] = REMEMBERED_NONE;
        }
        s.tffa.main_origin = MAIN_MATCH;
        let main = &mut s.tffa.matches[MAIN_MATCH as usize];
        main.active = true;
        main.red = 0;
        main.blue = 0;
        main.end_queued_at = 0;
        main.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
        main.clear_password();
    });
    for id in 1..TOTAL_MATCH_SLOTS {
        let active = state::with_state(|s| s.tffa.matches[id].active);
        if active {
            close_instance(id as u8);
        }
    }
    // The game's own tally is the one the HUD reads when parallel TFFA is off
    // (when it is on, `on_add_score` keeps it neutralised). A shuffle starts a
    // fresh round, so the old red/blue totals must not survive it.
    let level = crate::original::level_address();
    if level != 0 {
        // SAFETY: `level` is the original module's live `level_locals_t`;
        // `teamScores` are plain ints.
        unsafe {
            write_i32(level + OFFSET_LEVEL_TEAM_SCORES_RED, 0);
            write_i32(level + OFFSET_LEVEL_TEAM_SCORES_BLUE, 0);
        }
    }
    for (cn, connected) in connected.iter().copied().enumerate() {
        if !connected {
            continue;
        }
        forget_return_rosters(cn as c_int);
        reset_slot_stats(cn as c_int);
        broadcast_cs_players_slot(cn as c_int);
        refresh_cs_players_for_viewer(cn as c_int);
    }
    on_set_cs_scores();
}

/// Force every member of a match to spectator through the pristine `SetTeam`
/// body. Members return to the main slot so they can see it and join
/// elsewhere.
#[allow(dead_code)] // legacy return-to-spectator path, superseded by D-033
fn move_match_to_spectator(match_id: u8) {
    let g_entities = state::with_state(|s| s.located_game_data.g_entities);
    if g_entities == 0 {
        return;
    }
    let connected = connected_clients();
    let members: Vec<c_int> = state::with_state(|s| {
        s.tffa
            .client_match
            .iter()
            .enumerate()
            .filter(|(i, m)| **m == match_id && connected[*i])
            .map(|(i, _)| i as c_int)
            .collect()
    });
    for cn in members {
        // Free slots have no client — `set_client_spectator` refuses them
        // (null `ent->client` deref would take the server down); just reset
        // the proxy assignment.
        set_client_spectator(cn);
        let moved = state::with_state(|s| {
            if !(0..MAX_CLIENTS as c_int).contains(&cn) {
                return false;
            }
            let old = s.tffa.client_match[cn as usize];
            s.tffa.client_match[cn as usize] = MAIN_MATCH;
            s.tffa.player_score[cn as usize] = 0;
            // Main members stay main: no prefix/team change for anyone, and
            // their own view is unchanged — skip the 2×32 resend storm that
            // overflowed the reliable buffer on main finishes.
            old != MAIN_MATCH
        });
        if moved {
            // The slot changed instances: refresh its own view and everyone
            // else's prefixed view of it (the game will also re-broadcast
            // `CS_PLAYERS + cn` via `ClientUserinfoChanged`, which restores
            // the base through `on_set_cs_players`). Stats start clean for
            // the next instance.
            reset_slot_stats(cn);
            broadcast_cs_players_slot(cn);
            refresh_cs_players_for_viewer(cn);
        }
    }
    // Tallies changed for the viewers that stay: push fresh mini-HUD (deduped
    // per viewer inside).
    on_set_cs_scores();
}

/// Build a finished game's remembered roster from its members and their teams,
/// restricted to the clients whose identity is `identity` (D-006.11).
///
/// Only a member who was actually playing (RED/BLUE) is remembered — a
/// spectator was not "in the game". The identity filter matters when a game
/// runs in the main slot after promoting a created match: the old main's
/// spectators are still `client_match = 0`, i.e. runtime members of that game,
/// but they belong to (and return to) another id. Pure so the capture is
/// unit-tested.
#[allow(dead_code)] // legacy return-to-spectator path, superseded by D-033
fn roster_from_members(
    members: &[c_int],
    teams: &[u8],
    home: &[u8; MAX_CLIENTS],
    identity: u8,
) -> [u8; MAX_CLIENTS] {
    let mut roster = [REMEMBERED_NONE; MAX_CLIENTS];
    for (cn, team) in members.iter().zip(teams) {
        if *team == REMEMBERED_NONE || !(0..MAX_CLIENTS as c_int).contains(cn) {
            continue;
        }
        let n = *cn as usize;
        if home[n] != identity {
            continue;
        }
        roster[n] = *team;
    }
    roster
}

/// Store a finished game's roster under its **identity slot** (D-006.10,
/// D-006.11), so a `map_restart` brings the group back to the same TFFA id —
/// even when the game was promoted into the main slot, which stores it in the
/// original created slot instead of `0`. Entries are merged: a `REMEMBERED_NONE`
/// (a spectator) never erases a team the same client was remembered with.
#[allow(dead_code)] // legacy return-to-spectator path, superseded by D-033
fn store_return_roster(
    matches: &mut [state::TffaMatch; TOTAL_MATCH_SLOTS],
    identity: u8,
    roster: &[u8; MAX_CLIENTS],
) {
    let Some(slot) = matches.get_mut(identity as usize) else {
        return;
    };
    for (cn, team) in roster.iter().copied().enumerate() {
        if team != REMEMBERED_NONE {
            slot.remembered[cn] = team;
        }
    }
}

/// Drop a client from every finished game's remembered roster, from the
/// pending auto-join table and from its identity. Used when they disconnect or
/// a fresh client takes their slot: no id may put them back on a team at the
/// next `map_restart` (D-006.10, D-006.11).
fn forget_client_everywhere(client_num: c_int) {
    if !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return;
    }
    let cn = client_num as usize;
    state::with_state(|s| {
        for m in s.tffa.matches.iter_mut() {
            m.remembered[cn] = REMEMBERED_NONE;
        }
        s.tffa.pending_join[cn] = REMEMBERED_NONE;
        s.tffa.home[cn] = MAIN_MATCH;
        // A new occupant of the slot starts with no match authorisation or
        // registered match password.
        s.tffa.pass_ok[cn] = MAIN_MATCH;
        s.tffa.pass_given[cn] = [0; MAX_TFFA_PASSWORD];
        s.tffa.pass_given_len[cn] = 0;
    });
}

/// Drop every remembered return team for one client (D-006.10, D-006.11),
/// without changing the id they belong to. Called on an explicit instance move
/// and when the client plays again (a team join), so a stale entry cannot
/// override what they chose; a `map_restart` still returns them to their id
/// through `TffaState::home`.
pub fn forget_return_rosters(client_num: c_int) {
    if !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return;
    }
    state::with_state(|s| forget_return_rosters_in(&mut s.tffa.matches, client_num as usize));
}

/// Pure part of `forget_return_rosters`: clear `client_num` from every slot's
/// roster.
fn forget_return_rosters_in(
    matches: &mut [state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_num: usize,
) {
    if client_num >= MAX_CLIENTS {
        return;
    }
    for m in matches.iter_mut() {
        m.remembered[client_num] = REMEMBERED_NONE;
    }
}

/// Put a reconnecting client back into the instance a `map_restart` re-created
/// for it, on the team it played for before the match finished (D-006.10).
///
/// Runs after the game's own `ClientBegin` (the client's entity is live) and
/// only consumes the one-shot `pending_join` entry: a client with no entry is
/// left to the base game's session data, i.e. an active carried match restores
/// RED/BLUE exactly as before. The move itself is the pristine `SetTeam` body,
/// the same one `/team red|blue` runs (and the one `tffa_create` uses).
fn restore_pending_join(client_num: c_int) {
    if !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return;
    }
    let team = state::with_state(|s| {
        core::mem::replace(
            &mut s.tffa.pending_join[client_num as usize],
            REMEMBERED_NONE,
        )
    });
    let team = match team {
        t if t == TEAM_RED as u8 => TEAM_RED,
        t if t == TEAM_BLUE as u8 => TEAM_BLUE,
        _ => return,
    };
    set_client_team(client_num, team_name(team));
}

// ---------------------------------------------------------------------------
// Per-instance world entities (D-006 extension)
//
// Every *interactive* map entity (door, plat, elevator, `trigger_*`, button)
// is meant to exist once per instance, so one instance cannot open another's
// door or fire another's trigger. An interactive entity that is not
// duplicated is a *shared* entity any instance can activate for all of them,
// so coverage is all-or-nothing per instance: either the whole interactive
// set is cloned for an instance or the instance is refused. Capacity is spent
// on instances, never on coverage.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Sound isolation (temp-entity sound attribution)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Physics isolation (G_TRACE / G_G2TRACE / G_TRACECAPSULE interception)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Acting scope (S7 link gate, S8 runtime-spawn gate): the instance whose game
// code is running
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------

/// Keep only the entities the open acting scope may see in a box-query result,
/// compacting `list` in place and returning the new count. The engine already
/// did the box test (`G_EntitiesInBox`); the entries tagged to another instance
/// and the players of another instance are dropped, so a mover, an explosion or
/// a script running in one instance no longer sees another instance's doors,
/// triggers, items — or players — in its box.
///
/// Dropping the foreign players is what keeps a match's spawn points its own
/// (S11, spawn separation): `SpotWouldTelefrag` asks the engine "is a player
/// standing on this spawn point?" (`g_client.c:529-552`) and the answer used to
/// include every other match's players, so on maps with few spawn points every
/// match saw the others' bodies as occupied spots, exhausted its own pool and
/// fell back to the map's first spawn point — piling its players onto the same
/// spot. A player is only in their own instance's world: the snapshot filter
/// does not send them anywhere else and the trace gate makes them non-solid
/// there (`trace_flips`), so they must not answer another instance's box query
/// either.
///
/// # Safety
///
/// `list` must point to at least `count` writable `c_int`s — the game's own
/// array, exactly as the engine just filled it.
pub unsafe fn filter_box_list(list: *mut c_int, count: c_int, scope: u8) -> c_int {
    if list.is_null() || count <= 0 {
        return count.max(0);
    }
    state::with_state(|s| {
        if s.located_game_data.g_entities == 0 {
            // Nothing can be judged without the array: keep what the engine
            // returned rather than hide entities at random.
            return count;
        }
        // SAFETY: the caller guarantees `count` writable `c_int`s at `list`
        // (the game's own array, as the engine just filled it).
        let slice = unsafe { core::slice::from_raw_parts_mut(list, count as usize) };
        retain_visible_slots(&s.tffa.entity_instance, &s.tffa.client_match, slice, scope) as c_int
    })
}

// ---------------------------------------------------------------------------
// Runtime-spawn gate (S8): an entity the map's code creates mid-map belongs to
// the instance that created it
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Player commands (called from GAME_CLIENT_COMMAND; true = consumed)
// ---------------------------------------------------------------------------

/// Handle `tffa_*` client commands. Returns true when consumed (do not forward).
pub fn handle_client_command(client_num: c_int) -> bool {
    if !state::proxy_enabled() || state::instance_mode() == state::InstanceMode::Duel {
        return false;
    }
    // Per-instance `callvote`/`vote` (D-032) before the `tffa_*` names; the
    // handler only claims its own three vote types and the yes/no of a vote it
    // owns.
    if handle_admin_client_command(client_num) {
        return true;
    }
    let mut cmd = [0u8; MAX_TOKEN_CHARS];
    // SAFETY: engine syscall registered; buffer writable.
    unsafe { crate::syscall::argv(0, &mut cmd) };
    let end = cmd.iter().position(|&b| b == 0).unwrap_or(cmd.len());
    let name = &cmd[..end];
    if !name.starts_with(b"tffa") {
        // A team request from a follow-spectating client names the instance it
        // is **watching** (`/team red` on TFFA 2 must join TFFA 2, not the
        // match its own `client_match` still points at).
        return name == b"team" && join_spectated_instance(client_num);
    }
    // tffa commands work even when the feature gate (gametype) is off so
    // players get a helpful message instead of an unknown-command.
    if name == b"tffa_create" {
        cmd_create(client_num);
        return true;
    }
    if name == b"tffa_password" {
        cmd_password(client_num);
        return true;
    }
    false
}

/// A `team`/`join` argument that asks to field a playing team, or `None` for
/// every other request (`spectator`, `follow1`…). `free` (and `f`) is the
/// game's own auto-pick: in a team gametype pristine `SetTeam` routes it through
/// `PickTeam`, which the proxy already balances inside the instance.
fn join_team_arg(arg: &[u8]) -> Option<&'static CStr> {
    if arg.eq_ignore_ascii_case(b"red") || arg.eq_ignore_ascii_case(b"r") {
        Some(c"red")
    } else if arg.eq_ignore_ascii_case(b"blue") || arg.eq_ignore_ascii_case(b"b") {
        Some(c"blue")
    } else if arg.eq_ignore_ascii_case(b"free") || arg.eq_ignore_ascii_case(b"f") {
        Some(c"free")
    } else {
        None
    }
}

/// What a playing-team request from a follow-spectating client must do about
/// instances before the team join can run. Pure for the tests.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SpectatedJoin {
    /// Already in the instance being watched (or not watching another one):
    /// nothing to move, the game's own join path applies.
    Same,
    /// Move first: `runtime` is the slot the watched game runs in, `identity`
    /// its TFFA id (a game promoted into the main slot keeps its own id).
    Travel { runtime: u8, identity: u8 },
    /// The watched created match no longer exists.
    NotActive,
    /// Its outcome is already decided (end-of-match delay or its own
    /// intermission), so joining it would only bounce the client back to
    /// spectator.
    Ending,
    /// It already holds `proxy_parallel_tffas_maxGroupSize` members.
    Full,
}

/// Decide the move for a team request. Main is never refused (it is implicit
/// and always hosts a game); a created match is checked with the same
/// active/ending/full rules an instance move applies before a travel.
#[allow(clippy::too_many_arguments)]
fn spectated_join(
    runtime: u8,
    watched: u8,
    main_origin: u8,
    watched_active: bool,
    watched_ending: bool,
    watched_size: usize,
    max_group: usize,
) -> SpectatedJoin {
    if watched == runtime {
        return SpectatedJoin::Same;
    }
    if watched != MAIN_MATCH {
        if !watched_active {
            return SpectatedJoin::NotActive;
        }
        if watched_ending {
            return SpectatedJoin::Ending;
        }
        if watched_size >= max_group {
            return SpectatedJoin::Full;
        }
    }
    SpectatedJoin::Travel {
        runtime: watched,
        identity: slot_identity(main_origin, watched),
    }
}

/// Run the `team red|blue|free` request in the instance the client is
/// spectating.
///
/// What following a player does to the spectator's own instance assignment.
///
/// Following is the only way into a match now (D-034), so a spectator who
/// watches a player of TFFA N becomes a member of TFFA N immediately, not only
/// when they ask for a team. That keeps a later free-roam spectate in the same
/// instance, and following a player of another match moves the membership
/// again. `None` means stay where the client already is (same instance, or a
/// created match that cannot take another member).
///
/// `identity` is the match whose game runs in the watched runtime slot: a
/// created slot's own id, or the promoted game's id while it lives in main
/// (D-006.11). Pure for the tests.
#[allow(clippy::too_many_arguments)]
fn follow_adoption(
    runtime: u8,
    home: u8,
    watched: u8,
    main_origin: u8,
    watched_active: bool,
    watched_ending: bool,
    watched_size: usize,
    max_group: usize,
) -> Option<(u8, u8)> {
    // Main is implicit and always hosts a game; a followed created match must
    // still be live, not in its end/intermission window, and have room.
    if watched != MAIN_MATCH && (!watched_active || watched_ending || watched_size >= max_group) {
        return None;
    }
    let identity = slot_identity(main_origin, watched);
    if runtime == watched && home == identity {
        None
    } else {
        Some((watched, identity))
    }
}

/// Per-frame: bind every follow-spectating client to the instance it watches.
/// A spectator may follow a player, stop following (free roam) and stay in the
/// same instance; following a player of another instance moves it again. The
/// move is the same assignment a team request would make, so the eventual
/// `/team red|blue` is already in the right instance.
fn adopt_followed_instances() {
    let max_group = max_group_size();
    let main_origin = state::with_state(|s| s.tffa.main_origin);
    let viewers: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    for viewer in viewers {
        let Some(target) = follow_target(viewer) else {
            // Free roam keeps the last adopted assignment.
            continue;
        };
        let watched = client_match(target);
        let (watched_active, watched_ending) = state::with_state(|s| {
            s.tffa
                .matches
                .get(watched as usize)
                .map_or((false, false), |m| {
                    (m.active, m.ending() || m.in_intermission())
                })
        });
        let (runtime, home) = state::with_state(|s| {
            (
                s.tffa.client_match[viewer as usize],
                s.tffa.home[viewer as usize],
            )
        });
        let Some((new_runtime, new_home)) = follow_adoption(
            runtime,
            home,
            watched,
            main_origin,
            watched_active,
            watched_ending,
            match_size(watched),
            max_group,
        ) else {
            continue;
        };
        state::with_state(|s| {
            assign_client_instance(
                &mut s.tffa.client_match,
                &mut s.tffa.home,
                &mut s.tffa.player_score,
                &mut s.clients,
                viewer,
                new_runtime,
            );
            // A promoted game keeps its own id as the client's identity, even
            // though both play in the runtime main slot.
            s.tffa.home[viewer as usize] = new_home;
        });
        // Following away is an explicit move: a finished game must not pull
        // them back at the next restart, and their per-match/game scores start
        // clean in the adopted match.
        forget_return_rosters(viewer);
        reset_game_scores(viewer);
        broadcast_cs_players_slot(viewer);
        refresh_cs_players_for_viewer(viewer);
    }
}

/// A follow-spectating client sees the followed player's instance
/// (`effective_match`, D-006.6 follow round) but its own `client_match` still
/// names the match it was assigned to, so the pristine `SetTeam` would put it
/// on a team of the wrong match and drop it out of what it was watching. This
/// moves it to the watched instance first (as a spectator, the same step an
/// instance move makes), then lets the request run there: a protected match
/// still answers through the existing `SetTeam` password gate, which accepts
/// the password the client registered with `tffa_password` (D-034).
///
/// This is the only path into another match (D-034): there is no `tffa_join`.
///
/// Returns true when the command was consumed (progress was refused); false
/// lets the engine's `team` path continue, now in the watched instance.
fn join_spectated_instance(client_num: c_int) -> bool {
    let mut arg = [0u8; 16];
    let len = cmd_arg(1, &mut arg);
    if join_team_arg(&arg[..len]).is_none() {
        // Bare `team`, `team spectator`, `team score(board)` and follow
        // requests are not a playing-team join and keep their pristine
        // behaviour.
        return false;
    }
    if !enabled() {
        return false;
    }
    let runtime = client_match(client_num);
    let watched = effective_match(client_num);
    let main_origin = state::with_state(|s| s.tffa.main_origin);

    if watched == runtime {
        return false;
    }

    let (watched_active, watched_ending) = state::with_state(|s| {
        s.tffa
            .matches
            .get(watched as usize)
            .map_or((false, false), |m| {
                (m.active, m.ending() || m.in_intermission())
            })
    });
    let decision = spectated_join(
        runtime,
        watched,
        main_origin,
        watched_active,
        watched_ending,
        match_size(watched),
        max_group_size(),
    );
    let identity = slot_identity(main_origin, watched);
    match decision {
        SpectatedJoin::Same => false,
        SpectatedJoin::NotActive => {
            tell(client_num, "print \"That match is not active.\n\"");
            true
        }
        SpectatedJoin::Ending => {
            tell(
                client_num,
                &format!("print \"Match {identity} is ending.\n\""),
            );
            true
        }
        SpectatedJoin::Full => {
            tell(client_num, "print \"That match is full.\n\"");
            true
        }
        SpectatedJoin::Travel { runtime, identity } => {
            if !travel_to_spectator(client_num) {
                return true;
            }
            cmd_leave_silent(client_num);
            state::with_state(|s| {
                assign_client_instance(
                    &mut s.tffa.client_match,
                    &mut s.tffa.home,
                    &mut s.tffa.player_score,
                    &mut s.clients,
                    client_num,
                    runtime,
                );
                // A promoted game keeps its own id as the client's identity,
                // even though both play in the main slot.
                s.tffa.home[client_num as usize] = identity;
            });
            forget_return_rosters(client_num);
            reset_game_scores(client_num);
            broadcast_cs_players_slot(client_num);
            refresh_cs_players_for_viewer(client_num);
            tell(
                client_num,
                &format!("print \"Moved to match {identity} (the match you are spectating).\n\""),
            );
            // The engine's own `team` path continues in the new instance.
            false
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TravelMove {
    /// Already spectating: nothing to do.
    None,
    /// Playing (RED/BLUE/duel/…): force the spectator team first, exactly as
    /// `/team spectator` does (the player suicides), then move the instance.
    ToSpectator,
    /// Team unknown (no live game slot): fail closed, travel refused.
    Refuse,
}

/// Decide the team move from the client's session team (`None` = unknown).
fn travel_move(team: Option<i32>) -> TravelMove {
    match team {
        Some(TEAM_SPECTATOR) => TravelMove::None,
        Some(_) => TravelMove::ToSpectator,
        None => TravelMove::Refuse,
    }
}

/// `print` constant: travel refused (no live game slot to move).
const TRAVEL_REFUSED: &str = "print \"You cannot travel between TFFA matches right now.\n\"";
/// `print` constant: the client was playing and is now spectating.
const MOVED_TO_SPECTATOR: &str = "print \"Moved to spectator to travel between TFFA matches.\n\"";

/// Make the client legal for a match move: a playing client is first sent to
/// the spectator team through the pristine `SetTeam` body (the same move as
/// `/team spectator`, so the player suicides and respawns spectating) because
/// every instance switch happens as a spectator. A client already spectating
/// is left untouched. Returns false (with a message) when the client has no
/// live game slot.
fn travel_to_spectator(client_num: c_int) -> bool {
    match travel_move(session_team_of(client_num)) {
        TravelMove::None => true,
        TravelMove::ToSpectator if set_client_spectator(client_num) => {
            tell(client_num, MOVED_TO_SPECTATOR);
            true
        }
        TravelMove::ToSpectator | TravelMove::Refuse => {
            tell(client_num, TRAVEL_REFUSED);
            false
        }
    }
}

/// Copy client-command argument `n` into `buf` and return the number of bytes
/// the engine wrote (the string is NUL-terminated inside `buf`).
fn cmd_arg(n: c_int, buf: &mut [u8]) -> usize {
    // SAFETY: engine syscall registered; buffer writable.
    unsafe { crate::syscall::argv(n, buf) };
    buf.iter().position(|&b| b == 0).unwrap_or(buf.len())
}

/// The TFFA identity whose game runs in a runtime slot: a created slot's own
/// id, or the promoted game's id while it lives in the main slot (`main_origin`
/// `0` = main's own game). Pure for the tests.
fn slot_identity(main_origin: u8, slot: u8) -> u8 {
    if slot == MAIN_MATCH {
        main_origin
    } else {
        slot
    }
}

/// Why the password gate refuses a team join: no password was registered, or
/// the registered one is not this match's. Pure for the tests.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PasswordDenial {
    /// No `tffa_password` registered yet.
    Missing,
    /// A password is registered but does not match the client's match.
    Wrong,
}

/// The password gate's verdict for `client_num`: `None` when the team join may
/// proceed (open match, match creator, or a matching registration), otherwise
/// whether the client has no registration or a wrong one.
fn password_denial(
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &[u8; MAX_CLIENTS],
    main_origin: u8,
    pass_ok: &[u8; MAX_CLIENTS],
    pass_given: &[[u8; MAX_TFFA_PASSWORD]; MAX_CLIENTS],
    pass_given_len: &[u8; MAX_CLIENTS],
    client_num: usize,
) -> Option<PasswordDenial> {
    let Some(slot) = client_match.get(client_num) else {
        return Some(PasswordDenial::Missing);
    };
    let identity = slot_identity(main_origin, *slot);
    let m = matches.get(identity as usize)?;
    if !m.has_password() {
        return None;
    }
    if pass_ok.get(client_num).copied() == Some(identity) {
        return None;
    }
    let given = client_password(pass_given, pass_given_len, client_num);
    if given.is_empty() {
        Some(PasswordDenial::Missing)
    } else if m.password_matches(given) {
        None
    } else {
        Some(PasswordDenial::Wrong)
    }
}

/// Whether `client_num` may join RED/BLUE in the match it is currently in:
/// always true for an open match, and for a protected one only once the client
/// has given its password — either by creating the match (`pass_ok` names its
/// identity, D-006.15) or by registering it with `tffa_password` (D-034, which
/// is compared with the match the client is in). Spectating is never gated.
/// Pure for the tests.
fn password_cleared(
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &[u8; MAX_CLIENTS],
    main_origin: u8,
    pass_ok: &[u8; MAX_CLIENTS],
    pass_given: &[[u8; MAX_TFFA_PASSWORD]; MAX_CLIENTS],
    pass_given_len: &[u8; MAX_CLIENTS],
    client_num: usize,
) -> bool {
    password_denial(
        matches,
        client_match,
        main_origin,
        pass_ok,
        pass_given,
        pass_given_len,
        client_num,
    )
    .is_none()
}

/// The password a client registered with `tffa_password` (`&[]` = none).
fn client_password<'a>(
    pass_given: &'a [[u8; MAX_TFFA_PASSWORD]; MAX_CLIENTS],
    pass_given_len: &[u8; MAX_CLIENTS],
    client_num: usize,
) -> &'a [u8] {
    let len = pass_given_len
        .get(client_num)
        .copied()
        .unwrap_or(0)
        .min(MAX_TFFA_PASSWORD as u8) as usize;
    pass_given
        .get(client_num)
        .map(|row| &row[..len])
        .unwrap_or(&[])
}

/// Record `given` as `client_num`'s registered match password (D-034). Refuses
/// a password longer than [`MAX_TFFA_PASSWORD`] without touching the previous
/// one, exactly like [`state::TffaMatch::set_password`].
fn store_client_password(t: &mut state::TffaState, client_num: usize, given: &[u8]) -> bool {
    if client_num >= MAX_CLIENTS || given.len() > MAX_TFFA_PASSWORD {
        return false;
    }
    t.pass_given[client_num] = [0; MAX_TFFA_PASSWORD];
    t.pass_given[client_num][..given.len()].copy_from_slice(given);
    t.pass_given_len[client_num] = given.len() as u8;
    true
}

/// Drop every client's registered `tffa_password` (a full map change or a
/// disable ends the overlay it belonged to).
fn forget_all_given_passwords(t: &mut state::TffaState) {
    t.pass_given = [[0; MAX_TFFA_PASSWORD]; MAX_CLIENTS];
    t.pass_given_len = [0; MAX_CLIENTS];
}

const PASSWORD_USAGE: &str = "print \"Usage: tffa_password <password> (the password used when you join a protected TFFA match's teams with /team red|blue).\n\"";

/// What registering a password did for the client's current match.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PasswordRegistration {
    /// Stored for a match the client is not in yet (or an open one).
    Saved,
    /// It matches the client's current protected match and authorises it.
    Accepted(u8),
    /// It does not match the client's current protected match.
    Wrong(u8),
}

/// `tffa_password <password>`: register the password the client's next
/// protected team join uses (D-034). Joining stays spectate-then-`/team
/// red|blue`; this command only stores the credential, so it may be given
/// before travelling to the match (while following one of its players) as well
/// as from inside it.
fn cmd_password(client_num: c_int) {
    if !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return;
    }
    let mut buf = [0u8; MAX_TFFA_PASSWORD + 64];
    let n = cmd_arg(1, &mut buf);
    if n == 0 {
        tell(client_num, PASSWORD_USAGE);
        return;
    }
    if n > MAX_TFFA_PASSWORD {
        tell(
            client_num,
            &format!("print \"Password too long (max {MAX_TFFA_PASSWORD} characters).\n\""),
        );
        return;
    }
    if !enabled() {
        tell(
            client_num,
            "print \"TFFA matches are not enabled on this server (GT_TEAM only).\n\"",
        );
        return;
    }
    let cn = client_num as usize;
    let outcome = state::with_state(|s| {
        if !store_client_password(&mut s.tffa, cn, &buf[..n]) {
            return PasswordRegistration::Saved;
        }
        // Already in a protected match this password opens: authorise it now
        // so `/team red|blue` can follow directly. A spectator of another
        // match keeps the registration for the move it makes later. A wrong
        // password is reported immediately, unless the client is already
        // authorised (its match creator), in which case registering a new one
        // must not take that authorisation away.
        let identity = slot_identity(s.tffa.main_origin, s.tffa.client_match[cn]);
        let m = &s.tffa.matches[identity as usize];
        if m.password_matches(&buf[..n]) {
            s.tffa.pass_ok[cn] = identity;
            PasswordRegistration::Accepted(identity)
        } else if m.has_password() && s.tffa.pass_ok[cn] != identity {
            PasswordRegistration::Wrong(identity)
        } else {
            PasswordRegistration::Saved
        }
    });
    match outcome {
        PasswordRegistration::Accepted(id) => tell(
            client_num,
            &format!(
                "print \"Password accepted for match {id}: join a team with /team red|blue.\n\""
            ),
        ),
        PasswordRegistration::Wrong(id) => tell(
            client_num,
            &format!(
                "print \"Wrong password for match {id}: the tffa_password you gave is not valid. You can still spectate it; use tffa_password <password> with the correct one to play.\n\""
            ),
        ),
        PasswordRegistration::Saved => tell(
            client_num,
            "print \"Password saved: it is used when you join a protected TFFA match's teams with /team red|blue.\n\"",
        ),
    }
}

/// Whether the `SetTeam` wrapper must refuse this client's team join for lack
/// of the match password (the client's own instance only: main is normally
/// open, and a promoted protected game is checked under its identity).
pub fn password_gate_blocks(client_num: c_int) -> bool {
    if !enabled() || !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return false;
    }
    let cn = client_num as usize;
    !state::with_state(|s| {
        password_cleared(
            &s.tffa.matches,
            &s.tffa.client_match,
            s.tffa.main_origin,
            &s.tffa.pass_ok,
            &s.tffa.pass_given,
            &s.tffa.pass_given_len,
            cn,
        )
    })
}

/// The gate verdict for a client, or `None` when the gate lets it through.
fn client_password_denial(client_num: c_int) -> Option<PasswordDenial> {
    if !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return None;
    }
    let cn = client_num as usize;
    state::with_state(|s| {
        password_denial(
            &s.tffa.matches,
            &s.tffa.client_match,
            s.tffa.main_origin,
            &s.tffa.pass_ok,
            &s.tffa.pass_given,
            &s.tffa.pass_given_len,
            cn,
        )
    })
}

/// `print` text telling the client why its protected team join was refused.
fn password_denial_text(denial: Option<PasswordDenial>) -> &'static str {
    match denial {
        Some(PasswordDenial::Wrong) => {
            "print \"Wrong password for this match: the tffa_password you registered is not valid. Use tffa_password <password> with the correct one, then /team red|blue to play in it. Anyone may spectate.\n\""
        }
        _ => {
            "print \"This match is password protected: use tffa_password <password>, then /team red|blue to play in it. Anyone may spectate.\n\""
        }
    }
}

/// Tell a client why its team join was refused (the `SetTeam` wrapper): a
/// missing registration asks for one, a wrong one says it is wrong.
pub fn send_password_required(client_num: c_int) {
    tell(
        client_num,
        password_denial_text(client_password_denial(client_num)),
    );
}

/// Raw byte spans of the tokens the engine's `Cmd_TokenizeString` would parse
/// from `cmd` (`cmd_common.cpp:541-620`; the subset the redaction needs:
/// whitespace is any byte `<= ' '`, a `"` starts a quoted token that runs to the
/// closing quote or the end, and `//` / `/* */` start a comment).
fn raw_token_spans(cmd: &[u8]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut i = 0;
    loop {
        // Skip whitespace and comments, exactly where the engine does.
        loop {
            while i < cmd.len() && cmd[i] <= b' ' {
                i += 1;
            }
            if i >= cmd.len() {
                return spans;
            }
            if cmd[i] == b'/' && cmd.get(i + 1) == Some(&b'/') {
                return spans;
            }
            if cmd[i] == b'/' && cmd.get(i + 1) == Some(&b'*') {
                i += 2;
                while i + 1 < cmd.len() && !(cmd[i] == b'*' && cmd[i + 1] == b'/') {
                    i += 1;
                }
                if i + 1 >= cmd.len() {
                    return spans;
                }
                i += 2;
                continue;
            }
            break;
        }
        let start = i;
        if cmd[i] == b'"' {
            i += 1;
            while i < cmd.len() && cmd[i] != b'"' {
                i += 1;
            }
            if i < cmd.len() {
                i += 1;
            }
        } else {
            while i < cmd.len() {
                if cmd[i] <= b' ' || cmd[i] == b'"' {
                    break;
                }
                if cmd[i] == b'/' && matches!(cmd.get(i + 1), Some(b'/') | Some(b'*')) {
                    break;
                }
                i += 1;
            }
        }
        spans.push((start, i));
    }
}

/// Redact the password argument of `tffa_create`/`tffa_password` from a raw
/// client command before it is written to the verbose diagnostics log
/// (`proxy_debug.log`). Everything else is returned byte for byte, so a log
/// line still shows the command shape. Pure for the tests.
pub fn redact_client_command(cmd: &[u8]) -> Vec<u8> {
    let spans = raw_token_spans(cmd);
    let Some(&(first, first_end)) = spans.first() else {
        return cmd.to_vec();
    };
    // A quoted command name is not sent in practice, but `argv(0)` would strip
    // the quotes, so match it either way.
    let first_token = &cmd[first..first_end];
    let name = first_token
        .strip_prefix(b"\"")
        .and_then(|inner| inner.strip_suffix(b"\""))
        .unwrap_or(first_token);
    let secret_index = match name {
        b"tffa_create" => 1,
        b"tffa_password" => 1,
        _ => return cmd.to_vec(),
    };
    let Some(&(secret, secret_end)) = spans.get(secret_index) else {
        return cmd.to_vec();
    };
    let mut out = Vec::with_capacity(cmd.len());
    out.extend_from_slice(&cmd[..secret]);
    out.extend_from_slice(b"***");
    out.extend_from_slice(&cmd[secret_end..]);
    out
}

fn tell(client_num: c_int, text: &str) {
    let Ok(cmsg) = std::ffi::CString::new(text) else {
        return;
    };
    // SAFETY: engine syscall registered; cmsg NUL-terminated.
    unsafe { crate::syscall::send_server_command(client_num, &cmsg) };
}

pub(crate) fn max_matches() -> usize {
    let v = state::cvar_integer(CVAR_TFFA_MAX_MATCHES);
    // Clamp before the `as usize` cast: a negative admin value would
    // otherwise wrap huge and silently select the maximum.
    v.clamp(1, TFFA_MATCH_CAP as i32) as usize
}

fn max_group_size() -> usize {
    let v = state::cvar_integer(CVAR_TFFA_MAX_GROUP_SIZE);
    // Same negative-wrap guard as max_matches (bounds 2..=MAX_CLIENTS).
    v.clamp(2, MAX_CLIENTS as i32) as usize
}

fn match_size(match_id: u8) -> usize {
    let table = state::with_state(|s| s.tffa.client_match);
    counted_match_size(match_id, &table, &connected_clients())
}

/// Connected clients (`pers.connected != CON_DISCONNECTED`), read from game
/// memory like the pristine `CalculateRanks`/`TeamCount`. Bots must count too
/// (they can bypass the proxy's `GAME_CLIENT_BEGIN` flag when the game adds
/// them), so the proxy's own `is_connected` mirror is only a fallback for the
/// bootstrap window where the world is not located yet.
pub(crate) fn connected_clients() -> [bool; MAX_CLIENTS] {
    client_census().0
}

/// Playing clients only (connected and not spectators), for the timelimit
/// continuation check.
fn playing_clients() -> [bool; MAX_CLIENTS] {
    client_census().1
}

/// Connected clients and, separately, **playing** clients (connected and not
/// on the spectator team — the pristine `numPlayingClients` filter). The
/// timelimit continuation asks whether a tied match still has someone who can
/// change its score; a match left with only spectators can never untie.
pub(crate) fn client_census() -> ([bool; MAX_CLIENTS], [bool; MAX_CLIENTS]) {
    let g_entities = state::with_state(|s| s.located_game_data.g_entities);
    if g_entities == 0 {
        return (
            state::with_state(|s| core::array::from_fn(|i| s.clients[i].is_connected)),
            [false; MAX_CLIENTS],
        );
    }
    let mut connected = [false; MAX_CLIENTS];
    let mut playing = [false; MAX_CLIENTS];
    for i in 0..MAX_CLIENTS {
        let ent = g_entities + i * SIZEOF_GENTITY;
        // SAFETY: ent is inside the g_entities array.
        let client = unsafe { read_usize(ent + OFFSET_GENTITY_CLIENT) };
        if client == 0 {
            continue;
        }
        // SAFETY: client is a valid gclient_t; both fields are plain ints.
        let conn = unsafe { read_i32(client + OFFSET_GCLIENT_PERS + OFFSET_PERS_CONNECTED) };
        // SAFETY: as above.
        let team = unsafe { read_i32(client + OFFSET_GCLIENT_SESS + OFFSET_SESS_SESSION_TEAM) };
        connected[i] = conn != CON_DISCONNECTED;
        playing[i] = conn == CON_CONNECTED && team != TEAM_SPECTATOR;
    }
    (connected, playing)
}

/// Pure census of one match: connected clients assigned to it only (free and
/// disconnected slots default to main and must not inflate its player count).
fn counted_match_size(
    match_id: u8,
    client_match: &[u8; MAX_CLIENTS],
    connected: &[bool; MAX_CLIENTS],
) -> usize {
    client_match
        .iter()
        .zip(connected)
        .filter(|(m, connected)| **m == match_id && **connected)
        .count()
}

/// Team a creator joins in a just-created match: the smaller of its two tally
/// sides, red on a tie (a fresh slot is 0-0, so creators start red unless a
/// stale tally somehow survived — they should not). Pure for the test.
fn create_team(red: i32, blue: i32) -> i32 {
    if blue < red { TEAM_BLUE } else { TEAM_RED }
}

/// The pristine `SetTeam` argument for a team constant.
fn team_name(team: i32) -> &'static CStr {
    if team == TEAM_BLUE { c"blue" } else { c"red" }
}

/// The slot `tffa_create` opens, or `None` when every slot up to `max` is in
/// use. Slots are `1..=max`; a slot is free when it is
/// inactive and no client is still assigned to it. A slot whose clients are
/// waiting to return to it — a finished match's roster (D-006.10), or a game
/// promoted into the main slot (D-006.11) — is only taken when no free slot
/// without such a group is left, so a new match does not evict a waiting group
/// while an empty slot is available. `reserved` is the id of the live promoted
/// game (it is still being played in main) and is never handed out at all.
/// Pure so the preference is unit-tested.
fn select_create_slot(
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &[u8; MAX_CLIENTS],
    home: &[u8; MAX_CLIENTS],
    max: usize,
    reserved: u8,
) -> Option<u8> {
    let free = |i: usize| {
        i as u8 != reserved && !matches[i].active && client_match.iter().all(|c| *c != i as u8)
    };
    let waiting = |i: usize| home.iter().any(|h| *h == i as u8);
    let last = max.min(TOTAL_MATCH_SLOTS - 1);
    (1..=last)
        .find(|&i| free(i) && !waiting(i) && !matches[i].has_remembered())
        .or_else(|| (1..=last).find(|&i| free(i) && !waiting(i)))
        .or_else(|| (1..=last).find(|&i| free(i)))
        .map(|i| i as u8)
}

fn cmd_create(client_num: c_int) {
    if !enabled() {
        tell(
            client_num,
            "print \"TFFA matches are not enabled on this server (GT_TEAM only).\n\"",
        );
        return;
    }
    if !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return;
    }
    // `tffa_create [password]`: a password makes the match's teams private
    // while spectating stays open. Refused before the travel below, so a bad
    // argument never kills the player for nothing.
    let mut pbuf = [0u8; MAX_TFFA_PASSWORD + 64];
    let pn = cmd_arg(1, &mut pbuf);
    if pn > MAX_TFFA_PASSWORD {
        tell(
            client_num,
            &format!(
                "print \"Password too long (max {MAX_TFFA_PASSWORD} characters); no match created.\n\""
            ),
        );
        return;
    }
    let password = &pbuf[..pn];
    // Once the shared timelimit expired the map is winding down: untied
    // matches are closed and a tied one is playing sudden death. Letting
    // someone open a fresh match would keep the map alive past the end; only
    // the surviving match may finish. Retained from D-032: under D-035 the
    // shared limit never expires with parallel TFFA on, so this always allows.
    if !create_allowed(timelimit_expired()) {
        tell(
            client_num,
            "print \"The timelimit has expired; no new TFFA match can be created. Wait for the running match to finish.\n\"",
        );
        return;
    }
    // Hoisted: `max_matches()` itself takes the state lock, and `with_state`
    // is non-reentrant — calling it inside the closure below deadlocks the
    // engine thread (the `tffa_create` server crash).
    let max = max_matches();
    // A new match inherits the server's limits at creation outside parallel
    // TFFA; with the feature on they are ignored (D-035) and the match starts
    // unlimited until configured in-place.
    let (default_frag, default_time) = server_limits();
    let id = state::with_state(|s| {
        select_create_slot(
            &s.tffa.matches,
            &s.tffa.client_match,
            &s.tffa.home,
            max,
            s.tffa.main_origin,
        )
    });
    let Some(id) = id else {
        tell(client_num, "print \"No free match slot.\n\"");
        return;
    };
    // Travel last among the checks that can refuse: a playing client is
    // moved to spectator (which suicides them), so no refusal may come after
    // it. `tffa_create` works ingame too, like every team request that moves
    // the client between instances.
    if !travel_to_spectator(client_num) {
        return;
    }
    // Leave current match first.
    cmd_leave_silent(client_num);
    // Per-instance world entities (D-006 extension): the instance's own doors,
    // plats, elevators and triggers must exist *before* it is handed a player —
    // a door left shared is activatable from every instance. Capacity is spent
    // on whole instances, so the map either pays for the complete interactive
    // set or the instance is refused.
    if let Err(reason) = realize_instance(id) {
        tell(
            client_num,
            &format!("print \"Cannot create match {id}: {reason}.\n\""),
        );
        return;
    }
    // A fresh match starts unlocked: rows from a previous match in this slot
    // must not carry over.
    crate::teamlock::clear_match(id);
    state::with_state(|s| {
        // Reusing a slot a finished group is waiting for (only done when no
        // idle slot is left) evicts that group: its clients stay in main and no
        // longer return here on the next restart.
        for home in s.tffa.home.iter_mut() {
            if *home == id {
                *home = MAIN_MATCH;
            }
        }
        let m = &mut s.tffa.matches[id as usize];
        m.active = true;
        m.red = 0;
        m.blue = 0;
        // The new match's own limits, `0/0` under parallel TFFA (D-035) and
        // the server values only if the feature were off; its clock starts
        // with the first playing client. The bases are what the per-instance
        // team-size rules restore once no rule applies (D-005).
        m.frag_limit = default_frag;
        m.time_limit = default_time;
        m.base_frag_limit = default_frag;
        m.base_time_limit = default_time;
        m.team_rule = None;
        m.started_at = 0;
        m.vote = state::TffaVote::default();
        // A new match in this slot starts with no memory of the match that
        // finished here before.
        m.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
        // The slot's password is the new match's: a reused slot must never
        // keep the previous match's protection or anyone's authorisation to it.
        m.set_password(password);
        for ok in s.tffa.pass_ok.iter_mut() {
            if *ok == id {
                *ok = MAIN_MATCH;
            }
        }
        if m.has_password() {
            // The creator knows the password they just set.
            s.tffa.pass_ok[client_num as usize] = id;
        }
        assign_client_instance(
            &mut s.tffa.client_match,
            &mut s.tffa.home,
            &mut s.tffa.player_score,
            &mut s.clients,
            client_num,
            id,
        );
    });
    reset_game_scores(client_num);
    // New assignment: other viewers need the prefixed view of this slot,
    // and the creator needs their own match's scores/names.
    // The creator plays from the start. A created match with nobody in game
    // is closed again by `close_empty_created_matches`, so leaving them a
    // spectator would undo the creation on the next frame; join them to the
    // smaller side (red on the fresh 0-0 slot), exactly like `/team red|blue`.
    let team = state::with_state(|s| {
        let m = &s.tffa.matches[id as usize];
        create_team(m.red, m.blue)
    });
    if !set_client_team(client_num, team_name(team)) {
        // No live game entity or no `SetTeam` trampoline: the match would be
        // empty and swept shut next frame. Undo it now and say why.
        close_instance(id);
        tell(
            client_num,
            &format!("print \"Cannot create match {id}: could not join a team.\n\""),
        );
        return;
    }
    // The creator plays here now: any finished game that still remembered them
    // forgets their return (D-006.10). The trampoline above bypasses the
    // `SetTeam` wrapper, so this cannot rely on that observer.
    forget_return_rosters(client_num);
    broadcast_cs_players_slot(client_num);
    refresh_cs_players_for_viewer(client_num);
    let side = if team == TEAM_BLUE { "BLUE" } else { "RED" };
    let limits = format!(
        "fraglimit {}, timelimit {}",
        if default_frag > 0 {
            default_frag.to_string()
        } else {
            "none".to_owned()
        },
        if default_time > 0 {
            format!("{} min", default_time)
        } else {
            "none".to_owned()
        }
    );
    if password.is_empty() {
        tell(
            client_num,
            &format!(
                "print \"Created match {id} ({limits}) and joined {side} team. Others spectate you and join with /team red|blue.\n\""
            ),
        );
    } else {
        tell(
            client_num,
            &format!(
                "print \"Created password-protected match {id} ({limits}) and joined {side} team. Others spectate you, set tffa_password <password>, then join with /team red|blue.\n\""
            ),
        );
    }
}

fn cmd_leave_silent(client_num: c_int) {
    let old = state::with_state(|s| {
        let old = s.tffa.client_match[client_num as usize];
        s.tffa.client_match[client_num as usize] = MAIN_MATCH;
        s.tffa.home[client_num as usize] = MAIN_MATCH;
        s.tffa.player_score[client_num as usize] = 0;
        old
    });
    // Leaving is an explicit move: no finished game may pull them back to
    // their old id at the next restart.
    forget_return_rosters(client_num);
    // A created match nobody is left in game in has nothing to host: close it
    // instead of leaving an empty "active" slot. Main is
    // implicit and never closes.
    close_if_empty(old);
}

/// Close created match `id` once none of its members is in game (connected
/// and off the spectator team). Main is implicit and never closes.
fn close_if_empty(id: u8) {
    if id == MAIN_MATCH || !enabled() || id as usize >= TOTAL_MATCH_SLOTS {
        return;
    }
    let (_, playing) = client_census();
    let empty = state::with_state(|s| {
        s.tffa.matches[id as usize].active
            && !s
                .tffa
                .client_match
                .iter()
                .zip(playing)
                .any(|(m, p)| p && *m == id)
    });
    if empty {
        close_instance(id);
    }
}

/// Pure part of `close_instance`: reset the slot, deactivate it and return
/// everyone still assigned (spectators) to main — runtime slot *and* identity,
/// because the id is gone — reporting the moved clients. Main and out-of-range
/// ids are a no-op.
#[allow(clippy::too_many_arguments)]
fn close_instance_state(
    matches: &mut [state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &mut [u8; MAX_CLIENTS],
    home: &mut [u8; MAX_CLIENTS],
    pass_ok: &mut [u8; MAX_CLIENTS],
    player_score: &mut [i32; MAX_CLIENTS],
    id: u8,
) -> Vec<c_int> {
    let mut moved = Vec::new();
    if id == MAIN_MATCH || id as usize >= TOTAL_MATCH_SLOTS {
        return moved;
    }
    for (cn, m) in client_match.iter_mut().enumerate() {
        if *m == id {
            *m = MAIN_MATCH;
            player_score[cn] = 0;
            moved.push(cn as c_int);
        }
        if home[cn] == id {
            home[cn] = MAIN_MATCH;
        }
        // The id is gone: nobody keeps an authorisation to it, so the slot can
        // be reused by a new match with its own password.
        if pass_ok[cn] == id {
            pass_ok[cn] = MAIN_MATCH;
        }
    }
    let m = &mut matches[id as usize];
    m.red = 0;
    m.blue = 0;
    m.active = false;
    m.end_queued_at = 0;
    m.started_at = 0;
    m.frag_limit = 0;
    m.time_limit = 0;
    m.base_frag_limit = 0;
    m.base_time_limit = 0;
    m.team_rule = None;
    m.vote = state::TffaVote::default();
    m.intermission_at = 0;
    m.inter_ready = [false; MAX_CLIENTS];
    m.inter_ready_since = 0;
    // A closed instance remembers nobody: the slot is free for a new match.
    m.remembered = [REMEMBERED_NONE; MAX_CLIENTS];
    // Its protection dies with it (a new match in the slot sets its own).
    m.clear_password();
    moved
}

/// Close one created match: reset its tallies, free the slot and give its
/// per-instance world back at the next frame start. Remaining assigned
/// members are spectators (the caller only closes matches with nobody in
/// game), so they return to main without another `SetTeam` move; their views
/// and per-match stats are refreshed for the main game.
fn close_instance(id: u8) {
    if id == MAIN_MATCH || id as usize >= TOTAL_MATCH_SLOTS {
        return;
    }
    crate::teamlock::clear_match(id);
    let moved = state::with_state(|s| {
        s.tffa.world_release |= 1u32 << id;
        close_instance_state(
            &mut s.tffa.matches,
            &mut s.tffa.client_match,
            &mut s.tffa.home,
            &mut s.tffa.pass_ok,
            &mut s.tffa.player_score,
            id,
        )
    });
    clear_vote_display(id);
    if moved.is_empty() {
        return;
    }
    for cn in moved {
        // A client that was frozen in this match's intermission (D-033) must
        // not stay frozen in main.
        if state::with_state(|s| s.tffa.inter_pm[cn as usize]) {
            restore_client_pm(cn);
            push_client_time(cn, effective_match(cn));
        }
        reset_slot_stats(cn);
        broadcast_cs_players_slot(cn);
        refresh_cs_players_for_viewer(cn);
    }
    on_set_cs_scores();
}

/// Created matches with no client in game: every member left the team (or
/// left/disconnected) and only spectators remain. Pure so the per-frame sweep
/// is unit-tested; main (id 0) is never reported.
fn empty_created_matches(
    matches: &[state::TffaMatch; TOTAL_MATCH_SLOTS],
    client_match: &[u8; MAX_CLIENTS],
    playing: &[bool; MAX_CLIENTS],
) -> Vec<u8> {
    matches
        .iter()
        .enumerate()
        .filter(|(id, m)| *id != MAIN_MATCH as usize && m.active)
        .filter(|(id, _)| {
            !client_match
                .iter()
                .zip(playing)
                .any(|(cm, p)| *p && *cm == *id as u8)
        })
        .map(|(id, _)| id as u8)
        .collect()
}

/// Per-frame sweep: a created match whose last player went spectator or
/// disconnected closes itself (main stays). Catches moves made by the game
/// (`/team spectator`, forced spectator, disconnect) that no proxy command
/// sees.
fn close_empty_created_matches() {
    let (_, playing) = client_census();
    let empty = state::with_state(|s| {
        empty_created_matches(&s.tffa.matches, &s.tffa.client_match, &playing)
    });
    for id in empty {
        close_instance(id);
    }
}

// ---------------------------------------------------------------------------
// Per-instance limits: rcon, votes and local restarts (D-032)
// ---------------------------------------------------------------------------

/// A `callvote` the proxy owns per instance (D-032).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstanceVoteKind {
    FragLimit,
    TimeLimit,
    Restart,
}

impl InstanceVoteKind {
    fn parse(name: &[u8]) -> Option<Self> {
        if name.eq_ignore_ascii_case(b"fraglimit") {
            Some(Self::FragLimit)
        } else if name.eq_ignore_ascii_case(b"timelimit") {
            Some(Self::TimeLimit)
        } else if name.eq_ignore_ascii_case(b"map_restart") {
            Some(Self::Restart)
        } else {
            None
        }
    }

    fn kind(self) -> u8 {
        match self {
            Self::FragLimit => VOTE_KIND_FRAGLIMIT,
            Self::TimeLimit => VOTE_KIND_TIMELIMIT,
            Self::Restart => VOTE_KIND_RESTART,
        }
    }
}

/// One parsed `rcon` payload the proxy applies to an instance instead of the
/// global cvar/map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RconAction {
    FragLimit,
    TimeLimit,
    Restart,
}

fn parse_rcon(name: &[u8]) -> Option<RconAction> {
    if name.eq_ignore_ascii_case(b"fraglimit") {
        Some(RconAction::FragLimit)
    } else if name.eq_ignore_ascii_case(b"timelimit") {
        Some(RconAction::TimeLimit)
    } else if name.eq_ignore_ascii_case(b"map_restart") {
        Some(RconAction::Restart)
    } else {
        None
    }
}

/// Parse a non-negative limit (`0..=9999`) from a command argument. `Ok(None)`
/// = no argument at all, `Err` = malformed/out of range.
fn parse_limit_arg(raw: Option<&[u8]>) -> Result<Option<i32>, ()> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let text = core::str::from_utf8(raw).map_err(|_| ())?;
    let value: i32 = text.trim().parse().map_err(|_| ())?;
    if (0..=9999).contains(&value) {
        Ok(Some(value))
    } else {
        Err(())
    }
}

/// Connected clients whose **effective** match is `slot` (players and the
/// spectators watching it).
fn instance_viewers(slot: u8) -> Vec<c_int> {
    let connected: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    connected
        .into_iter()
        .filter(|v| effective_match(*v) == slot)
        .collect()
}

/// Send one `print` line to the viewers of one instance.
fn instance_print(slot: u8, text: &str) {
    let message = format!("print \"{text}\n\"");
    for viewer in instance_viewers(slot) {
        tell(viewer, &message);
    }
}

/// The game's own (global) vote strings, read from `level_locals_t`, so a
/// viewer without an instance vote still sees the stock vote box.
fn stock_vote() -> (i32, String, i32, i32) {
    let level = crate::original::level_address();
    if level == 0 {
        return (0, String::new(), 0, 0);
    }
    // SAFETY: level is the game's level_locals_t; the int fields and the
    // NUL-terminated MAX_STRING_CHARS display string are at pinned offsets.
    unsafe {
        let ptr = (level + OFFSET_LEVEL_VOTE_DISPLAY_STRING) as *const u8;
        let len = (0..MAX_STRING_CHARS)
            .position(|i| *ptr.add(i) == 0)
            .unwrap_or(0);
        let text = String::from_utf8_lossy(core::slice::from_raw_parts(ptr, len)).into_owned();
        (
            read_i32(level + OFFSET_LEVEL_VOTE_TIME),
            text,
            read_i32(level + OFFSET_LEVEL_VOTE_YES),
            read_i32(level + OFFSET_LEVEL_VOTE_NO),
        )
    }
}

/// Give one viewer the vote box of `slot`: that match's per-instance vote when
/// it has one, otherwise the game's own (possibly empty) global vote. Returns
/// false when any `cs` was refused (the viewer's reliable window is full), so
/// the caller can retry on a later frame instead of recording a box it does not
/// hold.
fn push_vote_box(viewer: c_int, slot: u8) -> bool {
    let vote = state::with_state(|s| {
        s.tffa
            .matches
            .get(slot as usize)
            .map(|m| m.vote)
            .unwrap_or_default()
    });
    if vote.active {
        let mut ok = send_cs_to_client(viewer, CS_VOTE_TIME, &vote.start.to_string());
        ok &= send_cs_to_client(viewer, CS_VOTE_STRING, &vote_display(vote.kind, vote.value));
        ok &= send_cs_to_client(viewer, CS_VOTE_YES, &vote.yes.to_string());
        ok &= send_cs_to_client(viewer, CS_VOTE_NO, &vote.no.to_string());
        ok
    } else {
        let (time, display, yes, no) = stock_vote();
        let time = if time > 0 {
            time.to_string()
        } else {
            String::new()
        };
        let mut ok = send_cs_to_client(viewer, CS_VOTE_TIME, &time);
        ok &= send_cs_to_client(viewer, CS_VOTE_STRING, &display);
        ok &= send_cs_to_client(viewer, CS_VOTE_YES, &yes.to_string());
        ok &= send_cs_to_client(viewer, CS_VOTE_NO, &no.to_string());
        ok
    }
}

/// Push the box to every viewer of `slot` and remember it.
fn push_vote_to_instance(slot: u8) {
    for viewer in instance_viewers(slot) {
        if push_vote_box(viewer, slot) {
            state::with_state(|s| s.tffa.vote_shown[viewer as usize] = slot);
        } else {
            // A refused `cs` leaves the viewer without the box; `NONE` makes
            // `sync_vote_views` retry on a later frame.
            state::with_state(|s| s.tffa.vote_shown[viewer as usize] = VOTE_SHOWN_NONE);
        }
    }
}

/// Forget that the viewers of `slot` hold its box, so the next
/// [`sync_vote_views`] re-sends them the stock state.
fn clear_vote_display(slot: u8) {
    state::with_state(|s| {
        for viewed in s.tffa.vote_shown.iter_mut() {
            if *viewed == slot {
                *viewed = VOTE_SHOWN_NONE;
            }
        }
    });
}

/// Re-send the right box to a viewer whose effective match changed (join,
/// follow, match close). Called every frame; a stable viewer costs two state
/// reads and no command.
fn sync_vote_views() {
    // Do not add per-viewer commands to a `map_restart` reliable burst
    // (D-006.12); the views are re-synced once it is acknowledged.
    if state::with_state(|s| s.tffa.restart_burst) {
        return;
    }
    let viewers: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    for viewer in viewers {
        let effective = effective_match(viewer);
        let shown = state::with_state(|s| s.tffa.vote_shown[viewer as usize]);
        if shown != effective && push_vote_box(viewer, effective) {
            state::with_state(|s| s.tffa.vote_shown[viewer as usize] = effective);
        }
    }
}

/// The engine just broadcast the game's own `CS_VOTE_*` (a stock vote started,
/// changed or ended). Any viewer holding an instance vote was overwritten with
/// it: re-send the instance box.
pub fn on_stock_vote_update() {
    if !enabled() {
        return;
    }
    let viewers: Vec<(c_int, u8)> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .filter_map(|v| {
                let shown = s.tffa.vote_shown[v as usize];
                (shown != VOTE_SHOWN_NONE
                    && s.tffa
                        .matches
                        .get(shown as usize)
                        .is_some_and(|m| m.vote.active))
                .then_some((v, shown))
            })
            .collect()
    });
    for (viewer, slot) in viewers {
        if !push_vote_box(viewer, slot) {
            // The stock broadcast won the client's box and our re-send was
            // refused: forget the view so `sync_vote_views` retries it.
            state::with_state(|s| s.tffa.vote_shown[viewer as usize] = VOTE_SHOWN_NONE);
        }
    }
}

/// The engine broadcast a global `CS_SERVERINFO`/`CS_LEVEL_START_TIME` (a
/// serverinfo cvar changed, or a map spawn). That overwrote the per-viewer
/// values: re-push them on the next frame, where the traps are not re-entered.
pub fn on_stock_time_update() {
    if enabled() {
        state::with_state(|s| s.tffa.time_resync = true);
    }
}

/// The `level.time` a viewer's stock timer starts from: the match's own clock
/// start when it has one, otherwise "now" (the timer reads 0 and the real start
/// is pushed the frame play begins).
pub(crate) fn client_time_base(started_at: i32, now: i32) -> i32 {
    if started_at != 0 {
        started_at
    } else {
        now.max(1)
    }
}

/// The server's `CS_SERVERINFO` with one match's `timelimit`/`fraglimit`
/// substituted. The stock cgame reads both (and nothing else that changes
/// per match) from this string in `CG_ParseServerinfo` (`cg_servercmds.c`).
pub(crate) fn match_serverinfo(info: &[u8], time_limit: i32, frag_limit: i32) -> Vec<u8> {
    let info = info_set_bytes(info, b"timelimit", time_limit.to_string().as_bytes());
    info_set_bytes(&info, b"fraglimit", frag_limit.to_string().as_bytes())
}

/// Give one viewer its match's timer and limits through the stock
/// `CS_LEVEL_START_TIME` and `CS_SERVERINFO` configstrings: the client then
/// shows that match's elapsed time, its 5-min/1-min warnings and its fraglimit
/// warning with no client change (D-032). Returns false when a `cs` was refused
/// (reliable pressure), so the caller retries later.
fn push_client_time(viewer: c_int, slot: u8) -> bool {
    let (started_at, time_limit, frag_limit, intermission) = state::with_state(|s| {
        s.tffa
            .matches
            .get(slot as usize)
            .map(|m| {
                (
                    m.started_at,
                    m.time_limit,
                    m.frag_limit,
                    // The engine's own global intermission also turns the flag
                    // on for everyone (a map-wide end); do not override it.
                    m.in_intermission() || s.tffa.intermission,
                )
            })
            .unwrap_or((0, 0, 0, false))
    });
    let start = client_time_base(started_at, level_time());
    let mut ok = send_cs_to_client(viewer, CS_LEVEL_START_TIME, &start.to_string());
    ok &= send_cs_to_client(
        viewer,
        CS_INTERMISSION,
        if intermission { "1" } else { "0" },
    );
    if let Some(info) = get_live_cs(CS_SERVERINFO) {
        let info = match_serverinfo(&info, time_limit, frag_limit);
        // A long serverinfo is framed in `bcs0/1/2` chunks like the engine does.
        ok &= send_cs_to_client_bytes(viewer, CS_SERVERINFO, &info);
    }
    ok
}

/// Send one viewer the game's own final scoreboard (`DeathmatchScoreboardMessage`);
/// the `G_SEND_SERVER_COMMAND` trap rewrites the `scores` text for the viewer's
/// match (D-006.5, D-033).
fn send_board_to(viewer: c_int) {
    let Some(send) = crate::original::deathmatch_scoreboard_message() else {
        return;
    };
    let g_entities = state::with_state(|s| s.located_game_data.g_entities);
    if g_entities == 0 || !(0..MAX_CLIENTS as c_int).contains(&viewer) {
        return;
    }
    let ent = g_entities + viewer as usize * SIZEOF_GENTITY;
    // SAFETY: viewer < MAX_CLIENTS, so ent is inside the g_entities array; the
    // exported `DeathmatchScoreboardMessage` sends a `scores` command to it.
    unsafe { send(ent) };
}

/// Send the final board to every player and watcher of a match.
fn send_match_board(slot: u8) {
    for viewer in instance_viewers(slot) {
        send_board_to(viewer);
    }
}

// ---------------------------------------------------------------------------
// Per-match intermission (D-033)
// ---------------------------------------------------------------------------

/// Stock `CheckIntermissionExit`: never leave in less than five seconds.
const INTERMISSION_MIN_MS: i32 = 5_000;
/// Stock `CheckIntermissionExit`: ten seconds after the first ready press.
const INTERMISSION_TIMEOUT_MS: i32 = 10_000;

/// The live `gclient_t*` of a client slot (0 when absent).
fn client_of_slot(client_num: c_int) -> usize {
    let g_entities = state::with_state(|s| s.located_game_data.g_entities);
    if g_entities == 0 || !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return 0;
    }
    let ent = g_entities + client_num as usize * SIZEOF_GENTITY;
    // SAFETY: ent is inside the g_entities array.
    unsafe { read_usize(ent + OFFSET_GENTITY_CLIENT) }
}

/// The stock `STAT_CLIENTS_READY` bit mask of a match's ready clients (the
/// scoreboard draws the READY marker from it).
fn intermission_ready_mask(slot: u8) -> i32 {
    state::with_state(|s| {
        let m = &s.tffa.matches[slot as usize];
        let mut mask = 0;
        for (cn, ready) in m.inter_ready.iter().enumerate().take(16) {
            if *ready {
                mask |= 1 << cn;
            }
        }
        mask
    })
}

/// Freeze every player and watcher of a match in intermission: the stock
/// `PM_INTERMISSION` makes cgame draw the board and stops movement; the ready
/// mask feeds the scoreboard's READY markers. Also refreshes the remembered
/// usercmd buttons so a key held when the match ended is not a ready press.
fn apply_intermission_state(slot: u8) {
    let mask = intermission_ready_mask(slot);
    for viewer in instance_viewers(slot) {
        let client = client_of_slot(viewer);
        if client == 0 {
            continue;
        }
        // SAFETY: client is a live gclient_t; pers.cmd/ps are its fields.
        let buttons = unsafe {
            read_i32(client + OFFSET_GCLIENT_PERS + OFFSET_PERS_CMD + OFFSET_USERCMD_BUTTONS)
        };
        state::with_state(|s| {
            s.tffa.inter_buttons[viewer as usize] = buttons;
            s.tffa.inter_pm[viewer as usize] = true;
        });
        // SAFETY: as above; the playerState_t is at the start of gclient_t.
        unsafe {
            write_i32(
                client + OFFSET_GCLIENT_PS + OFFSET_PS_PM_TYPE,
                PM_INTERMISSION,
            );
            write_i32(
                client + OFFSET_GCLIENT_PS + OFFSET_PS_STATS + STAT_CLIENTS_READY * 4,
                mask,
            );
        }
    }
}

/// Undo the proxy's `PM_INTERMISSION` for one client: a player returns to
/// `PM_NORMAL` (the restart respawns them), a spectator to `PM_SPECTATOR`.
fn restore_client_pm(client_num: c_int) {
    let client = client_of_slot(client_num);
    if client == 0 {
        state::with_state(|s| s.tffa.inter_pm[client_num as usize] = false);
        return;
    }
    let spectator = session_team_of(client_num) == Some(TEAM_SPECTATOR);
    let pm_type = if spectator { PM_SPECTATOR } else { PM_NORMAL };
    // SAFETY: client is a live gclient_t; ps is at its start.
    unsafe {
        write_i32(client + OFFSET_GCLIENT_PS + OFFSET_PS_PM_TYPE, pm_type);
        write_i32(
            client + OFFSET_GCLIENT_PS + OFFSET_PS_STATS + STAT_CLIENTS_READY * 4,
            0,
        );
    }
    state::with_state(|s| {
        s.tffa.inter_pm[client_num as usize] = false;
        s.tffa.inter_buttons[client_num as usize] = 0;
    });
}

/// A match hit its limit: keep it active and its final tallies, freeze its
/// players and watchers on the stock intermission board, and let them ready
/// for the local restart (D-033).
fn enter_match_intermission(slot: u8, reason: &'static str, connected: &[bool; MAX_CLIENTS]) {
    let now = level_time();
    let result = state::with_state(|s| {
        let m = &s.tffa.matches[slot as usize];
        let result = collect_result(s, slot, m.red, m.blue, reason, connected);
        let m = &mut s.tffa.matches[slot as usize];
        m.end_queued_at = 0;
        m.intermission_at = now.max(1);
        m.inter_ready = [false; MAX_CLIENTS];
        m.inter_ready_since = 0;
        m.vote = state::TffaVote::default();
        result
    });
    let label = runtime_label(slot);
    let reds = if result.red_names.is_empty() {
        "-".to_owned()
    } else {
        result.red_names.join(", ")
    };
    let blues = if result.blue_names.is_empty() {
        "-".to_owned()
    } else {
        result.blue_names.join(", ")
    };
    instance_print(
        slot,
        &format!(
            "^3{label} ended ({reason}): RED {} - BLUE {}.^7 RED: {reds} | BLUE: {blues}. Press ^3attack^7 (or use) to ready; the match restarts when everyone is ready.",
            result.red, result.blue
        ),
    );
    crate::hooks::game::print_tffa_match_stats_in(&result.members, Some(slot));
    // A vote box from before the end does not survive the board.
    clear_vote_display(slot);
    // Timer, limits, CS_INTERMISSION and the final board for every viewer.
    push_time_to_instance(slot);
    apply_intermission_state(slot);
    send_match_board(slot);
    eprintln!(
        "----- proxy-rs: TFFA {} entered intermission ({reason}) {}-{}",
        result.identity, result.red, result.blue
    );
}

/// Stock `ClientIntermissionThink`: a **new** attack/use press counts as ready.
fn intermission_ready_press(old: i32, buttons: i32) -> bool {
    (buttons & (BUTTON_ATTACK | BUTTON_USE_HOLDABLE)) & (old ^ buttons) != 0
}

/// Stock `CheckIntermissionExit`, narrowed to one match: five-second minimum,
/// exit when everyone is ready or ten seconds after the first ready press.
/// `humans == 0` (a bot-only match) exits at the minimum.
fn intermission_should_exit(
    start: i32,
    ready_since: i32,
    ready: i32,
    not_ready: i32,
    humans: i32,
    now: i32,
) -> bool {
    if start == 0 || now.wrapping_sub(start) < INTERMISSION_MIN_MS {
        return false;
    }
    if humans == 0 {
        return true;
    }
    if ready == 0 {
        return false;
    }
    if not_ready == 0 {
        return true;
    }
    ready_since != 0 && now.wrapping_sub(ready_since) >= INTERMISSION_TIMEOUT_MS
}

/// Stock `CheckIntermissionExit` over the match's own viewers: five-second
/// minimum, exit when everyone is ready, or ten seconds after the first ready.
/// Bots never count; a match with no human viewer exits after the minimum.
fn evaluate_intermission_exit(slot: u8, now: i32) {
    let (start, since) = state::with_state(|s| {
        let m = &s.tffa.matches[slot as usize];
        (m.intermission_at, m.inter_ready_since)
    });
    if start == 0 || now.wrapping_sub(start) < INTERMISSION_MIN_MS {
        return;
    }
    let mut ready = 0;
    let mut not_ready = 0;
    let mut humans = 0;
    for viewer in instance_viewers(slot) {
        let (bot, is_ready) = state::with_state(|s| {
            (
                s.clients[viewer as usize].is_bot,
                s.tffa.matches[slot as usize].inter_ready[viewer as usize],
            )
        });
        if bot {
            continue;
        }
        humans += 1;
        if is_ready {
            ready += 1;
        } else {
            not_ready += 1;
        }
    }
    if humans == 0 {
        exit_match_intermission(slot);
        return;
    }
    if ready == 0 {
        // Stock: nobody wants to go, so the exit timer is cleared and starts
        // again if someone readies later.
        if since != 0 {
            state::with_state(|s| s.tffa.matches[slot as usize].inter_ready_since = 0);
        }
        return;
    }
    let since = if since == 0 {
        let started = now.max(1);
        state::with_state(|s| s.tffa.matches[slot as usize].inter_ready_since = started);
        started
    } else {
        since
    };
    if intermission_should_exit(start, since, ready, not_ready, humans, now) {
        exit_match_intermission(slot);
    }
}

/// End one match's intermission: restore the stock rendering/camera and queue
/// its local restart (only this instance, D-033).
fn exit_match_intermission(slot: u8) {
    state::with_state(|s| {
        let m = &mut s.tffa.matches[slot as usize];
        m.intermission_at = 0;
        m.inter_ready = [false; MAX_CLIENTS];
        m.inter_ready_since = 0;
    });
    for viewer in instance_viewers(slot) {
        restore_client_pm(viewer);
    }
    // CS_INTERMISSION 0 (and the current timer) before the restart re-points it.
    push_time_to_instance(slot);
    eprintln!("----- proxy-rs: TFFA {slot} intermission over — restarting only this match");
    request_restart(slot);
}

/// Per-frame pass, after the game frame: keep active intermissions frozen and
/// resolve ready/exit; restore clients whose match left the intermission.
pub fn on_intermission_frame(now: i32) {
    if !enabled() {
        return;
    }
    let slots: Vec<u8> = state::with_state(|s| {
        s.tffa
            .matches
            .iter()
            .enumerate()
            .filter(|(_, m)| m.in_intermission())
            .map(|(i, _)| i as u8)
            .collect()
    });
    for slot in slots {
        apply_intermission_state(slot);
        evaluate_intermission_exit(slot, now);
    }
    let marked: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS)
            .filter(|cn| s.tffa.inter_pm[*cn])
            .map(|cn| cn as c_int)
            .collect()
    });
    for client_num in marked {
        let slot = effective_match(client_num);
        let still = state::with_state(|s| {
            s.tffa
                .matches
                .get(slot as usize)
                .is_some_and(|m| m.in_intermission())
        });
        if !still {
            restore_client_pm(client_num);
            push_client_time(client_num, slot);
        }
    }
}

/// `ClientThink_real` detour body: a player or watcher of a match in its
/// intermission is frozen (the pristine think is skipped) and its attack/use
/// press marks it ready, mirroring the stock `ClientIntermissionThink`.
pub unsafe fn intermission_think(client_num: c_int, client: usize) -> bool {
    if !enabled() || !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return false;
    }
    let slot = effective_match(client_num);
    let intermission = state::with_state(|s| {
        s.tffa
            .matches
            .get(slot as usize)
            .is_some_and(|m| m.in_intermission())
    });
    if !intermission {
        state::with_state(|s| s.tffa.inter_buttons[client_num as usize] = 0);
        return false;
    }
    if client != 0 {
        // SAFETY: client is the live gclient_t of this think; pers.cmd is its
        // last usercmd, copied by `ClientThink` before this detour.
        let buttons = unsafe {
            read_i32(client + OFFSET_GCLIENT_PERS + OFFSET_PERS_CMD + OFFSET_USERCMD_BUTTONS)
        };
        state::with_state(|s| {
            let old = s.tffa.inter_buttons[client_num as usize];
            s.tffa.inter_buttons[client_num as usize] = buttons;
            // Stock `ClientIntermissionThink`: a new attack/use press.
            if intermission_ready_press(old, buttons) {
                if let Some(m) = s.tffa.matches.get_mut(slot as usize) {
                    m.inter_ready[client_num as usize] = true;
                }
            }
        });
    }
    true
}

/// Push the timer/limits of `slot` to its players and watchers.
fn push_time_to_instance(slot: u8) {
    for viewer in instance_viewers(slot) {
        if push_client_time(viewer, slot) {
            state::with_state(|s| s.tffa.time_shown[viewer as usize] = slot);
        } else {
            // Refused `cs`: retry through the per-frame sync.
            state::with_state(|s| s.tffa.time_shown[viewer as usize] = VOTE_SHOWN_NONE);
        }
    }
}

/// The chat line a match receives when `proxy_sv_teamSizeRules` changes its
/// limits (D-005.6). `size` is the applied rule's team size, `None` when no
/// rule matches any more and the match returned to its creation defaults.
fn rule_change_message(label: &str, size: Option<i32>, time_limit: i32, frag_limit: i32) -> String {
    let limit = |value: i32| {
        if value > 0 {
            value.to_string()
        } else {
            "unlimited".to_owned()
        }
    };
    match size {
        Some(size) => format!(
            "^3{label}: size rules updated ({size} vs {size}) - timelimit {}, fraglimit {}.^7",
            limit(time_limit),
            limit(frag_limit)
        ),
        None => format!(
            "^3{label}: size rules cleared - timelimit {}, fraglimit {}.^7",
            limit(time_limit),
            limit(frag_limit)
        ),
    }
}

/// A match's limits changed outside the rcon/vote paths (the per-instance
/// team-size rules, D-005.6): tell the people playing or watching it, then
/// refresh their stock timer/limit values.
pub(crate) fn on_rule_limits_changed(slot: u8, size: Option<i32>) {
    let (label, time_limit, frag_limit) = state::with_state(|s| {
        let m = &s.tffa.matches[slot as usize];
        (
            match_label(slot_identity(s.tffa.main_origin, slot)),
            m.time_limit,
            m.frag_limit,
        )
    });
    let message = rule_change_message(&label, size, time_limit, frag_limit);
    push_time_to_instance(slot);
    instance_print(slot, &message);
}

/// Re-push every viewer's match timer/limits (a global serverinfo/spawn
/// broadcast overwrote them).
fn push_all_client_times() {
    let connected: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    for viewer in connected {
        let slot = effective_match(viewer);
        if push_client_time(viewer, slot) {
            state::with_state(|s| s.tffa.time_shown[viewer as usize] = slot);
        } else {
            state::with_state(|s| s.tffa.time_shown[viewer as usize] = VOTE_SHOWN_NONE);
        }
    }
}

/// Restore the engine's own `CS_LEVEL_START_TIME`/`CS_SERVERINFO` to every
/// client (feature disabled). Bypasses the reliable-pressure deferral, which
/// would never run once the instance core is off.
fn restore_global_time_views() {
    let start = get_live_cs(CS_LEVEL_START_TIME);
    let info = get_live_cs(CS_SERVERINFO);
    let viewers: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|v| s.clients[*v as usize].is_connected)
            .collect()
    });
    for viewer in viewers {
        if let Some(start) = &start {
            let _ = send_cs_now_bytes(viewer, CS_LEVEL_START_TIME, start);
        }
        if let Some(info) = &info {
            let _ = send_cs_now_bytes(viewer, CS_SERVERINFO, info);
        }
    }
    state::with_state(|s| s.tffa.time_shown = [VOTE_SHOWN_NONE; MAX_CLIENTS]);
}

/// One undecided instance vote's state (D-032), mirroring the stock rule: pass
/// once more than half the match's playing clients voted yes, fail once half or
/// more voted no, fail at the 30 s window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoteOutcome {
    Waiting,
    Pass,
    Fail,
}

fn vote_outcome(yes: i32, no: i32, voters: i32, elapsed_ms: i32) -> VoteOutcome {
    if elapsed_ms >= VOTE_TIME_MS {
        return VoteOutcome::Fail;
    }
    if voters > 0 && yes > voters / 2 {
        return VoteOutcome::Pass;
    }
    if voters > 0 && no >= voters / 2 {
        return VoteOutcome::Fail;
    }
    VoteOutcome::Waiting
}

/// Per-frame per-instance vote resolution (D-032): 30 s window, a majority of
/// the match's playing clients, the stock 3 s execution delay. Runs after the
/// game frame so a vote cast this frame counts.
pub fn on_admin_frame(now: i32) {
    if state::with_state(|s| s.tffa.intermission) {
        // The map is ending: no vote survives it.
        let slots: Vec<u8> = state::with_state(|s| {
            s.tffa
                .matches
                .iter()
                .enumerate()
                .filter(|(_, m)| m.vote.active)
                .map(|(i, _)| i as u8)
                .collect()
        });
        for slot in slots {
            abort_vote(slot);
        }
        sync_vote_views();
        return;
    }
    let (_, playing) = client_census();
    #[derive(Clone, Copy)]
    enum Decision {
        Pass,
        Fail,
        Execute,
        Cancel,
    }
    let mut decisions: Vec<(u8, Decision)> = Vec::new();
    state::with_state(|s| {
        let table = s.tffa.client_match;
        for (slot, m) in s.tffa.matches.iter_mut().enumerate() {
            if !m.vote.active {
                continue;
            }
            if !m.active {
                decisions.push((slot as u8, Decision::Cancel));
                continue;
            }
            // The pristine `numVotingClients`: connected non-bots on a playing
            // team (spectators and bots do not vote).
            let voters = (0..MAX_CLIENTS)
                .filter(|cn| playing[*cn] && table[*cn] as usize == slot && !s.clients[*cn].is_bot)
                .count() as i32;
            if m.vote.execute_at != 0 {
                if now >= m.vote.execute_at {
                    decisions.push((slot as u8, Decision::Execute));
                }
                continue;
            }
            match vote_outcome(
                m.vote.yes,
                m.vote.no,
                voters,
                now.wrapping_sub(m.vote.start),
            ) {
                VoteOutcome::Waiting => {}
                VoteOutcome::Fail => decisions.push((slot as u8, Decision::Fail)),
                VoteOutcome::Pass => {
                    // Stock: execute 3 s after the majority is reached.
                    m.vote.execute_at = now.max(1).saturating_add(VOTE_EXECUTE_MS);
                    decisions.push((slot as u8, Decision::Pass));
                }
            }
        }
    });
    for (slot, decision) in decisions {
        match decision {
            Decision::Pass => instance_print(slot, "^3Vote passed.^7 Applying in 3 seconds."),
            Decision::Fail => {
                abort_vote(slot);
                instance_print(slot, "^3Vote failed.^7");
            }
            Decision::Cancel => abort_vote(slot),
            Decision::Execute => apply_vote(slot),
        }
    }
    sync_vote_views();
}

/// Drop one match's vote.
fn abort_vote(slot: u8) {
    state::with_state(|s| {
        if let Some(m) = s.tffa.matches.get_mut(slot as usize) {
            m.vote = state::TffaVote::default();
        }
    });
    clear_vote_display(slot);
}

/// Apply the effect of a passed vote and close it.
fn apply_vote(slot: u8) {
    let (kind, value, active) = state::with_state(|s| {
        s.tffa
            .matches
            .get(slot as usize)
            .map(|m| (m.vote.kind, m.vote.value, m.active))
            .unwrap_or((VOTE_KIND_NONE, 0, false))
    });
    if !active {
        abort_vote(slot);
        return;
    }
    match kind {
        VOTE_KIND_FRAGLIMIT => {
            state::with_state(|s| {
                s.tffa.matches[slot as usize].frag_limit = value;
            });
            push_time_to_instance(slot);
        }
        VOTE_KIND_TIMELIMIT => {
            // "Keeps the original start": the new limit applies to elapsed
            // time, exactly as an rcon change does (started_at untouched).
            state::with_state(|s| {
                s.tffa.matches[slot as usize].time_limit = value;
            });
            push_time_to_instance(slot);
        }
        VOTE_KIND_RESTART => request_restart(slot),
        _ => {}
    }
    abort_vote(slot);
    instance_print(
        slot,
        &format!("^3Vote passed: {}.^7", vote_display(kind, value)),
    );
}

/// Start one match's vote from a client command. Always answers the caller (the
/// command is claimed even when refused, so the stock global vote cannot start).
fn start_instance_vote(client_num: c_int, kind: InstanceVoteKind, value: i32) {
    // SAFETY: engine syscall registered; the cvar is the game's own.
    let allow = unsafe { crate::syscall::cvar_variable_integer_value(c"g_allowVote") } != 0;
    if !allow {
        tell(client_num, "print \"Voting is disabled on this server.\n\"");
        return;
    }
    let slot = effective_match(client_num);
    let (active, intermission) = state::with_state(|s| {
        let m = &s.tffa.matches[slot as usize];
        (m.active, m.in_intermission())
    });
    if !active {
        tell(client_num, "print \"That match no longer exists.\n\"");
        return;
    }
    if intermission {
        tell(
            client_num,
            "print \"This match is in its intermission and will restart shortly.\n\"",
        );
        return;
    }
    if session_team_of(client_num) == Some(TEAM_SPECTATOR) {
        tell(client_num, "print \"Spectators cannot call votes.\n\"");
        return;
    }
    let now = level_time();
    let started = state::with_state(|s| {
        let m = &mut s.tffa.matches[slot as usize];
        if m.vote.active {
            return false;
        }
        m.vote = state::TffaVote {
            active: true,
            kind: kind.kind(),
            value,
            start: now.max(1),
            yes: 1,
            no: 0,
            execute_at: 0,
            voted: [false; MAX_CLIENTS],
        };
        m.vote.voted[client_num as usize] = true;
        true
    });
    if !started {
        tell(
            client_num,
            "print \"A vote is already in progress in this match.\n\"",
        );
        return;
    }
    let mut raw = [0u8; crate::sdk::MAX_NETNAME];
    crate::hooks::game::client_clean_netname(client_num, &mut raw);
    let name = String::from_utf8_lossy(&raw[..crate::utils::c_strlen(&raw)])
        .chars()
        .map(|ch| {
            if ch == '"' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .take(24)
        .collect::<String>();
    push_vote_to_instance(slot);
    instance_print(
        slot,
        &format!(
            "{name}^7 called a vote: ^3{}.",
            vote_display(kind.kind(), value)
        ),
    );
}

/// `callvote fraglimit|timelimit|map_restart` and `vote yes|no` (D-032). Returns
/// true when the proxy owns the command (do not forward it to the game).
fn handle_admin_client_command(client_num: c_int) -> bool {
    if !enabled() || !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return false;
    }
    let mut name = [0u8; MAX_TOKEN_CHARS];
    let n = cmd_arg(0, &mut name);
    let name = &name[..n];
    if name.eq_ignore_ascii_case(b"vote") {
        return handle_instance_vote_command(client_num);
    }
    if !name.eq_ignore_ascii_case(b"callvote") {
        return false;
    }
    let mut arg = [0u8; MAX_TOKEN_CHARS];
    let an = cmd_arg(1, &mut arg);
    let Some(kind) = InstanceVoteKind::parse(&arg[..an]) else {
        return false;
    };
    match kind {
        InstanceVoteKind::Restart => start_instance_vote(client_num, kind, 0),
        InstanceVoteKind::FragLimit | InstanceVoteKind::TimeLimit => {
            let value = {
                let mut buf = [0u8; 64];
                let len = cmd_arg(2, &mut buf);
                let raw = (len != 0).then_some(&buf[..len]);
                match parse_limit_arg(raw) {
                    Ok(Some(value)) => value,
                    Ok(None) => {
                        tell(
                            client_num,
                            &format!(
                                "print \"Usage: callvote {} <0-9999>.\n\"",
                                if kind == InstanceVoteKind::FragLimit {
                                    "fraglimit"
                                } else {
                                    "timelimit"
                                }
                            ),
                        );
                        return true;
                    }
                    Err(()) => {
                        tell(
                            client_num,
                            "print \"Invalid value (use 0-9999; 0 = no limit).\n\"",
                        );
                        return true;
                    }
                }
            };
            start_instance_vote(client_num, kind, value);
        }
    }
    true
}

/// `vote <yes|no>` against the caller's own match vote. Returns false (leave it
/// to the game) when that match has no instance vote: a stock global vote is
/// still the stock one.
fn handle_instance_vote_command(client_num: c_int) -> bool {
    let slot = effective_match(client_num);
    let active = state::with_state(|s| {
        s.tffa
            .matches
            .get(slot as usize)
            .is_some_and(|m| m.active && m.vote.active)
    });
    if !active {
        return false;
    }
    if session_team_of(client_num) == Some(TEAM_SPECTATOR) {
        tell(client_num, "print \"Spectators cannot vote.\n\"");
        return true;
    }
    let mut arg = [0u8; MAX_TOKEN_CHARS];
    let n = cmd_arg(1, &mut arg);
    let yes = matches!(arg[..n].first().copied(), Some(b'y' | b'Y' | b'1'));
    let fresh = state::with_state(|s| {
        let m = &mut s.tffa.matches[slot as usize];
        if m.vote.voted[client_num as usize] {
            return false;
        }
        m.vote.voted[client_num as usize] = true;
        if yes {
            m.vote.yes += 1;
        } else {
            m.vote.no += 1;
        }
        true
    });
    if !fresh {
        tell(client_num, "print \"You have already voted.\n\"");
        return true;
    }
    tell(client_num, "print \"Vote cast.\n\"");
    push_vote_to_instance(slot);
    true
}

/// `rcon timelimit|fraglimit|map_restart` from a connected admin (D-032). The
/// command is applied to the match the admin is in or watching, and the global
/// cvar/map is left alone. `name`/`value` are the rcon payload's
/// `Cmd_Argv(2)`/`Cmd_Argv(3)`; returns true when consumed.
pub fn handle_admin_rcon(client_num: c_int, name: &[u8], value: Option<&[u8]>) -> bool {
    if !enabled() || !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return false;
    }
    // The address match is only an attribution hint: a stale netchan address in
    // a free slot must not carry an admin's command into main.
    if !state::with_state(|s| s.clients[client_num as usize].is_connected) {
        return false;
    }
    let Some(action) = parse_rcon(name) else {
        return false;
    };
    let slot = effective_match(client_num);
    eprintln!(
        "----- proxy-rs: rcon {:?} -> TFFA {} (sender slot {client_num})",
        action, slot
    );
    let active = state::with_state(|s| s.tffa.matches.get(slot as usize).is_some_and(|m| m.active));
    if !active {
        tell(client_num, "print \"That match no longer exists.\n\"");
        return true;
    }
    match action {
        RconAction::Restart => {
            request_restart(slot);
            tell(
                client_num,
                &format!("print \"{} map_restart requested.\n\"", runtime_label(slot)),
            );
        }
        RconAction::FragLimit | RconAction::TimeLimit => {
            let is_frag = action == RconAction::FragLimit;
            let current = state::with_state(|s| {
                let m = &s.tffa.matches[slot as usize];
                if is_frag { m.frag_limit } else { m.time_limit }
            });
            let value = match parse_limit_arg(value) {
                Ok(Some(value)) => value,
                Ok(None) => {
                    tell(
                        client_num,
                        &format!(
                            "print \"{}: {} {}.\n\"",
                            runtime_label(slot),
                            if is_frag { "fraglimit" } else { "timelimit" },
                            if current > 0 {
                                current.to_string()
                            } else {
                                "unlimited".to_owned()
                            }
                        ),
                    );
                    return true;
                }
                Err(()) => {
                    tell(
                        client_num,
                        "print \"Invalid value (use 0-9999; 0 = no limit).\n\"",
                    );
                    return true;
                }
            };
            state::with_state(|s| {
                let m = &mut s.tffa.matches[slot as usize];
                if is_frag {
                    m.frag_limit = value;
                } else {
                    // "Keeps the original start": apply the new limit to the
                    // time already played in this match.
                    m.time_limit = value;
                }
            });
            // The stock client must see the new limits at once (its warnings
            // come from `cgs.fraglimit`/`cgs.timelimit`).
            push_time_to_instance(slot);
            instance_print(
                slot,
                &format!(
                    "{}: {} set to {}.",
                    runtime_label(slot),
                    if is_frag { "fraglimit" } else { "timelimit" },
                    if value > 0 {
                        value.to_string()
                    } else {
                        "unlimited".to_owned()
                    }
                ),
            );
        }
    }
    true
}

/// Label of the game currently in a runtime slot (a promoted game keeps its
/// own id while it runs in the main slot, D-006.11).
fn runtime_label(slot: u8) -> String {
    let origin = state::with_state(|s| s.tffa.main_origin);
    match_label(slot_identity(origin, slot))
}

/// Queue a per-instance `map_restart` (D-032): applied at the next frame start,
/// where a created instance can give its clones back and rebuild them between
/// game frames.
fn request_restart(slot: u8) {
    let active = state::with_state(|s| s.tffa.matches.get(slot as usize).is_some_and(|m| m.active));
    if !active {
        return;
    }
    state::with_state(|s| {
        s.tffa.local_restart |= 1u32 << slot;
        if slot != MAIN_MATCH {
            s.tffa.world_release |= 1u32 << slot;
        }
        if let Some(m) = s.tffa.matches.get_mut(slot as usize) {
            // A restart cancels a pending end: the match starts over instead of
            // finishing in the one-second window before the restart applies.
            m.end_queued_at = 0;
            m.vote = state::TffaVote::default();
            // A restart also ends a match intermission (D-033); the per-frame
            // pass restores the clients' `pm_type`.
            m.intermission_at = 0;
            m.inter_ready = [false; MAX_CLIENTS];
            m.inter_ready_since = 0;
        }
    });
    clear_vote_display(slot);
    instance_print(slot, &format!("^3{} restarting.^7", runtime_label(slot)));
}

/// Apply the queued per-instance restarts at the next frame start.
fn apply_pending_restarts() {
    let pending = state::with_state(|s| core::mem::take(&mut s.tffa.local_restart));
    if pending == 0 || !enabled() {
        return;
    }
    // The map is ending: a local restart has nothing to restart.
    if state::with_state(|s| s.tffa.intermission) {
        return;
    }
    for slot in 0..TOTAL_MATCH_SLOTS {
        if pending & (1u32 << slot) == 0 {
            continue;
        }
        let active = state::with_state(|s| s.tffa.matches[slot].active);
        if !active {
            continue;
        }
        // Main is the real map: it has no clone set to rebuild (the full map
        // world stays), so it gets the score/player half of the restart only.
        if slot != MAIN_MATCH as usize {
            if let Err(reason) = realize_instance(slot as u8) {
                eprintln!(
                    "----- proxy-rs: TFFA {slot} world could not be rebuilt on restart: {reason}"
                );
            }
        }
        restart_match(slot as u8);
    }
}

/// Reset one match in place: tallies, clock and vote zero; every member
/// respawned on their team (the pristine `SetTeam` spectator round-trip) and
/// their per-match stats cleared.
fn restart_match(slot: u8) {
    let members: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS)
            .filter(|cn| s.clients[*cn].is_connected && s.tffa.client_match[*cn] == slot)
            .map(|cn| cn as c_int)
            .collect()
    });
    // `session_team_of` takes the state lock, so collect the teams outside it.
    let playing: Vec<(c_int, i32)> = members
        .iter()
        .filter_map(|cn| {
            let team = session_team_of(*cn)?;
            (team == TEAM_RED || team == TEAM_BLUE).then_some((*cn, team))
        })
        .collect();
    state::with_state(|s| {
        let m = &mut s.tffa.matches[slot as usize];
        m.red = 0;
        m.blue = 0;
        m.end_queued_at = 0;
        m.started_at = 0;
        m.vote = state::TffaVote::default();
        m.intermission_at = 0;
        m.inter_ready = [false; MAX_CLIENTS];
        m.inter_ready_since = 0;
        for cn in &members {
            s.tffa.player_score[*cn as usize] = 0;
        }
    });
    // Spectator then back: the game's own respawn path, in the player's own
    // instance (spawn point selection stays scoped by the `ClientSpawn` hook).
    for (cn, team) in &playing {
        set_client_team(*cn, c"spectator");
        set_client_team(*cn, team_name(*team));
    }
    for cn in &members {
        reset_slot_stats(*cn);
    }
    clear_vote_display(slot);
    state::with_state(|s| {
        for sent in s.tffa.cs_scores_sent.iter_mut() {
            *sent = (i32::MIN, i32::MIN);
        }
    });
    on_set_cs_scores();
    // The restart zeroed the clock: point the stock timer at "now" again.
    push_time_to_instance(slot);
    eprintln!("----- proxy-rs: TFFA {slot} restarted (local)");
    instance_print(slot, &format!("^3{} restarted.^7", runtime_label(slot)));
}

#[cfg(test)]
mod tests {
    use super::*;
    // The moved core's constants live in `crate::instances`; tests still build
    // engine-shaped fixtures, so widen the SDK imports here where only tests
    // use them.
    #[allow(unused_imports)]
    use crate::hooks::engine_sv::{read_i32, read_usize, write_i32, write_usize};
    #[allow(unused_imports)]
    use crate::sdk::*;
    use crate::sdk::{CONTENTS_SOLID, ENTITYNUM_NONE, ENTITYNUM_WORLD};

    #[test]
    fn damage_blocked_unless_same_match() {
        assert!(!damage_blocked(1, 1));
        assert!(damage_blocked(1, 2));
        // Main vs created, and vice versa.
        assert!(damage_blocked(MAIN_MATCH, 1));
        assert!(damage_blocked(1, MAIN_MATCH));
        // Main fights itself.
        assert!(!damage_blocked(MAIN_MATCH, MAIN_MATCH));
    }

    /// The pristine end-of-match window voids damage for the match that reached
    /// its limit, on both ends of the hit, and only for that match: a hit
    /// against a door/world entity (no match on that end) is still void when
    /// the player's own match is ending, and other instances keep fighting.
    #[test]
    fn damage_is_void_inside_a_matches_end_delay() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[1].active = true;
        // Instance 1 reached its fraglimit and is serving the end delay.
        matches[1].end_queued_at = 5_000;
        // Inside instance 1: victim, attacker or both.
        assert!(damage_void_in(&matches, Some(1), Some(1)));
        assert!(damage_void_in(&matches, Some(1), None));
        assert!(damage_void_in(&matches, None, Some(1)));
        // Main keeps playing: neither end belongs to the ending instance.
        assert!(!damage_void_in(
            &matches,
            Some(MAIN_MATCH),
            Some(MAIN_MATCH)
        ));
        assert!(!damage_void_in(&matches, None, None));
        // An inactive or non-ending slot never voids anything.
        matches[1].active = false;
        assert!(!damage_void_in(&matches, Some(1), Some(1)));
        matches[1].active = true;
        matches[1].end_queued_at = 0;
        assert!(!damage_void_in(&matches, Some(1), Some(1)));
        // A match serving its own intermission is not playing either (D-033).
        matches[1].intermission_at = 5_000;
        assert!(damage_void_in(&matches, Some(1), Some(1)));
        assert!(damage_void_in(&matches, Some(1), None));
        assert!(!damage_void_in(&matches, Some(MAIN_MATCH), None));
        matches[1].active = false;
        assert!(!damage_void_in(&matches, Some(1), Some(1)));
    }

    #[test]
    fn entity_visible_only_same_match() {
        assert!(entity_visible(1, 1));
        assert!(!entity_visible(1, 2));
        assert!(!entity_visible(MAIN_MATCH, 1));
        assert!(entity_visible(MAIN_MATCH, MAIN_MATCH));
    }

    #[test]
    fn team_chat_stays_inside_the_senders_instance() {
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[1] = 1;
        table[2] = 1;
        table[3] = 2;
        // Same match: delivered (the pristine G_SayTo already handles the team).
        assert!(team_chat_visible_in(MAIN_MATCH, false, 0, &table));
        assert!(team_chat_visible_in(MAIN_MATCH, false, 4, &table));
        assert!(team_chat_visible_in(1, false, 1, &table));
        assert!(team_chat_visible_in(1, false, 2, &table));
        // Cross-match: dropped, in both directions.
        assert!(!team_chat_visible_in(MAIN_MATCH, false, 1, &table));
        assert!(!team_chat_visible_in(1, false, 0, &table));
        assert!(!team_chat_visible_in(1, false, 3, &table));
        assert!(!team_chat_visible_in(2, false, 2, &table));
        // No attributable sender (no scope) and broadcast recipients: left
        // alone, so an unscoped game-generated team chat keeps its old reach.
        assert!(team_chat_visible_in(SCOPE_NONE, false, 1, &table));
        assert!(team_chat_visible_in(1, false, -1, &table));
        assert!(team_chat_visible_in(1, false, MAX_CLIENTS as c_int, &table));
    }

    #[test]
    fn spectator_team_chat_crosses_matches() {
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[1] = 1;
        table[2] = 2;
        // A spectator's team chat is server-wide among spectators: the pristine
        // OnSameTeam already limits the recipients to `TEAM_SPECTATOR`, so the
        // match split must not cut a watcher off from another match's watchers.
        assert!(team_chat_visible_in(MAIN_MATCH, true, 1, &table));
        assert!(team_chat_visible_in(MAIN_MATCH, true, 2, &table));
        assert!(team_chat_visible_in(1, true, 0, &table));
        assert!(team_chat_visible_in(2, true, 0, &table));
        // The same recipients from a playing sender keep the split.
        assert!(!team_chat_visible_in(MAIN_MATCH, false, 1, &table));
        assert!(!team_chat_visible_in(1, false, 2, &table));
    }

    #[test]
    fn team_chat_commands_are_the_tchat_shapes_only() {
        assert!(is_team_chat(b"tchat \"^1Bob^7: hi\""));
        assert!(is_team_chat(b"ltchat \"Bob\" \"Yavin\" \"^4\" \"hi\""));
        // Global chat and unrelated commands are not team chat.
        assert!(!is_team_chat(b"chat \"^1Bob^7: hi\""));
        assert!(!is_team_chat(b"lchat \"Bob\" \"Yavin\" \"^4\" \"hi\""));
        assert!(!is_team_chat(b"print \"tchat hi\""));
        assert!(!is_team_chat(b"tchatty"));
        assert!(!is_team_chat(b""));
    }

    #[test]
    fn team_chat_recognition_accepts_non_utf8_chat_text() {
        // A latin-1 `é` (0xE9) is not valid UTF-8: the command must still be
        // recognised so the per-instance gate applies to it.
        assert!(is_team_chat(
            b"tchat \"\x19(alpha^7\x19)\x19: ^5CAF\xe9_ACCENT\""
        ));
        assert!(is_team_chat(
            b"ltchat \"alpha\" \"Tatooine\" \"^7\" \"caf\xe9\""
        ));
        // Only the command word matters, whatever the payload bytes are.
        assert!(is_team_chat(b"tchat \xff\xfe"));
        assert!(!is_team_chat(b"chat caf\xe9"));
        assert!(!is_team_chat(b"caf\xe9 tchat "));
    }

    #[test]
    fn sound_attribution_classifies_temp_events() {
        use SoundAttribution::*;
        assert_eq!(sound_attribution(crate::sdk::EV_GENERAL_SOUND), Stamped);
        assert_eq!(sound_attribution(crate::sdk::EV_PREDEFSOUND), Stamped);
        assert_eq!(sound_attribution(crate::sdk::EV_ENTITY_SOUND), Emitter);
        // Player respawn/teleport temp entities carry their player in
        // `s.clientNum`; they must not fall through to client 0.
        assert_eq!(
            sound_attribution(crate::sdk::EV_PLAYER_TELEPORT_IN),
            Emitter
        );
        assert_eq!(
            sound_attribution(crate::sdk::EV_PLAYER_TELEPORT_OUT),
            Emitter
        );
        assert_eq!(sound_attribution(crate::sdk::EV_GLOBAL_SOUND), Broadcast);
        assert_eq!(
            sound_attribution(crate::sdk::EV_GLOBAL_TEAM_SOUND),
            Broadcast
        );
        assert_eq!(sound_attribution(crate::sdk::EV_MUTE_SOUND), Broadcast);
        // Non-sound events keep the generic owner attribution.
        assert_eq!(sound_attribution(crate::sdk::EV_SABER_BLOCK), None);
        assert_eq!(sound_attribution(crate::sdk::EV_SABER_CLASHFLARE), None);
        assert_eq!(sound_attribution(crate::sdk::EV_OBITUARY), None);
        assert_eq!(sound_attribution(0), None);
    }

    #[test]
    fn sound_visible_world_and_same_match_only() {
        // Map/world sounds stay audible for every match.
        assert!(sound_visible(1, SOURCE_WORLD));
        assert!(sound_visible(MAIN_MATCH, SOURCE_WORLD));
        // Attributed sounds follow the source's match.
        assert!(sound_visible(1, 1));
        assert!(!sound_visible(1, 2));
        assert!(!sound_visible(MAIN_MATCH, 1));
        assert!(sound_visible(MAIN_MATCH, MAIN_MATCH));
    }

    #[test]
    fn event_owners_classifies_temp_events() {
        use EventOwners::*;
        // Reported bug: the shield shell names only `s.otherEntityNum`.
        assert_eq!(event_owners(crate::sdk::EV_SHIELD_HIT), Victim);
        // Both fields set by the creator.
        assert_eq!(event_owners(crate::sdk::EV_OBITUARY), VictimAndAttacker);
        assert_eq!(event_owners(crate::sdk::EV_SABER_HIT), VictimAndAttacker);
        assert_eq!(event_owners(crate::sdk::EV_GLOBAL_DUEL), VictimAndAttacker);
        // `s.owner`-tagged events.
        assert_eq!(event_owners(crate::sdk::EV_FORCE_DRAINED), SOwner);
        assert_eq!(event_owners(crate::sdk::EV_LOCALTIMER), SOwner);
        assert_eq!(event_owners(crate::sdk::EV_DEBRIS), SOwner);
        assert_eq!(event_owners(crate::sdk::EV_CONC_ALT_IMPACT), SOwner);
        assert_eq!(event_owners(crate::sdk::EV_VEH_FIRE), SOwner);
        assert_eq!(event_owners(crate::sdk::EV_SIEGESPEC), SOwner);
        // Set only on some creator paths: a zero is "no owner".
        assert_eq!(
            event_owners(crate::sdk::EV_DISRUPTOR_SNIPER_SHOT),
            OptionalVictim
        );
        assert_eq!(event_owners(crate::sdk::EV_SABER_BLOCK), OptionalAttacker);
        // Owner-less effects and broadcasts.
        for event in [
            crate::sdk::EV_SABER_CLASHFLARE,
            crate::sdk::EV_GLASS_SHATTER,
            crate::sdk::EV_MISSILE_MISS,
            crate::sdk::EV_DISRUPTOR_HIT,
            0,
        ] {
            assert_eq!(event_owners(event), World, "event {event}");
        }
    }

    #[test]
    fn ent_num_of_accepts_only_gentity_slots() {
        let base = 0x1000usize;
        let size = crate::sdk::SIZEOF_GENTITY;
        assert_eq!(ent_num_of(0, base), None);
        assert_eq!(ent_num_of(base, base), Some(0));
        assert_eq!(ent_num_of(base, base + size), Some(1));
        // One past the array, and an unaligned pointer, are not slots.
        assert_eq!(ent_num_of(base, base + MAX_GENTITIES * size), None);
        assert_eq!(ent_num_of(base, base + 1), None);
    }

    #[test]
    fn fraglimit_hit_shared_value() {
        assert!(fraglimit_hit(10, 3, 10));
        assert!(fraglimit_hit(3, 10, 10));
        assert!(!fraglimit_hit(9, 9, 10));
        assert!(!fraglimit_hit(10, 10, 0));
    }

    /// D-035: with parallel TFFA on, a new match must not inherit the server's
    /// `fraglimit`/`timelimit` (a map-rotation `timelimit 1` would otherwise
    /// end every instance a minute in). With the feature off the old
    /// inheritance (D-032) is unchanged.
    #[test]
    fn parallel_tffa_does_not_inherit_the_server_limits() {
        assert_eq!(inherited_limits(30, 15, true), (0, 0));
        assert_eq!(inherited_limits(1, 1, true), (0, 0));
        assert_eq!(inherited_limits(30, 15, false), (30, 15));
        // Negative values (a malformed cvar) clamp to "no limit".
        assert_eq!(inherited_limits(-1, -2, false), (0, 0));
    }

    /// D-035: the server `timelimit` must never end the map (and so restart
    /// every instance) while parallel TFFA is on. Matches still use their own
    /// clock (`clock_expired`); this rule only covers the shared ceiling.
    #[test]
    fn parallel_tffa_ignores_the_global_timelimit_ceiling() {
        // A `timelimit 1` server one minute into the map: the pristine rule
        // would end the map when the globals apply.
        assert!(global_timelimit_expired(1, 60_000, 0, false, true));
        assert!(!global_timelimit_expired(1, 60_000, 0, false, false));
        // Already-expired and just-before-expired boundaries are unchanged.
        assert!(!global_timelimit_expired(1, 59_999, 0, false, true));
        assert!(!global_timelimit_expired(1, 59_999, 0, false, false));
        // No limit / warmup never expire, with or without the global rule.
        assert!(!global_timelimit_expired(0, 600_000, 0, false, true));
        assert!(!global_timelimit_expired(1, 60_000, 0, true, true));
        assert!(!global_timelimit_expired(1, 60_000, 0, true, false));
    }

    /// D-032: a match's own clock only starts with play (never on creation)
    /// and is measured against `level.time` in milliseconds.
    #[test]
    fn a_match_clock_starts_with_play_and_expires_after_its_minutes() {
        // Never played: no started clock, so no expiry however old the map is.
        assert_eq!(start_clock(0, false, 900_000), 0);
        assert!(!clock_expired(0, 900_000, 15));
        // First playing frame starts it, clamped away from 0.
        assert_eq!(start_clock(0, true, 0), 1);
        assert_eq!(start_clock(0, true, 900_000), 900_000);
        // Once started it never restarts (an empty match that stays active,
        // e.g. main between games, keeps its clock).
        assert_eq!(start_clock(900_000, false, 1_800_000), 900_000);
        // No per-match clock: never expires.
        assert!(!clock_expired(900_000, 9_000_000, 0));
        // One minute, exactly and one ms short.
        assert!(clock_expired(100_000, 160_000, 1));
        assert!(!clock_expired(100_000, 159_999, 1));
        // A rewound clock must not panic or read as expired (wrapping_sub).
        assert!(!clock_expired(900_000, 10, 15));
    }

    /// D-032: `rcon` claims exactly the three per-instance commands; `map` and
    /// the other console commands keep their global path.
    #[test]
    fn rcon_claims_only_the_instance_commands() {
        assert_eq!(parse_rcon(b"fraglimit"), Some(RconAction::FragLimit));
        assert_eq!(parse_rcon(b"FRAGLIMIT"), Some(RconAction::FragLimit));
        assert_eq!(parse_rcon(b"timelimit"), Some(RconAction::TimeLimit));
        assert_eq!(parse_rcon(b"map_restart"), Some(RconAction::Restart));
        assert_eq!(parse_rcon(b"map"), None);
        assert_eq!(parse_rcon(b"nextmap"), None);
        assert_eq!(parse_rcon(b""), None);
    }

    /// D-032: a limit argument is a plain non-negative integer; 0 means "no
    /// limit", anything outside `0..=9999` is refused rather than clamped.
    #[test]
    fn limit_arguments_are_optional_and_bounded() {
        assert_eq!(parse_limit_arg(None), Ok(None));
        assert_eq!(parse_limit_arg(Some(b"15")), Ok(Some(15)));
        assert_eq!(parse_limit_arg(Some(b" 0 ")), Ok(Some(0)));
        assert_eq!(parse_limit_arg(Some(b"-1")), Err(()));
        assert_eq!(parse_limit_arg(Some(b"10000")), Err(()));
        assert_eq!(parse_limit_arg(Some(b"abc")), Err(()));
        assert_eq!(parse_limit_arg(Some(b"")), Err(()));
    }

    /// D-032: the per-instance vote uses the stock majority rule over only the
    /// match's playing clients, and the 30 s window.
    #[test]
    fn vote_outcomes_mirror_the_stock_majority() {
        // 2 players: both must agree (yes > 2/2, no >= 2/2).
        assert_eq!(vote_outcome(1, 0, 2, 0), VoteOutcome::Waiting);
        assert_eq!(vote_outcome(2, 0, 2, 0), VoteOutcome::Pass);
        // 3 players: 2 yes pass; one no already reaches 3/2 == 1 (stock).
        assert_eq!(vote_outcome(1, 1, 3, 0), VoteOutcome::Fail);
        assert_eq!(vote_outcome(2, 1, 3, 0), VoteOutcome::Pass);
        assert_eq!(vote_outcome(1, 0, 3, 0), VoteOutcome::Waiting);
        // 2 players, one no: half voted no.
        assert_eq!(vote_outcome(1, 1, 2, 0), VoteOutcome::Fail);
        assert_eq!(vote_outcome(0, 1, 1, 0), VoteOutcome::Fail);
        // Nobody playing: never passes, fails at the window.
        assert_eq!(vote_outcome(1, 0, 0, 0), VoteOutcome::Waiting);
        assert_eq!(vote_outcome(1, 0, 0, VOTE_TIME_MS), VoteOutcome::Fail);
        // The time check wins over a majority reached at the same instant,
        // exactly like the pristine `CheckVote` order.
        assert_eq!(vote_outcome(5, 0, 5, VOTE_TIME_MS), VoteOutcome::Fail);
    }

    #[test]
    fn vote_display_uses_the_stock_box_string() {
        assert_eq!(vote_display(VOTE_KIND_FRAGLIMIT, 30), "fraglimit 30");
        assert_eq!(vote_display(VOTE_KIND_TIMELIMIT, 0), "timelimit 0");
        // cgame localizes this prefix.
        assert_eq!(vote_display(VOTE_KIND_RESTART, 0), "map_restart");
    }

    /// D-033: the ready press is the stock attack/use **edge**, not a held key.
    #[test]
    fn intermission_ready_is_an_attack_or_use_press() {
        assert!(intermission_ready_press(0, BUTTON_ATTACK));
        assert!(intermission_ready_press(BUTTON_ATTACK, BUTTON_USE_HOLDABLE));
        // Held keys are not a new press.
        assert!(!intermission_ready_press(BUTTON_ATTACK, BUTTON_ATTACK));
        assert!(!intermission_ready_press(
            BUTTON_USE_HOLDABLE,
            BUTTON_USE_HOLDABLE
        ));
        // Release, then press again.
        assert!(!intermission_ready_press(BUTTON_ATTACK, 0));
        assert!(intermission_ready_press(
            0,
            BUTTON_ATTACK | BUTTON_USE_HOLDABLE
        ));
        // Alt attack (2) is not one of the stock ready buttons.
        assert!(!intermission_ready_press(0, 2));
    }

    /// D-033: the stock exit rule narrowed to the match (5 s minimum, all
    /// ready, or 10 s after the first ready; a bot-only match exits at 5 s).
    #[test]
    fn intermission_exit_rule_mirrors_the_stock() {
        let start = 10_000;
        // Never before five seconds.
        assert!(!intermission_should_exit(start, 0, 4, 0, 4, start + 4_999));
        // At five seconds with everyone ready: exit.
        assert!(intermission_should_exit(start, 0, 4, 0, 4, start + 5_000));
        // One ready and one not: wait, then the 10 s window.
        assert!(!intermission_should_exit(start, 0, 1, 1, 2, start + 5_000));
        assert!(!intermission_should_exit(
            start,
            start + 6_000,
            1,
            1,
            2,
            start + 15_999
        ));
        assert!(intermission_should_exit(
            start,
            start + 6_000,
            1,
            1,
            2,
            start + 16_000
        ));
        // Nobody ready: wait (the caller clears the ready timer).
        assert!(!intermission_should_exit(start, 0, 0, 2, 2, start + 60_000));
        // No human viewers (bot-only): exit at the minimum.
        assert!(!intermission_should_exit(start, 0, 0, 0, 0, start + 4_999));
        assert!(intermission_should_exit(start, 0, 0, 0, 0, start + 5_000));
        // Not in an intermission at all.
        assert!(!intermission_should_exit(0, 0, 4, 0, 4, 900_000));
    }

    /// D-032: the stock timer is `cg.time - cgs.levelStartTime`; a match that
    /// has not played starts at "now" (0 elapsed), a running one at its own
    /// first-play time.
    #[test]
    fn the_client_timer_base_is_the_matches_own_start() {
        assert_eq!(client_time_base(0, 12_345), 12_345);
        assert_eq!(client_time_base(0, 0), 1);
        assert_eq!(client_time_base(40_000, 900_000), 40_000);
    }

    /// D-005.6: a rule change tells the match what its limits became; `0`
    /// reads as "unlimited" like the in-match rcon reply.
    #[test]
    fn rule_change_message_names_the_new_limits() {
        assert_eq!(
            rule_change_message("TFFA 1", Some(2), 9, 90),
            "^3TFFA 1: size rules updated (2 vs 2) - timelimit 9, fraglimit 90.^7"
        );
        assert_eq!(
            rule_change_message("TFFA 0", None, 0, 0),
            "^3TFFA 0: size rules cleared - timelimit unlimited, fraglimit unlimited.^7"
        );
        // A rule may set only one field; the other keeps its current value.
        assert_eq!(
            rule_change_message("TFFA 2", Some(3), 0, 40),
            "^3TFFA 2: size rules updated (3 vs 3) - timelimit unlimited, fraglimit 40.^7"
        );
    }

    /// D-032: the per-viewer `CS_SERVERINFO` changes only the two limits the
    /// stock `CG_ParseServerinfo` reads for the timer/frag warnings.
    #[test]
    fn the_per_view_serverinfo_carries_the_matches_limits() {
        let global = b"\\sv_hostname\\My Server\\mapname\\mp/duel1\\timelimit\\20\\fraglimit\\30\\g_gametype\\3";
        let info = match_serverinfo(global, 15, 50);
        assert_eq!(info_value_bytes(&info, b"timelimit"), Some(&b"15"[..]));
        assert_eq!(info_value_bytes(&info, b"fraglimit"), Some(&b"50"[..]));
        assert_eq!(info_value_bytes(&info, b"mapname"), Some(&b"mp/duel1"[..]));
        assert_eq!(
            info_value_bytes(&info, b"sv_hostname"),
            Some(&b"My Server"[..])
        );
        assert_eq!(info_value_bytes(&info, b"g_gametype"), Some(&b"3"[..]));
        // Missing keys are appended, 0 stays a real value (unlimited).
        let bare = b"\\mapname\\mp/ctf1";
        let info = match_serverinfo(bare, 0, 0);
        assert_eq!(info_value_bytes(&info, b"timelimit"), Some(&b"0"[..]));
        assert_eq!(info_value_bytes(&info, b"fraglimit"), Some(&b"0"[..]));
        assert_eq!(info_value_bytes(&info, b"mapname"), Some(&b"mp/ctf1"[..]));
    }

    /// Reported bug: the last kill of a TFFA instance moved its players to
    /// spectator in the same frame, so the game "stopped immediately". A match
    /// now serves the pristine `INTERMISSION_DELAY_TIME` window first: for one
    /// second it keeps playing, with damage void (`match_ending`), and only
    /// then is it announced and ended.
    #[test]
    fn a_finished_match_serves_the_pristine_end_delay() {
        // The shipped `CheckExitRules` compares against 0x3e8 (`0x88b8c`).
        assert_eq!(END_DELAY_MS, 1000);
        let mut m = state::TffaMatch {
            active: true,
            red: 5,
            blue: 4,
            end_queued_at: 0,
            ..Default::default()
        };
        // The frame the limit is reached only queues the end: play continues.
        assert_eq!(queued_finish(&mut m, Some("fraglimit"), 10_000), None);
        assert_eq!(m.end_queued_at, 10_000);
        assert!(m.ending());
        // Inside the delay nothing is applied yet.
        assert_eq!(queued_finish(&mut m, Some("fraglimit"), 10_999), None);
        assert!(m.ending());
        // Exactly one second later the match is due for its announcement and
        // spectator move.
        assert_eq!(
            queued_finish(&mut m, Some("fraglimit"), 11_000),
            Some("fraglimit")
        );
        // A raised fraglimit inside the window cancels the pending end (and
        // gives damage back).
        let mut m = state::TffaMatch {
            active: true,
            red: 5,
            blue: 4,
            end_queued_at: 0,
            ..Default::default()
        };
        assert_eq!(queued_finish(&mut m, Some("fraglimit"), 10_000), None);
        assert_eq!(queued_finish(&mut m, None, 10_500), None);
        assert!(!m.ending());
        assert_eq!(m.end_queued_at, 0);
        // A tied match at the timelimit never queues an end.
        let mut m = state::TffaMatch {
            active: true,
            red: 3,
            blue: 3,
            end_queued_at: 0,
            ..Default::default()
        };
        assert_eq!(queued_finish(&mut m, None, 10_000), None);
        assert!(!m.ending());
        assert!(!any_match_ending(core::slice::from_ref(&m)));
    }

    /// A match that already reached its limit is ending, not surviving: it
    /// must not become the new main when the current one ends.
    #[test]
    fn an_ending_match_is_not_promoted_into_main() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[1].active = true;
        matches[1].red = 2;
        matches[1].blue = 1;
        matches[1].end_queued_at = 5_000;
        matches[2].active = true;
        matches[2].red = 4;
        matches[2].blue = 3;
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        let mut connected = [false; MAX_CLIENTS];
        table[0] = 1;
        connected[0] = true;
        table[1] = 2;
        connected[1] = true;
        // The lower id is ending: the surviving game is instance 2.
        let (id, red, blue, members) =
            promotion_candidate(&matches, &table, &connected, 8).expect("instance 2 survives");
        assert_eq!((id, red, blue), (2, 4, 3));
        assert_eq!(members, vec![1]);
        // Promotion clears both slots' pending ends so the new main's damage
        // is not void.
        promote_into_main(&mut matches, &mut table, id, red, blue, &members);
        assert!(!matches[MAIN_MATCH as usize].ending());
        assert!(!matches[2].ending());
        assert_eq!(table[1], MAIN_MATCH);
    }

    /// The requested timelimit rule: at the shared limit an untied match ends,
    /// a tied one continues (per-match sudden death) until a frag separates
    /// the teams. The fraglimit keeps its own semantics (a 15-15 at fraglimit
    /// 15 ends).
    #[test]
    fn timelimit_ends_untied_matches_only() {
        // Before the limit: nothing ends on time.
        assert_eq!(match_finish_reason(15, 13, 0, false), None);
        assert_eq!(match_finish_reason(15, 15, 0, false), None);
        // At the limit: untied ends, tied continues.
        assert_eq!(match_finish_reason(15, 13, 0, true), Some("timelimit"));
        assert_eq!(match_finish_reason(13, 15, 0, true), Some("timelimit"));
        assert_eq!(match_finish_reason(15, 15, 0, true), None);
        assert_eq!(match_finish_reason(0, 0, 0, true), None);
        // Shared fraglimit still ends on its own, including a tied 15-15.
        assert_eq!(match_finish_reason(15, 13, 15, false), Some("fraglimit"));
        assert_eq!(match_finish_reason(15, 15, 15, false), Some("fraglimit"));
        // A fraglimit hit is reported as such even at the limit.
        assert_eq!(match_finish_reason(15, 13, 15, true), Some("fraglimit"));
    }

    /// The requested end-of-timelimit flow: main is not tied and closes, the
    /// tied instance survives (promoted into the main slot), its game keeps
    /// waiting for a winner, and no fresh instance may be opened while the map
    /// is winding down.
    #[test]
    fn timelimit_main_ends_and_tied_instance_continues() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[MAIN_MATCH as usize].red = 5;
        matches[MAIN_MATCH as usize].blue = 3;
        matches[1].active = true;
        matches[1].red = 7;
        matches[1].blue = 7;

        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        let mut connected = [false; MAX_CLIENTS];
        let mut playing = [false; MAX_CLIENTS];
        // Main: clients 0 and 1. Instance 1: clients 2 and 3.
        for c in [0usize, 1] {
            connected[c] = true;
            playing[c] = true;
        }
        for c in [2usize, 3] {
            connected[c] = true;
            playing[c] = true;
            table[c] = 1;
        }

        // At the timelimit main (5-3) closes; instance 1 (7-7) continues.
        assert_eq!(match_finish_reason(5, 3, 0, true), Some("timelimit"));
        assert_eq!(match_finish_reason(7, 7, 0, true), None);

        // Closing main sends its players to spectator
        // (`move_match_to_spectator`), so they no longer count as playing.
        playing[0] = false;
        playing[1] = false;
        assert!(has_continuing_match(&matches, &table, &playing));

        // Main's closure promotes the lowest-id tied instance with members.
        let (id, red, blue, members) =
            promotion_candidate(&matches, &table, &connected, 8).expect("instance 1 survives");
        assert_eq!((id, red, blue), (1, 7, 7));
        assert_eq!(members, vec![2, 3]);
        promote_into_main(&mut matches, &mut table, id, red, blue, &members);

        // The surviving game now lives in the main slot; the old id is empty.
        assert!(matches[MAIN_MATCH as usize].active);
        assert_eq!(
            (
                matches[MAIN_MATCH as usize].red,
                matches[MAIN_MATCH as usize].blue
            ),
            (7, 7)
        );
        assert!(!matches[1].active);
        assert_eq!((matches[1].red, matches[1].blue), (0, 0));
        // Both old-main spectators and the surviving players share the main
        // context; only instance 1's players are still playing.
        assert_eq!(table[0], MAIN_MATCH);
        assert_eq!(table[1], MAIN_MATCH);
        assert_eq!(table[2], MAIN_MATCH);
        assert_eq!(table[3], MAIN_MATCH);
        assert!(!playing[0] && !playing[1]);
        assert!(playing[2] && playing[3]);

        // The map waits for the tied match: no intermission while it can still
        // untie.
        assert!(has_continuing_match(&matches, &table, &playing));

        // No new TFFA instance may be created after the timelimit expired;
        // before it (or with `timelimit 0`) creation stays available.
        assert!(!create_allowed(true));
        assert!(create_allowed(false));
    }

    /// The map keeps running only while a tied match still has someone who can
    /// change the score; a tied match left with spectators only cannot untie.
    #[test]
    fn only_a_tied_match_with_players_continues() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[MAIN_MATCH as usize].red = 5;
        matches[MAIN_MATCH as usize].blue = 5;
        matches[2].active = true;
        matches[2].red = 7;
        matches[2].blue = 7;
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        let mut playing = [false; MAX_CLIENTS];
        // One player in main, one in instance 2.
        table[0] = MAIN_MATCH;
        playing[0] = true;
        table[1] = 2;
        playing[1] = true;
        assert!(has_continuing_match(&matches, &table, &playing));

        // Tied main with no playing members, tied instance with playing ones:
        // the instance keeps the map alive.
        playing[0] = false;
        assert!(has_continuing_match(&matches, &table, &playing));
        // Last tied player becomes a spectator: everything is over.
        playing[1] = false;
        assert!(!has_continuing_match(&matches, &table, &playing));

        // An untied match does not continue even with players.
        matches[MAIN_MATCH as usize].blue = 4;
        playing[0] = true;
        matches[2].active = false;
        assert!(!has_continuing_match(&matches, &table, &playing));

        // A tied but inactive match does not continue.
        matches[MAIN_MATCH as usize].blue = 5;
        matches[MAIN_MATCH as usize].active = false;
        assert!(!has_continuing_match(&matches, &table, &playing));
    }

    /// The requested timelimit end (operator report: instance players were sent
    /// to spectator/main and lost their final scoreboard): when no game is tied,
    /// the **map** ends as a whole and nobody is moved out, so each viewer's
    /// intermission board stays their own instance's.
    #[test]
    fn timelimit_with_nothing_tied_ends_the_map_with_every_match_intact() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[MAIN_MATCH as usize].red = 5;
        matches[MAIN_MATCH as usize].blue = 3;
        matches[1].active = true;
        matches[1].red = 7;
        matches[1].blue = 2;
        // A tied instance nobody plays in cannot untie, so it does not keep the
        // map alive.
        matches[2].active = true;
        matches[2].red = 4;
        matches[2].blue = 4;

        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        let mut playing = [false; MAX_CLIENTS];
        for c in [0usize, 1] {
            playing[c] = true;
        }
        for c in [2usize, 3] {
            table[c] = 1;
            playing[c] = true;
        }
        for c in [4usize, 5] {
            table[c] = 2; // spectators of the tied match
        }

        // Every game is decided: the map is over, not the matches one by one.
        assert!(map_ends_at_timelimit(true, &matches, &table, &playing));
        // Before the limit nothing ends on time.
        assert!(!map_ends_at_timelimit(false, &matches, &table, &playing));
        // No slot was deactivated or reset, so the intermission capture keeps
        // each viewer's own match (instance 1's player reads its 7-2 board,
        // main's its 5-3) instead of main's.
        assert!(matches[1].active && matches[MAIN_MATCH as usize].active);
        assert_eq!(pick_board_match(MAIN_MATCH, 1, matches[1].active, true), 1);
        assert_eq!(pick_board_match(1, 1, matches[1].active, true), 1);
        assert_eq!(
            pick_board_match(
                MAIN_MATCH,
                MAIN_MATCH,
                matches[MAIN_MATCH as usize].active,
                true
            ),
            MAIN_MATCH
        );

        // A tied game with a playing member keeps the map waiting: the
        // per-match path still applies (untied instances return to main as
        // spectators).
        playing[4] = true;
        assert!(!map_ends_at_timelimit(true, &matches, &table, &playing));
    }

    /// The map-end intermission waits for every end-of-match window that is
    /// already running (the pristine damage-void second), then ends once.
    #[test]
    fn the_map_end_waits_for_an_end_of_match_window() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[MAIN_MATCH as usize].end_queued_at = 10_000;
        // Just queued: still serving its window.
        assert!(any_match_waiting(&matches, 10_000));
        assert!(any_match_waiting(&matches, 10_999));
        // Window served: the map may end.
        assert!(!any_match_waiting(&matches, 11_000));
        // A rewound clock must wait, not skip the window.
        assert!(any_match_waiting(&matches, 9_000));
        // An inactive slot's stale stamp is not a window.
        matches[MAIN_MATCH as usize].active = false;
        assert!(!any_match_waiting(&matches, 10_500));
    }

    /// Per-instance world entities (D-006 extension): a fabricated
    /// `g_entities` array in the state `G_InitGame`'s `memset` leaves it.
    struct World {
        mem: Vec<u8>,
    }

    impl World {
        fn new() -> Self {
            Self {
                mem: vec![0u8; MAX_GENTITIES * SIZEOF_GENTITY],
            }
        }

        fn base(&self) -> usize {
            self.mem.as_ptr() as usize
        }

        fn put_i32(&mut self, ent: usize, off: usize, v: i32) {
            let at = ent * SIZEOF_GENTITY + off;
            self.mem[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }

        fn put_ptr(&mut self, ent: usize, off: usize, v: usize) {
            let at = ent * SIZEOF_GENTITY + off;
            self.mem[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }

        /// A live entity with the given `eType` and no other field set (an
        /// inert prop such as `misc_model_static`).
        fn spawn(&mut self, ent: usize, etype: i32) {
            self.put_i32(ent, OFFSET_GENTITY_INUSE, 1);
            self.put_i32(ent, OFFSET_GENTITY_S_ETYPE, etype);
        }
    }

    #[test]
    fn world_entity_visible_only_when_shared_or_same_instance() {
        assert!(world_entity_visible(0, ENTITY_SHARED));
        assert!(world_entity_visible(3, ENTITY_SHARED));
        assert!(world_entity_visible(0, 0));
        assert!(world_entity_visible(2, 2));
        assert!(!world_entity_visible(0, 2));
        assert!(!world_entity_visible(2, 0));
    }

    /// The decided structural predicate: triggers, movers, anything with a
    /// callback or a name, and team members are interactive; a plain
    /// key-less spawn point / static model / light is not.
    #[test]
    fn interactive_predicate_matches_the_decided_rule() {
        let mut w = World::new();
        // Inert: spawned, no keys, no callbacks.
        w.spawn(48, crate::sdk::ET_GENERAL);
        assert!(!is_interactive_entity(w.base(), 48));

        // `r.contents & CONTENTS_TRIGGER` (a `trigger_multiple` brush).
        w.put_i32(48, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        assert!(is_interactive_entity(w.base(), 48));

        // `s.eType == ET_MOVER` alone (a door/plat/elevator).
        w.spawn(49, ET_MOVER);
        assert!(is_interactive_entity(w.base(), 49));

        // A callback (`touch` here; any of the five suffices).
        w.spawn(50, crate::sdk::ET_GENERAL);
        w.put_ptr(50, OFFSET_GENTITY_TOUCH, 0x0800_0000);
        assert!(is_interactive_entity(w.base(), 50));

        // A name a target can resolve (`targetname`).
        w.spawn(51, crate::sdk::ET_GENERAL);
        w.put_ptr(51, OFFSET_GENTITY_TARGETNAME, 0x0800_1000);
        assert!(is_interactive_entity(w.base(), 51));

        // A team-chain member (`teammaster`).
        w.spawn(52, crate::sdk::ET_GENERAL);
        w.put_ptr(52, OFFSET_GENTITY_TEAMMASTER, 0x0800_2000);
        assert!(is_interactive_entity(w.base(), 52));

        // Out-of-range slots and a null array are never interactive.
        assert!(!is_interactive_entity(w.base(), -1));
        assert!(!is_interactive_entity(w.base(), MAX_GENTITIES as c_int));
        assert!(!is_interactive_entity(0, 48));
    }

    /// The clone cost counts live interactive entities only: freed slots and
    /// the engine's player range never contribute.
    #[test]
    fn interactive_sources_ignore_free_and_player_slots() {
        let mut w = World::new();
        // Player range (below MAX_CLIENTS) is never scanned even when it looks
        // interactive.
        w.spawn(0, ET_MOVER);
        w.put_i32(0, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        // Two live interactive entities and one inert prop above MAX_CLIENTS.
        w.spawn(48, ET_MOVER);
        w.spawn(49, crate::sdk::ET_GENERAL);
        w.put_i32(49, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        w.spawn(50, crate::sdk::ET_GENERAL);
        // A freed slot that still carries interactive-looking fields.
        w.put_ptr(51, OFFSET_GENTITY_TARGETNAME, 0x0800_3000);
        assert_eq!(interactive_sources(w.base()), vec![48, 49]);
        assert!(interactive_sources(0).is_empty());
    }

    /// An NPC/actor cannot be duplicated (its Ghoul2 model and `client` are
    /// shared): a map holding one takes no instance at all, while an ordinary
    /// door/trigger can.
    #[test]
    fn duplicable_entities_exclude_npc_actors() {
        let mut w = World::new();
        let npc = crate::sdk::ET_NPC;
        // A plain mover, an item (CONTENTS_TRIGGER), and a trigger brush.
        w.spawn(48, ET_MOVER);
        assert!(is_duplicable_entity(w.base(), 48));
        w.spawn(49, crate::sdk::ET_GENERAL);
        w.put_i32(49, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        assert!(is_duplicable_entity(w.base(), 49));
        // An NPC tells on itself by its eType...
        w.spawn(50, npc);
        assert!(!is_duplicable_entity(w.base(), 50));
        // ... and so does any entity with a Ghoul2 model or a dynamic client.
        w.spawn(51, ET_MOVER);
        w.put_ptr(51, OFFSET_GENTITY_GHOUL2, 0x0900_0000);
        assert!(!is_duplicable_entity(w.base(), 51));
        w.spawn(52, ET_MOVER);
        w.put_ptr(52, OFFSET_GENTITY_CLIENT, 0x0900_1000);
        assert!(!is_duplicable_entity(w.base(), 52));
    }

    /// The collision gate (S5): a trace by one instance's player ignores every
    /// other instance's world entities — main's originals included — while the
    /// requester's own copies and untagged shared props stay solid. Entities
    /// whose contents do not intersect the trace's `contentmask` are left
    /// alone, exactly as the engine skips them.
    #[test]
    fn trace_flips_cover_foreign_instances_only() {
        let mut w = World::new();
        let mut t = crate::state::TffaState::default();
        // Client 0 plays match 1 (the requester), client 1 plays match 2.
        w.spawn(0, 1);
        w.put_ptr(0, OFFSET_GENTITY_CLIENT, 0x0800_0000);
        w.put_i32(0, OFFSET_GENTITY_R_CONTENTS, CONTENTS_SOLID);
        w.spawn(1, 1);
        w.put_ptr(1, OFFSET_GENTITY_CLIENT, 0x0800_0100);
        w.put_i32(1, OFFSET_GENTITY_R_CONTENTS, CONTENTS_SOLID);
        t.client_match[0] = 1;
        t.client_match[1] = 2;

        // Main's original door (tag 0), the requester's own door (tag 1), a
        // foreign door (tag 2), and an untagged solid prop.
        for (slot, tag, contents) in [
            (48usize, MAIN_MATCH, CONTENTS_SOLID),
            (49, 1, CONTENTS_SOLID),
            (50, 2, CONTENTS_SOLID),
            (51, ENTITY_SHARED, CONTENTS_SOLID),
        ] {
            w.spawn(slot, ET_MOVER);
            w.put_i32(slot, OFFSET_GENTITY_R_CONTENTS, contents);
            t.entity_instance[slot] = tag;
        }
        // A foreign instance's trigger brush: invisible to a solid mask.
        w.spawn(52, crate::sdk::ET_GENERAL);
        w.put_i32(52, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        t.entity_instance[52] = 2;

        let mut out = Vec::new();
        let n = flip_list(&t, w.base(), 0, CONTENTS_SOLID, &mut out);
        assert_eq!(n, 3, "foreign player, main's door, foreign door");
        let mut flipped: Vec<usize> = out.iter().map(|(addr, _)| *addr).collect();
        flipped.sort_unstable();
        let mut want = vec![
            w.base() + SIZEOF_GENTITY + OFFSET_GENTITY_R_CONTENTS,
            w.base() + 48 * SIZEOF_GENTITY + OFFSET_GENTITY_R_CONTENTS,
            w.base() + 50 * SIZEOF_GENTITY + OFFSET_GENTITY_R_CONTENTS,
        ];
        want.sort_unstable();
        assert_eq!(flipped, want);
        // Saved values are the live contents, so the restore is exact.
        for (_, saved) in &out {
            assert_eq!(*saved, CONTENTS_SOLID);
        }

        // A trigger-mask trace (what `G_TouchTriggers` uses) picks the foreign
        // trigger instead: the doors carry no `CONTENTS_TRIGGER` bit.
        let n = flip_list(&t, w.base(), 0, CONTENTS_TRIGGER, &mut out);
        assert_eq!(n, 1);
        assert_eq!(
            out[0],
            (
                w.base() + 52 * SIZEOF_GENTITY + OFFSET_GENTITY_R_CONTENTS,
                CONTENTS_TRIGGER
            )
        );
    }

    /// A trace nobody owns (`ENTITYNUM_WORLD`/`ENTITYNUM_NONE`, out of range,
    /// or a freed requester slot whose zeroed `r.ownerNum` would read as client
    /// 0) filters nothing — the world stays solid for it, as before this
    /// feature. A live owned entity still resolves through `r.ownerNum`.
    #[test]
    fn trace_flips_ignore_world_and_freed_requesters() {
        let mut w = World::new();
        let mut t = crate::state::TffaState::default();
        w.spawn(0, 1);
        w.put_ptr(0, OFFSET_GENTITY_CLIENT, 0x0800_0000);
        t.client_match[0] = 1;
        // A foreign door that would be flipped if the requester resolved.
        w.spawn(50, ET_MOVER);
        w.put_i32(50, OFFSET_GENTITY_R_CONTENTS, CONTENTS_SOLID);
        t.entity_instance[50] = 2;

        let mut out = Vec::new();
        // A freed ordinary slot: `inuse == 0` and `r.ownerNum == 0`.
        w.put_i32(70, OFFSET_GENTITY_INUSE, 0);
        // A live missile of client 0's match.
        w.spawn(80, 1);
        w.put_i32(80, OFFSET_GENTITY_R_OWNER, 0);
        for pass in [ENTITYNUM_WORLD, ENTITYNUM_NONE, -1, 1024, 70] {
            assert_eq!(
                flip_list(&t, w.base(), pass, CONTENTS_SOLID, &mut out),
                0,
                "passEntityNum {pass}"
            );
        }
        // The live missile resolves to its owner's match, so main's door (tag
        // 0, another instance) is flipped for its trace.
        assert_eq!(flip_list(&t, w.base(), 80, CONTENTS_SOLID, &mut out), 1);
        assert_eq!(
            out[0],
            (
                w.base() + 50 * SIZEOF_GENTITY + OFFSET_GENTITY_R_CONTENTS,
                CONTENTS_SOLID
            )
        );
    }

    /// The touch gate (S6) resolves its requester from the calling entity: only a
    /// live client slot has one (pristine `G_TouchTriggers` returns immediately
    /// for anything else, `g_active.c:524-531`), and it is that player's own
    /// match — the instance their body is in.
    #[test]
    fn touch_requester_resolves_only_live_client_slots() {
        let mut w = World::new();
        let mut t = crate::state::TffaState::default();
        let base = w.base();
        let ent = |slot: usize| base + slot * SIZEOF_GENTITY;
        w.spawn(3, 1);
        w.put_ptr(3, OFFSET_GENTITY_CLIENT, 0x0800_0000);
        t.client_match[3] = 5;
        assert_eq!(touch_requester(&t, base, ent(3)), Some(5));
        // Main is a match like any other.
        w.spawn(4, 1);
        w.put_ptr(4, OFFSET_GENTITY_CLIENT, 0x0800_0100);
        assert_eq!(touch_requester(&t, base, ent(4)), Some(MAIN_MATCH));
        // A freed client slot (no `client`), a non-player slot above the player
        // range, a pointer below the array, and a null array resolve to none.
        w.spawn(5, 1);
        assert_eq!(touch_requester(&t, base, ent(5)), None);
        w.spawn(48, crate::sdk::ET_GENERAL);
        w.put_ptr(48, OFFSET_GENTITY_CLIENT, 0x0800_0200);
        assert_eq!(touch_requester(&t, base, ent(48)), None);
        assert_eq!(touch_requester(&t, base, base - SIZEOF_GENTITY), None);
        assert_eq!(touch_requester(&t, 0, ent(3)), None);
    }

    /// The window helpers (S5/S6): `flip_apply` zeroes exactly the collected
    /// slots, and `flip_restore` puts the saved value back only while the slot is
    /// still ours — in use and still showing the `0` we wrote. A slot the game
    /// freed inside the window, or one whose contents the game changed meanwhile,
    /// is left alone (no stale write, no resurrection).
    #[test]
    fn flip_apply_and_restore_are_exact_but_never_resurrect() {
        let mut w = World::new();
        let contents = |w: &World, slot: usize| {
            let at = slot * SIZEOF_GENTITY + OFFSET_GENTITY_R_CONTENTS;
            i32::from_le_bytes(w.mem[at..at + 4].try_into().unwrap())
        };
        let mut flips = Vec::new();
        for slot in [48usize, 49, 50] {
            w.spawn(slot, ET_MOVER);
            w.put_i32(slot, OFFSET_GENTITY_R_CONTENTS, CONTENTS_SOLID);
            flips.push((
                w.base() + slot * SIZEOF_GENTITY + OFFSET_GENTITY_R_CONTENTS,
                CONTENTS_SOLID,
            ));
        }
        flip_apply(&flips);
        for slot in [48usize, 49, 50] {
            assert_eq!(contents(&w, slot), 0, "slot {slot} zeroed");
        }
        // Slot 49 is freed inside the window, slot 50 is re-armed by the game.
        w.put_i32(49, OFFSET_GENTITY_INUSE, 0);
        w.put_i32(50, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        flip_restore(&flips);
        assert_eq!(contents(&w, 48), CONTENTS_SOLID, "ours, restored");
        assert_eq!(contents(&w, 49), 0, "freed: not resurrected");
        assert_eq!(contents(&w, 50), CONTENTS_TRIGGER, "game's value kept");
    }

    /// The acting-instance resolution the acting scope uses for both of its
    /// gates (S7 link, S8 runtime-spawn): a live player slot through `client_match` (as the touch gate does), a
    /// tagged world entity through its instance tag — main included — and
    /// nothing for an actor that carries no instance (shared/untagged, freed, the
    /// world/NONE slots, a pointer outside the array).
    #[test]
    fn acting_instance_resolves_the_firing_entitys_instance() {
        let mut w = World::new();
        let mut t = crate::state::TffaState::default();
        let base = w.base();
        let ent = |slot: usize| base + slot * SIZEOF_GENTITY;

        // A live player in instance 3 fires through that player's match.
        w.spawn(2, 1);
        w.put_ptr(2, OFFSET_GENTITY_CLIENT, 0x0800_0000);
        t.client_match[2] = 3;
        assert_eq!(acting_instance(&t, base, ent(2)), Some(3));

        // A tagged world entity (a cloned trigger) resolves to its own instance.
        w.spawn(48, ET_MOVER);
        t.entity_instance[48] = 1;
        assert_eq!(acting_instance(&t, base, ent(48)), Some(1));
        w.spawn(49, ET_MOVER);
        t.entity_instance[49] = MAIN_MATCH;
        assert_eq!(acting_instance(&t, base, ent(49)), Some(MAIN_MATCH));

        // Untagged (shared) and freed entities, the world slots, a client slot
        // without a client, a pointer below the array and a null array: no
        // instance, so the call keeps the scope it was already in.
        w.spawn(50, ET_MOVER);
        assert_eq!(acting_instance(&t, base, ent(50)), None);
        w.spawn(51, ET_MOVER);
        t.entity_instance[51] = 2;
        w.put_i32(51, OFFSET_GENTITY_INUSE, 0);
        assert_eq!(acting_instance(&t, base, ent(51)), None, "freed slot");
        w.spawn(3, 1);
        assert_eq!(acting_instance(&t, base, ent(3)), None, "no client");
        assert_eq!(
            acting_instance(&t, base, ent(ENTITYNUM_WORLD as usize)),
            None
        );
        assert_eq!(
            acting_instance(&t, base, ent(ENTITYNUM_NONE as usize)),
            None
        );
        assert_eq!(acting_instance(&t, base, base - SIZEOF_GENTITY), None);
        assert_eq!(acting_instance(&t, 0, ent(49)), None);
    }

    /// An untagged entity that carries a live-player owner acts in its owner's
    /// instance — the resolution the trace gate uses for missiles, saber
    /// entities, physics objects and bodies (S9). An owner that is not a live
    /// player (the world, a freed client slot, `ENTITYNUM_NONE`, which is what a
    /// freshly spawned entity carries) resolves to nothing.
    #[test]
    fn acting_instance_follows_the_owner_of_an_untagged_entity() {
        let mut w = World::new();
        let mut t = crate::state::TffaState::default();
        let base = w.base();
        let ent = |slot: usize| base + slot * SIZEOF_GENTITY;
        t.client_match[3] = 2;
        w.spawn(3, 1);
        w.put_ptr(3, OFFSET_GENTITY_CLIENT, 0x0800_0000);

        // A missile fired by instance 2's client 3.
        w.spawn(60, crate::sdk::ET_GENERAL);
        w.put_i32(60, OFFSET_GENTITY_R_OWNER, 3);
        assert_eq!(acting_instance(&t, base, ent(60)), Some(2));

        // A physics object with no owner (as `G_Spawn` leaves one).
        w.spawn(61, crate::sdk::ET_GENERAL);
        assert_eq!(acting_instance(&t, base, ent(61)), None);
        w.put_i32(61, OFFSET_GENTITY_R_OWNER, ENTITYNUM_NONE);
        assert_eq!(acting_instance(&t, base, ent(61)), None);
        // Owner pointing at a client slot that holds no client.
        w.put_i32(61, OFFSET_GENTITY_R_OWNER, 4);
        assert_eq!(acting_instance(&t, base, ent(61)), None);
        // A freed owner slot owns nothing.
        w.put_i32(61, OFFSET_GENTITY_R_OWNER, 3);
        w.put_ptr(3, OFFSET_GENTITY_CLIENT, 0);
        assert_eq!(acting_instance(&t, base, ent(61)), None);
        // A tagged entity never falls back to its owner: the tag wins.
        t.entity_instance[61] = 1;
        w.put_ptr(3, OFFSET_GENTITY_CLIENT, 0x0800_0000);
        assert_eq!(acting_instance(&t, base, ent(61)), Some(1));
    }

    /// A box query made inside an acting scope keeps the scope's own entities and
    /// every shared/untagged slot, and drops the entries tagged to another
    /// instance *plus the players of another instance* (S11 spawn separation):
    /// a foreign match's player is not in this match's world, exactly as the
    /// visibility and trace gates treat them.
    #[test]
    fn box_list_drops_foreign_entities_and_players() {
        let mut tags = [ENTITY_SHARED; MAX_GENTITIES];
        tags[48] = 1; // instance 1's door
        tags[49] = 2; // instance 2's own
        tags[51] = MAIN_MATCH; // main's original
        // 50 stays shared; player 3 is instance 2's, player 4 is main's,
        // player 5 is instance 1's; 1023/`-1` are not slots at all.
        let mut client_match = [MAIN_MATCH; MAX_CLIENTS];
        client_match[3] = 2;
        client_match[4] = MAIN_MATCH;
        client_match[5] = 1;
        let mut list = [48, 49, 51, 50, 3, 4, 5, ENTITYNUM_NONE as c_int, -1];
        assert_eq!(retain_visible_slots(&tags, &client_match, &mut list, 2), 5);
        assert_eq!(
            &list[..5],
            &[49, 50, 3, ENTITYNUM_NONE as c_int, -1],
            "own instance and shared entries kept; foreign entities and players dropped"
        );
        // Main's scope hides both instances' copies and both players but not its
        // own original or its own player.
        let mut list = [48, 49, 51, 50, 4, 5];
        assert_eq!(
            retain_visible_slots(&tags, &client_match, &mut list, MAIN_MATCH),
            3
        );
        assert_eq!(&list[..3], &[51, 50, 4]);
        // A scope that owns nothing keeps only the shared entry.
        let mut list = [48, 49, 51, 50, 3];
        assert_eq!(retain_visible_slots(&tags, &client_match, &mut list, 5), 1);
        assert_eq!(&list[..1], &[50]);
    }

    /// The world-query rule hides foreign tagged entities and foreign players,
    /// keeps own/shared slots, and leaves the non-slot numbers (the world,
    /// `NONE`, negative) alone — the rule the contact gate applies to a single
    /// entity and the box filter to a list.
    #[test]
    fn world_query_hides_foreign_players_but_keeps_own_and_shared() {
        let mut tags = [ENTITY_SHARED; MAX_GENTITIES];
        tags[48] = 1;
        tags[49] = 2;
        let mut client_match = [MAIN_MATCH; MAX_CLIENTS];
        client_match[0] = 2;
        client_match[1] = 1;
        client_match[2] = MAIN_MATCH;

        assert!(!query_hides_num(&tags, &client_match, 0, 2), "own player");
        assert!(
            query_hides_num(&tags, &client_match, 1, 2),
            "instance 1's player"
        );
        assert!(query_hides_num(&tags, &client_match, 2, 2), "main's player");
        assert!(query_hides_num(&tags, &client_match, 48, 2), "foreign tag");
        assert!(!query_hides_num(&tags, &client_match, 49, 2), "own tag");
        tags[50] = ENTITY_SHARED;
        assert!(!query_hides_num(&tags, &client_match, 50, 2), "shared");
        assert!(
            !query_hides_num(&tags, &client_match, ENTITYNUM_NONE as c_int, 2),
            "NONE is not a slot"
        );
        assert!(!query_hides_num(&tags, &client_match, -1, 2));
        // Main's scope keeps its own player and hides both instances' players.
        assert!(!query_hides_num(&tags, &client_match, 2, MAIN_MATCH));
        assert!(query_hides_num(&tags, &client_match, 0, MAIN_MATCH));
        assert!(query_hides_num(&tags, &client_match, 1, MAIN_MATCH));
        // No scope never hides a player (the gates forward pristine instead).
        assert!(!query_hides_num(&tags, &client_match, 0, SCOPE_NONE));
    }

    /// The acting scope hides exactly the entities tagged to another instance:
    /// the firing instance's own copies and everything shared (untagged props,
    /// players) stay reachable, so a chain resolves to its instance's targets and
    /// no game code is reimplemented.
    #[test]
    fn acting_scope_hides_only_foreign_tagged_entities() {
        let w = World::new();
        let mut tags = [ENTITY_SHARED; MAX_GENTITIES];
        let base = w.base();
        let ent = |slot: usize| base + slot * SIZEOF_GENTITY;
        tags[48] = MAIN_MATCH;
        tags[49] = 1;
        tags[50] = 2;
        tags[51] = ENTITY_SHARED;

        // A chain fired by instance 2's entity reaches instance 2's targets, and
        // is out of reach of main's original, instance 1's clone and nobody
        // else's — while a shared prop stays reachable from every instance.
        assert!(!link_hides_tag(&tags, base, ent(50), 2), "own clone");
        assert!(
            link_hides_tag(&tags, base, ent(49), 2),
            "instance 1's clone"
        );
        assert!(link_hides_tag(&tags, base, ent(48), 2), "main's original");
        assert!(!link_hides_tag(&tags, base, ent(51), 2), "shared stays");
        // A chain fired by main reaches main's own targets only.
        assert!(!link_hides_tag(&tags, base, ent(48), MAIN_MATCH));
        assert!(link_hides_tag(&tags, base, ent(49), MAIN_MATCH));
        assert!(link_hides_tag(&tags, base, ent(50), MAIN_MATCH));
        // Players and out-of-range slots are never hidden.
        assert!(!link_hides_tag(&tags, base, ent(3), 2));
        assert!(!link_hides_tag(
            &tags,
            base,
            ent(ENTITYNUM_WORLD as usize),
            2
        ));
        assert!(!link_hides_tag(&tags, base, base - SIZEOF_GENTITY, 2));
        assert!(!link_hides_tag(&tags, 0, ent(49), 2));
    }

    /// The windowed search walks pristine `G_Find` results and returns the first
    /// one the window does not hide, resuming past each hidden match; `NULL`
    /// ends it. The stub stands in for the pristine search, which always
    /// advances and starts at the array head for a null `from`.
    #[test]
    fn find_visible_skips_hidden_matches_and_resumes() {
        let w = World::new();
        let mut tags = [ENTITY_SHARED; MAX_GENTITIES];
        let base = w.base();
        tags[48] = MAIN_MATCH;
        tags[49] = 2;
        tags[50] = 1;
        tags[51] = ENTITY_SHARED;
        let found: Vec<usize> = [48usize, 49, 50, 51]
            .iter()
            .map(|&slot| base + slot * SIZEOF_GENTITY)
            .collect();
        let next = |cur: usize| {
            let after = if cur == 0 { base - 1 } else { cur };
            found.iter().copied().find(|f| *f > after).unwrap_or(0)
        };
        let visible =
            |window: u8| find_visible(0, next, |f| link_hides_tag(&tags, base, f, window));
        // Instance 2: main's original is hidden, its own clone comes first, then
        // the shared prop; instance 1's clone stays hidden throughout.
        assert_eq!(visible(2), base + 49 * SIZEOF_GENTITY);
        assert_eq!(
            find_visible(base + 49 * SIZEOF_GENTITY, next, |f| link_hides_tag(
                &tags, base, f, 2
            )),
            base + 51 * SIZEOF_GENTITY
        );
        assert_eq!(
            find_visible(base + 51 * SIZEOF_GENTITY, next, |f| link_hides_tag(
                &tags, base, f, 2
            )),
            0
        );
        // Instance 1 sees only its own, main only main's.
        assert_eq!(visible(1), base + 50 * SIZEOF_GENTITY);
        assert_eq!(visible(MAIN_MATCH), base + 48 * SIZEOF_GENTITY);
    }

    /// One further instance costs `interactive_sources().len()` slots; capacity
    /// is the free ordinary range divided by that cost.
    #[test]
    fn free_world_slots_covers_the_ordinary_range_only() {
        let mut w = World::new();
        assert_eq!(
            free_world_slots(w.base()),
            (ENTITYNUM_MAX_NORMAL - MAX_CLIENTS as i32) as usize
        );
        // Occupying the player range changes nothing.
        w.spawn(0, ET_MOVER);
        // Occupying an ordinary slot removes exactly one.
        w.spawn(48, ET_MOVER);
        assert_eq!(
            free_world_slots(w.base()),
            (ENTITYNUM_MAX_NORMAL - MAX_CLIENTS as i32) as usize - 1
        );
        assert_eq!(free_world_slots(0), 0);
    }

    /// Re-creating a slot before its queued world release runs must cancel the
    /// release: otherwise `drain_world_releases` would free the clones the new
    /// match just started using. A live set is reported for reuse.
    #[test]
    fn reactivating_a_slot_cancels_its_pending_world_release() {
        let mut pending = (1u32 << 3) | (1u32 << 4);
        assert!(claim_world(&mut pending, 1 << 3, 3));
        assert_eq!(pending, 1 << 4);
        // No live set: no reuse, but a stale pending bit is still cleared.
        assert!(!claim_world(&mut pending, 0, 4));
        assert_eq!(pending, 0);
        // Already released (no bit, no set): claim is a no-op.
        assert!(!claim_world(&mut pending, 0, 5));
        assert_eq!(pending, 0);
    }

    fn sample_entry(client: i32, score: i32) -> Vec<i32> {
        vec![client, score, 50, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    }

    #[test]
    fn filter_scores_unified_roster_with_per_player_scores() {
        let mut entries = sample_entry(0, 5);
        entries.extend(sample_entry(1, 7));
        entries.extend(sample_entry(4, 9));
        let pscores = [3; MAX_CLIENTS];
        // Unified roster: every client is listed (so a viewer can see who is
        // in the other matches), global PERS_SCORE values (5, 7, 9) replaced
        // by the per-match copies (3); the header is the viewer's match.
        let out = filter_scores(11, 22, &pscores, &entries);
        let nums: Vec<i32> = out
            .strip_prefix("scores ")
            .unwrap()
            .split_whitespace()
            .map(|t| t.parse().unwrap())
            .collect();
        assert_eq!(&nums[..3], &[3, 11, 22]);
        assert_eq!(nums.len(), 3 + 3 * 14);
        assert_eq!(nums[3], 0);
        assert_eq!(nums[3 + SCORE_ENTRY_SCORE], 3);
        assert_eq!(nums[3 + 14], 1);
        assert_eq!(nums[3 + 14 + SCORE_ENTRY_SCORE], 3);
        assert_eq!(nums[3 + 28], 4);
        assert_eq!(nums[3 + 28 + SCORE_ENTRY_SCORE], 3);

        // An entry naming a client outside the table is passed through
        // untouched (the game never emits one).
        let odd = sample_entry(MAX_CLIENTS as i32 + 3, 9);
        let out = filter_scores(0, 0, &pscores, &odd);
        assert_eq!(
            out,
            format!(
                "scores 1 0 0 {}",
                odd.iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        );
    }

    #[test]
    fn intermission_board_keeps_the_watched_match_only_when_active() {
        // Normal play: the follow-aware match always wins.
        assert_eq!(pick_board_match(0, 2, true, false), 0);
        // Intermission: the captured board wins while the match is active
        // (a spectator watching match 2's 15-13 finish keeps that board).
        assert_eq!(pick_board_match(MAIN_MATCH, 2, true, true), 2);
        // A finished (reset) match falls back to the viewer's own match.
        assert_eq!(pick_board_match(MAIN_MATCH, 2, false, true), MAIN_MATCH);
    }

    #[test]
    fn temp_stamp_prefers_the_sound_handshake_then_the_scope() {
        use crate::sdk::EV_GENERAL_SOUND;
        // `G_Sound`'s pending attribution always wins (even for another event).
        assert_eq!(temp_stamp_source(1, EV_GENERAL_SOUND, SCOPE_NONE), 1);
        assert_eq!(
            temp_stamp_source(1, crate::sdk::EV_PREDEFSOUND, MAIN_MATCH),
            1
        );
        // An owner-less `EV_PREDEFSOUND` takes the open acting scope.
        assert_eq!(
            temp_stamp_source(SOURCE_WORLD, crate::sdk::EV_PREDEFSOUND, 2),
            2
        );
        // Clash effects take the open acting scope too: their owner fields are
        // unset on most creator paths (saber-lock tick, thrown-saber block,
        // deflect, wall-hit flare).
        for event in [crate::sdk::EV_SABER_BLOCK, crate::sdk::EV_SABER_CLASHFLARE] {
            assert_eq!(temp_stamp_source(SOURCE_WORLD, event, 2), 2);
            assert_eq!(
                temp_stamp_source(SOURCE_WORLD, event, SCOPE_NONE),
                SOURCE_WORLD
            );
        }
        // The owner-less positional effects (a player's landing sand puff, a
        // water splash) take the open acting scope the same way.
        for event in [
            crate::sdk::EV_PLAY_EFFECT,
            crate::sdk::EV_PLAY_EFFECT_ID,
            crate::sdk::EV_PLAY_PORTAL_EFFECT_ID,
        ] {
            assert_eq!(temp_stamp_source(SOURCE_WORLD, event, 2), 2);
            assert_eq!(
                temp_stamp_source(SOURCE_WORLD, event, SCOPE_NONE),
                SOURCE_WORLD
            );
        }
        // No scope (or another event) stays a world effect.
        assert_eq!(
            temp_stamp_source(SOURCE_WORLD, crate::sdk::EV_PREDEFSOUND, SCOPE_NONE),
            SOURCE_WORLD
        );
        assert_eq!(
            temp_stamp_source(SOURCE_WORLD, EV_GENERAL_SOUND, 2),
            SOURCE_WORLD
        );
        assert_eq!(
            temp_stamp_source(SOURCE_WORLD, crate::sdk::EV_SHIELD_HIT, 2),
            SOURCE_WORLD
        );
    }

    #[test]
    fn construction_source_events_are_the_owner_less_temp_events() {
        for event in [
            crate::sdk::EV_PREDEFSOUND,
            crate::sdk::EV_SABER_BLOCK,
            crate::sdk::EV_SABER_CLASHFLARE,
            crate::sdk::EV_PLAY_EFFECT,
            crate::sdk::EV_PLAY_EFFECT_ID,
            crate::sdk::EV_PLAY_PORTAL_EFFECT_ID,
        ] {
            assert!(event_uses_construction_source(event), "event {event}");
        }
        for event in [
            crate::sdk::EV_SABER_HIT,
            crate::sdk::EV_SHIELD_HIT,
            crate::sdk::EV_OBITUARY,
            crate::sdk::EV_GENERAL_SOUND,
            0,
        ] {
            assert!(!event_uses_construction_source(event), "event {event}");
        }
    }

    #[test]
    fn the_proxy_defers_sends_once_the_reliable_window_is_nearly_full() {
        // No engine client (unit tests / feature off): never pressured.
        assert!(!backlog_is_pressured(None));
        // An acknowledged client (or one command in flight) has room.
        assert!(!backlog_is_pressured(Some(0)));
        assert!(!backlog_is_pressured(Some(1)));
        // Just under the limit still sends.
        assert!(!backlog_is_pressured(Some(RELIABLE_SEND_LIMIT - 1)));
        // At the limit the proxy stops and defers to a later frame.
        assert!(backlog_is_pressured(Some(RELIABLE_SEND_LIMIT)));
        // The shipped engine's own overflow point (128 pending + the one it
        // is about to add) is far past the proxy's threshold.
        assert!(backlog_is_pressured(Some(129)));
        // The threshold leaves the pristine game real headroom in the 128-slot
        // window for its own per-client `map_restart` broadcasts.
        const { assert!(RELIABLE_SEND_LIMIT > 0 && RELIABLE_SEND_LIMIT < 128) };
    }

    #[test]
    fn a_single_match_needs_no_per_viewer_player_override() {
        // Fix A: same-match slots are not re-sent at connect (they already hold
        // the base string from the gamestate / the game's own broadcast), so a
        // main-only server queues no `cs` per slot during the reconnect burst.
        let base = b"n\\Bob\\t\\2\\model\\kyle";
        let mut bases: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        bases[0] = base.to_vec();
        bases[1] = base.to_vec();
        let table = [MAIN_MATCH; MAX_CLIENTS];
        assert!(demotions_for_viewer(MAIN_MATCH, &table, &bases).is_empty());
        // A real spectator watching main is own too.
        let mut bases2: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        bases2[0] = b"n\\Spec\\t\\3\\model\\kyle".to_vec();
        assert!(demotions_for_viewer(MAIN_MATCH, &table, &bases2).is_empty());
    }

    #[test]
    fn scoreboard_demotions_cover_exactly_the_playing_outsiders() {
        // Real CS_PLAYERS shape captured from a running GT_TEAM server.
        let blue_main = b"n\\TIE Pilot\\t\\2\\model\\stormpilot\\c1\\0\\c2\\0\\hc\\100\\w\\0\\l\\0\\skill\\ 0.00\\tt\\0\\tl\\0\\siegeclass\\none\\st\\single_2\\st2\\none\\dt\\0\\sdt\\0";
        let red_instance = b"n\\Alora\\t\\1\\model\\alora\\c1\\0\\c2\\0\\hc\\100\\w\\0\\l\\0\\skill\\ 0.00\\tt\\0\\tl\\0\\siegeclass\\none\\st\\single_4\\st2\\single_4\\dt\\0\\sdt\\0";
        let real_spectator = b"n\\Spec\\t\\3\\model\\kyle\\c1\\0\\c2\\0";
        let mut bases: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        bases[0] = blue_main.to_vec(); // plays main, blue
        bases[1] = red_instance.to_vec(); // plays instance 1, red
        bases[2] = real_spectator.to_vec(); // spectator in main
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[1] = 1;

        // Instance-1 viewer: the main player must be demoted (prefixed +
        // spectator), the instance-1 player is own, the real spectator is
        // already spectator and stays untouched.
        let out = demotions_for_viewer(1, &table, &bases);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].0, 0);
        assert_eq!(
            info_value_bytes(&out[0].1, b"n"),
            Some(&b"(TFFA 0) TIE Pilot"[..])
        );
        assert_eq!(info_value_bytes(&out[0].1, b"t"), Some(&b"3"[..]));
        // The rest of the info string survives (model/colors/team task ...).
        assert_eq!(
            info_value_bytes(&out[0].1, b"model"),
            Some(&b"stormpilot"[..])
        );
        assert_eq!(info_value_bytes(&out[0].1, b"st2"), Some(&b"none"[..]));

        // Main viewer: only instance-1's player is an outsider.
        let out = demotions_for_viewer(MAIN_MATCH, &table, &bases);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].0, 1);
        assert_eq!(
            info_value_bytes(&out[0].1, b"n"),
            Some(&b"(TFFA 1) Alora"[..])
        );
        assert_eq!(info_value_bytes(&out[0].1, b"t"), Some(&b"3"[..]));
    }

    #[test]
    fn the_scoreboard_refresh_covers_both_own_and_outsider_slots() {
        // The refresh must carry every known slot, not only the demotions: a
        // slot that moved into the viewer's match needs its base string back.
        // (The per-viewer dedup turns the unchanged entries into no-ops.)
        let own = b"n\\Bob\\t\\1\\model\\kyle";
        let outsider = b"n\\Alora\\t\\2\\model\\alora";
        let mut bases: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        bases[0] = own.to_vec();
        bases[1] = outsider.to_vec();
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[1] = 1;

        let out = desired_cs_players(MAIN_MATCH, &table, &bases);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0], (0, own.to_vec()));
        assert_eq!(out[1].0, 1);
        assert_eq!(
            info_value_bytes(&out[1].1, b"n"),
            Some(&b"(TFFA 1) Alora"[..])
        );
        assert_eq!(info_value_bytes(&out[1].1, b"t"), Some(&b"3"[..]));

        // Instance-1's viewer: its own slot keeps the base, main's is demoted.
        let out = desired_cs_players(1, &table, &bases);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(
            info_value_bytes(&out[0].1, b"n"),
            Some(&b"(TFFA 0) Bob"[..])
        );
        assert_eq!(out[1], (1, outsider.to_vec()));

        // Unknown (empty) bases are skipped, never pushed as empty strings.
        let mut empty: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        empty[3] = b"n\\Spec\\t\\3".to_vec();
        let out = desired_cs_players(MAIN_MATCH, &table, &empty);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 3);
    }

    #[test]
    fn a_steady_roster_needs_no_second_player_override_push() {
        // Mirror of the delivery loop: `push_cs_players` records what it queued
        // per viewer and slot, so a second refresh of the same roster queues
        // nothing (this is the traffic the "spike when watching scores" came
        // from), while a slot moving into the viewer's match flips back to its
        // base string.
        let own = b"n\\Bob\\t\\1\\model\\kyle";
        let outsider = b"n\\Alora\\t\\2\\model\\alora";
        let mut bases: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        bases[0] = own.to_vec();
        bases[1] = outsider.to_vec();
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[1] = 1;

        // The record the production code keeps (`cs_players_sent[viewer]`).
        let mut sent: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        let queued = |table: &[u8; MAX_CLIENTS],
                      bases: &[Vec<u8>; MAX_CLIENTS],
                      sent: &mut [Vec<u8>; MAX_CLIENTS]| {
            let mut n = 0;
            for (slot, value) in desired_cs_players(MAIN_MATCH, table, bases) {
                let slot = slot as usize;
                if sent[slot] != value {
                    sent[slot] = value;
                    n += 1;
                }
            }
            n
        };

        // First refresh queues both slots (the viewer holds neither override
        // nor base yet in this simulation).
        assert_eq!(queued(&table, &bases, &mut sent), 2);
        // Steady roster: nothing changes, nothing is queued.
        assert_eq!(queued(&table, &bases, &mut sent), 0);
        // The outsider joins the viewer's match: its demotion is replaced by
        // the base string, and only that slot is queued.
        table[1] = MAIN_MATCH;
        assert_eq!(queued(&table, &bases, &mut sent), 1);
        assert_eq!(sent[1], outsider);
        // And it stays quiet again.
        assert_eq!(queued(&table, &bases, &mut sent), 0);
    }

    /// D-006.16: a base push deferred under reliable pressure must be replayed
    /// by the next full re-push. Treating the stored bases as held outside a
    /// gamestate recorded a value the client never received, so the
    /// `(TFFA N)` demotion of a same-match player survived every later refresh
    /// (wrong skin/saber colour, grouped as a spectator and therefore missing
    /// from the viewer's team rows).
    #[test]
    fn a_deferred_base_push_is_replayed_by_the_next_plain_resync() {
        let base = b"n\\Alora\\t\\1\\model\\alora";
        let demoted = rewrite_cs_players_for_viewer(base, 1, MAIN_MATCH).expect("playing outsider");
        let mut bases: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        bases[1] = base.to_vec();
        // The viewer is in the same match as slot 1 now, so the desired value
        // is the base string.
        let table = [MAIN_MATCH; MAX_CLIENTS];

        // What the viewer holds: the demotion, because the base push was
        // deferred (the record is left as the demotion too, `push_cs_players`
        // only records what it sent).
        let mut sent: [Vec<u8>; MAX_CLIENTS] = core::array::from_fn(|_| Vec::new());
        sent[1] = demoted;

        // A plain resync compares every desired value against the record, so
        // the owed base is queued.
        let plan = override_push_plan(false, MAIN_MATCH, &table, &bases);
        let owed: Vec<&(i32, Vec<u8>)> = plan
            .iter()
            .filter(|(slot, value)| sent[*slot as usize] != *value)
            .collect();
        assert_eq!(owed, vec![&(1, base.to_vec())]);

        // A gamestate delivered the base strings, so its resync owes only the
        // demotions of the viewers' outsiders and records the bases as held.
        let plan = override_push_plan(true, MAIN_MATCH, &table, &bases);
        assert!(
            plan.iter().all(|(slot, _)| *slot != 1),
            "a same-match base is already held: {plan:?}"
        );
    }

    #[test]
    fn info_value_and_set_round_trip() {
        let base = b"n\\Bob\\t\\1\\model\\kyle";
        assert_eq!(info_value_bytes(base, b"n"), Some(&b"Bob"[..]));
        assert_eq!(info_value_bytes(base, b"t"), Some(&b"1"[..]));
        assert_eq!(info_value_bytes(base, b"missing"), None);
        let out = info_set_bytes(base, b"n", b"(TFFA 1) Bob");
        assert_eq!(info_value_bytes(&out, b"n"), Some(&b"(TFFA 1) Bob"[..]));
        assert_eq!(info_value_bytes(&out, b"t"), Some(&b"1"[..]));
        // Appends missing keys, keeps leading-backslash style.
        let out2 = info_set_bytes(b"\\n\\Bob", b"t", b"3");
        assert_eq!(info_value_bytes(&out2, b"t"), Some(&b"3"[..]));
    }

    #[test]
    fn kill_limit_prints_match_ed_ref_shapes_only() {
        assert!(is_kill_limit_print("print \"Red @@@HIT_THE_KILL_LIMIT\n\""));
        assert!(is_kill_limit_print(
            "print \"Blue @@@HIT_THE_KILL_LIMIT\n\""
        ));
        assert!(is_kill_limit_print(
            "print \"^6^^0TuA^7 @@@HIT_THE_KILL_LIMIT.\n\""
        ));
        assert!(!is_kill_limit_print("print \"Red hit the kill limit\n\""));
        assert!(!is_kill_limit_print("chat \"HIT_THE_KILL_LIMIT\""));
        assert!(!is_kill_limit_print("scores 2 1 0"));
        assert!(!is_kill_limit_print("print \"hello\"\n"));
    }

    #[test]
    fn prefixed_name_fits_max_netname() {
        let long = b"A".repeat(100);
        let out = prefixed_name(&long, 1);
        assert!(out.len() < MAX_NETNAME);
        assert!(out.starts_with(b"(TFFA 1) "));
        assert_eq!(prefixed_name(b"Bob", 0), b"(TFFA 0) Bob");
    }

    #[test]
    fn rewrite_cs_players_prefixes_only_playing_outsiders() {
        // Own match: untouched.
        assert_eq!(rewrite_cs_players_for_viewer(b"n\\Bob\\t\\1", 1, 1), None);
        // Real spectator: untouched even across matches.
        assert_eq!(rewrite_cs_players_for_viewer(b"n\\Spec\\t\\3", 0, 1), None);
        // Playing outsider: prefixed + forced to spectator.
        let out = rewrite_cs_players_for_viewer(b"n\\Bob\\t\\1", 1, 0).expect("outsider rewritten");
        assert_eq!(info_value_bytes(&out, b"n"), Some(&b"(TFFA 1) Bob"[..]));
        assert_eq!(info_value_bytes(&out, b"t"), Some(&b"3"[..]));
        // Empty base: no change.
        assert_eq!(rewrite_cs_players_for_viewer(b"", 1, 0), None);
    }

    /// Only a `CS_PLAYERS` configstring index names a player slot; scores and
    /// every other configstring must not queue an animation restart.
    #[test]
    fn cs_players_slot_matches_only_player_configstrings() {
        assert_eq!(cs_players_slot(CS_PLAYERS), Some(0));
        assert_eq!(cs_players_slot(CS_PLAYERS + 7), Some(7));
        assert_eq!(
            cs_players_slot(CS_PLAYERS + MAX_CLIENTS as i32 - 1),
            Some(MAX_CLIENTS - 1)
        );
        assert_eq!(cs_players_slot(CS_PLAYERS - 1), None);
        assert_eq!(cs_players_slot(CS_PLAYERS + MAX_CLIENTS as i32), None);
        assert_eq!(cs_players_slot(CS_SCORES1), None);
        assert_eq!(cs_players_slot(CS_SCORES2), None);
    }

    #[test]
    fn entitynum_constants_match_sdk() {
        assert_eq!(ENTITYNUM_NONE, 1023);
        assert_eq!(ENTITYNUM_WORLD, 1022);
    }

    /// `G_Spawn` records a slot only while a world entity is running game code,
    /// and only for the ordinary range it hands out: nothing else can carry an
    /// instance.
    #[test]
    fn spawn_record_takes_ordinary_slots_with_a_context_only() {
        let w = World::new();
        let base = w.base();
        let ent = |slot: usize| base + slot * SIZEOF_GENTITY;
        assert_eq!(spawn_record(SCOPE_NONE, base, ent(48)), None);
        assert_eq!(spawn_record(1, 0, ent(48)), None);
        assert_eq!(spawn_record(1, base, 0), None);
        assert_eq!(spawn_record(1, base, ent(48)), Some((48, 1)));
        assert_eq!(spawn_record(MAIN_MATCH, base, ent(300)), Some((300, 0)));
        // The player range and the world/NONE slots are never handed out by
        // `G_Spawn` and are never tagged.
        for slot in [0usize, MAX_CLIENTS - 1] {
            assert_eq!(spawn_record(1, base, ent(slot)), None, "slot {slot}");
        }
        for slot in [ENTITYNUM_WORLD as usize, ENTITYNUM_NONE as usize] {
            assert_eq!(spawn_record(1, base, ent(slot)), None, "slot {slot}");
        }
        assert_eq!(spawn_record(1, base, base - SIZEOF_GENTITY), None);
        assert_eq!(spawn_record(1, base, base + 1), None);
    }

    /// When the acting call returns, only the spawned entities that are *live
    /// interactive, unowned world entities* join the instance recorded for them:
    /// an inert prop, a temp event entity, a slot the game already freed or
    /// recycled, and an entity the owned-entity machinery already scopes (a
    /// missile or physics object with a live-player owner) keep the tagless,
    /// shared life they had before this feature.
    #[test]
    fn tag_pending_joins_only_live_interactive_world_entities() {
        let mut w = World::new();
        let mut tags = [ENTITY_SHARED; MAX_GENTITIES];
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[3] = 2;
        // An interactive trigger and a door spawned by main's own code.
        w.spawn(48, crate::sdk::ET_GENERAL);
        w.put_i32(48, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        w.spawn(49, ET_MOVER);
        // An inert prop, a temp event entity (`ET_EVENTS + EV_...`), a freed
        // slot, a slot recycled into an inert prop, and an interactive entity
        // owned by a live player (a missile: `r.ownerNum` -> client 3).
        w.spawn(50, crate::sdk::ET_GENERAL);
        w.spawn(51, ET_EVENTS + 5);
        w.spawn(52, ET_MOVER);
        w.put_i32(52, OFFSET_GENTITY_INUSE, 0);
        w.spawn(53, crate::sdk::ET_GENERAL);
        w.spawn(54, crate::sdk::ET_GENERAL);
        w.put_i32(54, OFFSET_GENTITY_R_CONTENTS, CONTENTS_TRIGGER);
        w.put_i32(54, OFFSET_GENTITY_R_OWNER, 3);
        w.spawn(3, 1);
        w.put_ptr(3, OFFSET_GENTITY_CLIENT, 0x0800_0000);
        let pending = [
            (48u16, MAIN_MATCH),
            (49, 2),
            (50, MAIN_MATCH),
            (51, MAIN_MATCH),
            (52, MAIN_MATCH),
            (53, 2),
            (54, 2),
        ];
        assert_eq!(tag_pending(&mut tags, &table, w.base(), &pending), 2);
        assert_eq!(tags[48], MAIN_MATCH, "main's runtime trigger");
        assert_eq!(tags[49], 2, "instance 2's runtime door");
        assert_eq!(tags[50], ENTITY_SHARED, "inert prop stays shared");
        assert_eq!(tags[51], ENTITY_SHARED, "temp event entity stays shared");
        assert_eq!(tags[52], ENTITY_SHARED, "freed slot");
        assert_eq!(tags[53], ENTITY_SHARED, "recycled inert slot");
        assert_eq!(
            tags[54], ENTITY_SHARED,
            "owned entity keeps its tagless life"
        );
        // A missing `g_entities` tags nothing and does not read memory.
        assert_eq!(tag_pending(&mut tags, &table, 0, &pending), 0);
    }

    #[test]
    fn travel_forces_spectator_only_for_playing_clients() {
        assert_eq!(travel_move(Some(TEAM_SPECTATOR)), TravelMove::None);
        assert_eq!(travel_move(Some(TEAM_RED)), TravelMove::ToSpectator);
        assert_eq!(travel_move(Some(TEAM_BLUE)), TravelMove::ToSpectator);
        // Duel/free is playing, not spectating (travel must still spectate).
        assert_eq!(
            travel_move(Some(crate::sdk::TEAM_FREE)),
            TravelMove::ToSpectator
        );
        assert_eq!(travel_move(None), TravelMove::Refuse);
    }

    #[test]
    fn instance_team_count_scopes_the_census_to_one_instance() {
        // Main: 2 red + 1 blue. Instance 1: 1 red + 2 blue. A disconnected slot
        // (and one on neither team) rounds the roster out.
        let mut rows = [RosterRow::default(); MAX_CLIENTS];
        let live = |team: i32, instance: u8| RosterRow {
            connected: true,
            team,
            instance,
        };
        rows[0] = live(TEAM_RED, MAIN_MATCH);
        rows[1] = live(TEAM_RED, MAIN_MATCH);
        rows[2] = live(TEAM_BLUE, MAIN_MATCH);
        rows[3] = live(TEAM_RED, 1);
        rows[4] = live(TEAM_BLUE, 1);
        rows[5] = live(TEAM_BLUE, 1);
        rows[6] = live(crate::sdk::TEAM_FREE, MAIN_MATCH);
        // A client joining main (slot 7) is censused against main alone.
        assert_eq!(count_instance_team(7, MAIN_MATCH, &rows, TEAM_RED), 2);
        assert_eq!(count_instance_team(7, MAIN_MATCH, &rows, TEAM_BLUE), 1);
        // A client joining instance 1 is censused against instance 1 alone.
        assert_eq!(count_instance_team(7, 1, &rows, TEAM_RED), 1);
        assert_eq!(count_instance_team(7, 1, &rows, TEAM_BLUE), 2);
        // The joining client itself is skipped, like the pristine count.
        assert_eq!(count_instance_team(0, MAIN_MATCH, &rows, TEAM_RED), 1);
        // A disconnected slot is not censused.
        rows[3].connected = false;
        assert_eq!(count_instance_team(7, 1, &rows, TEAM_RED), 0);
    }

    #[test]
    fn match_team_counts_groups_playing_clients_by_match() {
        let mut rows = [RosterRow::default(); MAX_CLIENTS];
        let live = |team: i32, instance: u8| RosterRow {
            connected: true,
            team,
            instance,
        };
        rows[0] = live(TEAM_RED, MAIN_MATCH);
        rows[1] = live(TEAM_BLUE, MAIN_MATCH);
        rows[2] = live(TEAM_RED, 1);
        rows[3] = live(TEAM_RED, 1);
        rows[4] = live(TEAM_BLUE, 1);
        // Spectators and connecting/disconnected slots are not a team size.
        rows[5] = live(crate::sdk::TEAM_SPECTATOR, MAIN_MATCH);
        rows[6] = live(TEAM_RED, MAIN_MATCH);
        rows[6].connected = false;
        // A stale assignment to an inactive slot does not invent a match.
        rows[7] = live(TEAM_RED, 2);
        let mut active = [false; TOTAL_MATCH_SLOTS];
        active[MAIN_MATCH as usize] = true;
        active[1] = true;
        let counts = count_match_teams(&rows, &active);
        assert_eq!(counts[MAIN_MATCH as usize], (1, 1));
        assert_eq!(counts[1], (2, 1));
        assert_eq!(counts[2], (0, 0));
        // Empty slots stay empty rather than inheriting a neighbour.
        assert_eq!(counts[3], (0, 0));
    }

    /// `/team red` from a spectator watching another instance: the move goes to
    /// the watched game, never to the match the client is assigned to. Main is
    /// accepted as a destination (a promoted game keeps its own identity), and
    /// a created match is checked with the same active/ending/full rules an
    /// instance move applies.
    #[test]
    fn a_spectated_join_travels_to_the_watched_instance() {
        // Already there: no move, the game's own join path runs.
        assert_eq!(
            spectated_join(2, 2, 0, true, false, 0, 12),
            SpectatedJoin::Same
        );
        // Spectating TFFA 2 from another match: travel there under its own id.
        assert_eq!(
            spectated_join(0, 2, 0, true, false, 1, 12),
            SpectatedJoin::Travel {
                runtime: 2,
                identity: 2
            }
        );
        // Watching main from a created match: back to main.
        assert_eq!(
            spectated_join(3, MAIN_MATCH, 0, true, false, 0, 12),
            SpectatedJoin::Travel {
                runtime: MAIN_MATCH,
                identity: MAIN_MATCH
            }
        );
        // Watching a promoted game in the main slot: runtime 0, identity 5.
        assert_eq!(
            spectated_join(3, MAIN_MATCH, 5, true, false, 0, 12),
            SpectatedJoin::Travel {
                runtime: MAIN_MATCH,
                identity: 5
            }
        );
        // Main is never refused for the rules that only guard created slots.
        assert_eq!(
            spectated_join(1, MAIN_MATCH, 0, false, true, 99, 12),
            SpectatedJoin::Travel {
                runtime: MAIN_MATCH,
                identity: MAIN_MATCH
            }
        );
        // Created match rules.
        assert_eq!(
            spectated_join(0, 2, 0, false, false, 0, 12),
            SpectatedJoin::NotActive
        );
        assert_eq!(
            spectated_join(0, 2, 0, true, true, 0, 12),
            SpectatedJoin::Ending
        );
        assert_eq!(
            spectated_join(0, 2, 0, true, false, 12, 12),
            SpectatedJoin::Full
        );
        assert_eq!(
            spectated_join(0, 2, 0, true, false, 11, 12),
            SpectatedJoin::Travel {
                runtime: 2,
                identity: 2
            }
        );
    }

    /// Requirement: spectating a player of TFFA 1 makes the spectator a member
    /// of TFFA 1, and spectating a player of TFFA 0 moves that membership back
    /// to TFFA 0. The same decision is what the frame pass applies; free roam
    /// keeps the last assignment because only a follow change moves it.
    #[test]
    fn following_binds_the_spectator_to_the_watched_instance() {
        // Main (0) -> TFFA 1.
        assert_eq!(
            follow_adoption(0, 0, 1, 0, true, false, 1, 12),
            Some((1, 1))
        );
        // TFFA 1 -> main (0).
        assert_eq!(
            follow_adoption(1, 1, 0, 0, true, false, 1, 12),
            Some((0, 0))
        );
        // Already in the watched instance: following again changes nothing and
        // must not reset anything.
        assert_eq!(follow_adoption(1, 1, 1, 0, true, false, 1, 12), None);
        assert_eq!(follow_adoption(0, 0, 0, 0, true, false, 1, 12), None);
        // Main hosts a promoted game identity 5: following its player keeps the
        // runtime main slot but binds the identity to 5.
        assert_eq!(
            follow_adoption(0, 0, 0, 5, true, false, 1, 12),
            Some((0, 5))
        );
        assert_eq!(follow_adoption(0, 5, 0, 5, true, false, 1, 12), None);
        // A followed created match must be live, not ending/in intermission,
        // and not already full. Following still shows it through
        // `effective_match`, but does not make the spectator a member.
        assert_eq!(follow_adoption(0, 0, 1, 0, false, false, 1, 12), None);
        assert_eq!(follow_adoption(0, 0, 1, 0, true, true, 1, 12), None);
        assert_eq!(follow_adoption(0, 0, 1, 0, true, false, 12, 12), None);
        assert_eq!(
            follow_adoption(0, 0, 1, 0, true, false, 11, 12),
            Some((1, 1))
        );
    }

    /// Requirement: a TFFA instance with nobody playing is deleted, and the
    /// people spectating it return to TFFA 0. Main is never reported for
    /// closure.
    #[test]
    fn an_empty_instance_returns_its_following_spectators_to_main() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[1].active = true;
        matches[1].red = 2;
        matches[1].blue = 1;

        // Two followers were bound to TFFA 1 by the follow pass; nobody is
        // playing there any more (the last player went spectator/disconnected).
        let mut client_match = [MAIN_MATCH; MAX_CLIENTS];
        let mut home = [MAIN_MATCH; MAX_CLIENTS];
        let mut score = [0i32; MAX_CLIENTS];
        client_match[2] = 1;
        home[2] = 1;
        client_match[3] = 1;
        home[3] = 1;
        let playing = [false; MAX_CLIENTS];

        assert_eq!(
            empty_created_matches(&matches, &client_match, &playing),
            vec![1]
        );
        let mut pass_ok = [MAIN_MATCH; MAX_CLIENTS];
        pass_ok[2] = 1;
        let moved = close_instance_state(
            &mut matches,
            &mut client_match,
            &mut home,
            &mut pass_ok,
            &mut score,
            1,
        );
        assert_eq!(moved, vec![2, 3]);
        assert!(!matches[1].active);
        assert!(matches[MAIN_MATCH as usize].active);
        // The followers are back in TFFA 0, runtime and identity.
        assert_eq!(client_match[2], MAIN_MATCH);
        assert_eq!(home[2], MAIN_MATCH);
        assert_eq!(client_match[3], MAIN_MATCH);
        assert_eq!(home[3], MAIN_MATCH);
    }

    /// Only a playing-team request is a join; every other `team` request keeps
    /// its pristine meaning (spectator/follow/scoreboard must not move the
    /// client between instances).
    #[test]
    fn only_a_playing_team_request_is_a_join() {
        assert_eq!(join_team_arg(b"red"), Some(c"red"));
        assert_eq!(join_team_arg(b"RED"), Some(c"red"));
        assert_eq!(join_team_arg(b"r"), Some(c"red"));
        assert_eq!(join_team_arg(b"blue"), Some(c"blue"));
        assert_eq!(join_team_arg(b"B"), Some(c"blue"));
        // The game's auto-pick (`PickTeam` within the instance).
        assert_eq!(join_team_arg(b"free"), Some(c"free"));
        assert_eq!(join_team_arg(b"F"), Some(c"free"));
        assert_eq!(join_team_arg(b"spectator"), None);
        assert_eq!(join_team_arg(b"s"), None);
        assert_eq!(join_team_arg(b"score"), None);
        assert_eq!(join_team_arg(b"follow1"), None);
        assert_eq!(join_team_arg(b""), None);
    }

    /// Passwords are exact, case-sensitive and never empty: an open match has
    /// no password to give.
    #[test]
    fn passwords_are_exact_and_case_sensitive() {
        let mut m = state::TffaMatch::default();
        assert!(!m.has_password());
        assert!(!m.password_matches(b""));
        assert!(m.set_password(b"OpenSesame"));
        assert!(m.has_password());
        assert!(m.password_matches(b"OpenSesame"));
        assert!(!m.password_matches(b"opensesame"));
        assert!(!m.password_matches(b"OpenSesame "));
        assert!(!m.password_matches(b"Open"));
        // Too long for the storage: refused, the previous password is kept.
        assert!(!m.set_password(&[b'x'; MAX_TFFA_PASSWORD + 1]));
        assert!(m.password_matches(b"OpenSesame"));
        m.clear_password();
        assert!(!m.has_password());
        assert!(!m.password_matches(b"OpenSesame"));
    }

    /// Protection gates *playing*, not membership: a client in a protected
    /// match may spectate without the password, an authorisation for another id
    /// does not count, and a protected game promoted into the main slot is
    /// checked under its own identity. A password registered with
    /// `tffa_password` (D-034) opens the match it matches, with no id needed.
    #[test]
    fn a_protected_match_refuses_play_until_its_password_is_given() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[1].active = true;
        assert!(matches[1].set_password(b"swordfish"));
        matches[2].active = true;

        let mut client_match = [MAIN_MATCH; MAX_CLIENTS];
        let mut pass_ok = [MAIN_MATCH; MAX_CLIENTS];
        let mut given = [[0u8; MAX_TFFA_PASSWORD]; MAX_CLIENTS];
        let mut given_len = [0u8; MAX_CLIENTS];
        client_match[2] = 1;

        // Spectator of the protected match: still a member (snapshots, scores,
        // chat) but not allowed to join a team.
        assert!(!password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        // Main stays open.
        assert!(password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            3
        ));
        // A match creator's authorisation unlocks the match; another id's
        // authorisation does not.
        pass_ok[2] = 1;
        assert!(password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        pass_ok[2] = 2;
        assert!(!password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        // A registered password opens the same match (the `tffa_password`
        // path): exact, case-sensitive, and an empty registration opens
        // nothing.
        given[2][..9].copy_from_slice(b"swordfish");
        given_len[2] = 9;
        assert!(password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        given[2][..9].copy_from_slice(b"Swordfish");
        assert!(!password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        given_len[2] = 0;
        assert!(!password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        // A registration for one match does not open another.
        given[2][..9].copy_from_slice(b"swordfish");
        given_len[2] = 9;
        client_match[2] = 2;
        assert!(password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        client_match[2] = 1;
        assert!(password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        // An open created match needs nothing.
        client_match[2] = 2;
        pass_ok[2] = MAIN_MATCH;
        given_len[2] = 0;
        assert!(password_cleared(
            &matches,
            &client_match,
            MAIN_MATCH,
            &pass_ok,
            &given,
            &given_len,
            2
        ));
        // Identity 1 promoted into the main slot: a fresh main client cannot
        // join its teams for free, but its registered password opens it.
        assert!(!password_cleared(
            &matches,
            &client_match,
            1,
            &pass_ok,
            &given,
            &given_len,
            4
        ));
        given[4][..9].copy_from_slice(b"swordfish");
        given_len[4] = 9;
        assert!(password_cleared(
            &matches,
            &client_match,
            1,
            &pass_ok,
            &given,
            &given_len,
            4
        ));
        pass_ok[4] = 1;
        assert!(password_cleared(
            &matches,
            &client_match,
            1,
            &pass_ok,
            &given,
            &given_len,
            4
        ));
        // `slot_identity` maps main to the promoted game and a created slot to
        // itself.
        assert_eq!(slot_identity(MAIN_MATCH, MAIN_MATCH), MAIN_MATCH);
        assert_eq!(slot_identity(1, MAIN_MATCH), 1);
        assert_eq!(slot_identity(1, 3), 3);
    }

    /// The gate tells a missing registration apart from a wrong one, so the
    /// refusal text can say the password is invalid instead of asking for one
    /// the client already gave.
    #[test]
    fn the_password_gate_reports_missing_versus_wrong() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[1].active = true;
        assert!(matches[1].set_password(b"swordfish"));

        let mut client_match = [MAIN_MATCH; MAX_CLIENTS];
        client_match[2] = 1;
        let mut pass_ok = [MAIN_MATCH; MAX_CLIENTS];
        let mut given = [[0u8; MAX_TFFA_PASSWORD]; MAX_CLIENTS];
        let mut given_len = [0u8; MAX_CLIENTS];

        assert_eq!(
            password_denial(
                &matches,
                &client_match,
                MAIN_MATCH,
                &pass_ok,
                &given,
                &given_len,
                2
            ),
            Some(PasswordDenial::Missing)
        );
        assert!(
            password_denial_text(Some(PasswordDenial::Missing))
                .contains("use tffa_password <password>")
        );

        // A registered password that is not this match's is reported as
        // wrong, not as missing.
        given[2][..5].copy_from_slice(b"wrong");
        given_len[2] = 5;
        assert_eq!(
            password_denial(
                &matches,
                &client_match,
                MAIN_MATCH,
                &pass_ok,
                &given,
                &given_len,
                2
            ),
            Some(PasswordDenial::Wrong)
        );
        let text = password_denial_text(Some(PasswordDenial::Wrong));
        assert!(text.contains("Wrong password"), "{text}");
        assert!(text.contains("tffa_password"), "{text}");
        assert!(text.contains("/team red|blue"), "{text}");

        // The right registration passes, and an existing authorisation (the
        // creator) is not invalidated by a later wrong registration.
        given[2][..9].copy_from_slice(b"swordfish");
        given_len[2] = 9;
        assert_eq!(
            password_denial(
                &matches,
                &client_match,
                MAIN_MATCH,
                &pass_ok,
                &given,
                &given_len,
                2
            ),
            None
        );
        pass_ok[2] = 1;
        given[2][..5].copy_from_slice(b"wrong");
        given_len[2] = 5;
        assert_eq!(
            password_denial(
                &matches,
                &client_match,
                MAIN_MATCH,
                &pass_ok,
                &given,
                &given_len,
                2
            ),
            None
        );
    }

    /// `tffa_password` stores one exact password per client (D-034): it
    /// replaces the previous one, and a too-long argument changes nothing.
    #[test]
    fn tffa_password_is_stored_per_client_and_never_truncated() {
        let mut t = state::TffaState::default();
        assert!(store_client_password(&mut t, 3, b"hunter2"));
        assert_eq!(
            client_password(&t.pass_given, &t.pass_given_len, 3),
            b"hunter2"
        );
        assert!(store_client_password(&mut t, 3, b"second"));
        assert_eq!(
            client_password(&t.pass_given, &t.pass_given_len, 3),
            b"second"
        );
        // Another client's registration is separate.
        assert_eq!(client_password(&t.pass_given, &t.pass_given_len, 4), b"");
        assert!(store_client_password(&mut t, 4, b"pw"));
        assert_eq!(client_password(&t.pass_given, &t.pass_given_len, 4), b"pw");
        // Too long: refused, the previous password is kept.
        assert!(!store_client_password(
            &mut t,
            3,
            &[b'x'; MAX_TFFA_PASSWORD + 1]
        ));
        assert_eq!(
            client_password(&t.pass_given, &t.pass_given_len, 3),
            b"second"
        );
        // Out-of-range slots are refused.
        assert!(!store_client_password(&mut t, MAX_CLIENTS, b"pw"));
    }

    /// The verbose client-command log must never contain a match password.
    #[test]
    fn client_command_logging_redacts_password_arguments() {
        assert_eq!(
            redact_client_command(b"tffa_create hunter2"),
            &b"tffa_create ***"[..]
        );
        assert_eq!(
            redact_client_command(b"tffa_password hunter2"),
            &b"tffa_password ***"[..]
        );
        // Tokenisation matches the engine's `Cmd_TokenizeString`: the original
        // separators survive in the log line, and a quoted password (which may
        // contain spaces) is redacted as a whole.
        assert_eq!(
            redact_client_command(b"tffa_password\t\thunter2"),
            &b"tffa_password\t\t***"[..]
        );
        assert_eq!(
            redact_client_command(b"tffa_create \"my pass\""),
            &b"tffa_create ***"[..]
        );
        assert_eq!(
            redact_client_command(b"tffa_password \"my pass\" // note"),
            &b"tffa_password *** // note"[..]
        );
        // A comment can even swallow the argument, and then nothing is secret.
        assert_eq!(
            redact_client_command(b"tffa_create // hunter2"),
            &b"tffa_create // hunter2"[..]
        );
        // No password argument: unchanged, and no marker is invented.
        assert_eq!(redact_client_command(b"tffa_create"), &b"tffa_create"[..]);
        assert_eq!(
            redact_client_command(b"tffa_password"),
            &b"tffa_password"[..]
        );
        // Other commands are left alone, byte for byte (no UTF-8 assumption).
        assert_eq!(
            redact_client_command(b"say_team hunter2"),
            &b"say_team hunter2"[..]
        );
        assert_eq!(redact_client_command(&[0xff, 0xfe]), &[0xff, 0xfe]);
    }

    /// A `map_restart` keeps a protected match's password; a slot dropped by a
    /// lowered limit (or a full map change) loses it, so its next match starts
    /// open unless it sets its own.
    #[test]
    fn a_map_restart_keeps_a_matches_password_and_a_dropped_match_loses_it() {
        let mut t = state::TffaState::default();
        t.matches[1].active = true;
        assert!(t.matches[1].set_password(b"pw-one"));
        t.matches[3].active = true;
        assert!(t.matches[3].set_password(b"pw-three"));
        t.client_match[5] = 1;
        t.home[5] = 1;
        t.pass_ok[5] = 1;
        assert!(store_client_password(&mut t, 5, b"pw-one"));

        reset_round_state(&mut t, true, 2);
        assert!(t.matches[1].active);
        assert!(t.matches[1].password_matches(b"pw-one"));
        assert_eq!(t.pass_ok[5], 1);
        // The client's registered password is their own and survives too.
        assert_eq!(
            client_password(&t.pass_given, &t.pass_given_len, 5),
            b"pw-one"
        );
        // Slot 3 is above the live limit: the id is gone with its password.
        assert!(!t.matches[3].active);
        assert!(!t.matches[3].has_password());

        let mut t = state::TffaState::default();
        t.matches[1].active = true;
        assert!(t.matches[1].set_password(b"pw-one"));
        t.pass_ok[5] = 1;
        assert!(store_client_password(&mut t, 5, b"pw-one"));
        reset_round_state(&mut t, false, 8);
        assert!(!t.matches[1].has_password());
        assert_eq!(t.pass_ok[5], MAIN_MATCH);
        // A full map change drops the clients' registrations with the overlay.
        assert_eq!(client_password(&t.pass_given, &t.pass_given_len, 5), b"");
    }

    /// Reported bug: on a 32-slot server with 3 connected players, a match's
    /// player count read 32 in main because every free slot defaults to
    /// `MAIN_MATCH`. Counts are censused over connected clients only.
    #[test]
    fn match_size_counts_only_connected_members() {
        // 29 free slots keep the default `MAIN_MATCH`; only 3 are connected.
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        let mut connected = [false; MAX_CLIENTS];
        for c in connected.iter_mut().take(3) {
            *c = true;
        }
        // Instance 1: two connected members, plus a disconnected stale slot.
        table[3] = 1;
        table[4] = 1;
        table[5] = 1;
        connected[3] = true;
        connected[4] = true;

        assert_eq!(counted_match_size(MAIN_MATCH, &table, &connected), 3);
        assert_eq!(counted_match_size(1, &table, &connected), 2);

        // Exact reported shape: 32 slots, 3 connected, nothing else.
        let table = [MAIN_MATCH; MAX_CLIENTS];
        let mut connected = [false; MAX_CLIENTS];
        for c in connected.iter_mut().take(3) {
            *c = true;
        }
        assert_eq!(counted_match_size(MAIN_MATCH, &table, &connected), 3);
    }

    #[test]
    fn creator_joins_the_smaller_side_red_on_a_tie() {
        // A freshly created slot is 0-0, so its creator starts red.
        assert_eq!(create_team(0, 0), TEAM_RED);
        assert_eq!(create_team(2, 2), TEAM_RED);
        // Later creations keep the sides balanced (the smaller side wins).
        assert_eq!(create_team(0, 1), TEAM_RED);
        assert_eq!(create_team(1, 0), TEAM_BLUE);
        assert_eq!(team_name(TEAM_RED).to_bytes(), b"red");
        assert_eq!(team_name(TEAM_BLUE).to_bytes(), b"blue");
    }

    /// A created match with nobody in game (only spectators, or no members)
    /// is reported for closure; main is implicit and never closes.
    #[test]
    fn empty_created_matches_close_but_main_stays() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[1].active = true;
        matches[1].red = 3;
        matches[1].blue = 2;
        matches[2].active = true; // spectator only
        matches[3].active = true; // no member at all
        matches[4].active = false; // already closed

        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        let mut playing = [false; MAX_CLIENTS];
        // Main has one player; match 1 has one player; match 2 has only a
        // spectator assigned.
        playing[0] = true;
        table[1] = 1;
        playing[1] = true;
        table[2] = 2;

        assert_eq!(
            empty_created_matches(&matches, &table, &playing),
            vec![2, 3]
        );

        // Main keeps running even when everyone there is a spectator.
        playing[0] = false;
        assert_eq!(
            empty_created_matches(&matches, &table, &playing),
            vec![2, 3]
        );
    }

    /// Requested: joining another TFFA instance starts the mover's
    /// `proxy_sv_enableEndGameStats` sheet from zero — no kills, deaths or
    /// damage carried over, in either direction — and the scoreboard's
    /// per-match score copy starts at zero. The spectated-instance move
    /// performs this through `assign_client_instance` (`reset_client_stats` +
    /// assignment).
    #[test]
    fn joining_another_instance_resets_end_game_stats() {
        use crate::state::{ClientEntry, GameStats};
        let mut client_match = [MAIN_MATCH; MAX_CLIENTS];
        let mut home = [MAIN_MATCH; MAX_CLIENTS];
        let mut player_score = [0i32; MAX_CLIENTS];
        let mut clients = [ClientEntry::default(); MAX_CLIENTS];
        let me = 3usize;
        let opponent = 0usize;
        let other = 5usize;

        // I am leaving match 1 for match 2 and already have a per-match score.
        client_match[me] = 1;
        home[me] = 1;
        player_score[me] = 12;

        // My row: what I did to opponents. My column: what they did to me.
        clients[me].game_stats[opponent] = GameStats {
            killed: 4,
            killed_by: 2,
            damages_given: 210,
            damages_taken: 90,
        };
        clients[opponent].game_stats[me] = GameStats {
            killed: 2,
            killed_by: 4,
            damages_given: 90,
            damages_taken: 210,
        };
        clients[me].game_stats[other] = GameStats {
            killed: 1,
            killed_by: 0,
            damages_given: 50,
            damages_taken: 0,
        };
        clients[other].game_stats[me] = GameStats {
            killed: 0,
            killed_by: 1,
            damages_given: 0,
            damages_taken: 50,
        };
        // Stats between two other players, and another player's own team
        // counters, must survive my move.
        clients[opponent].game_stats[other] = GameStats {
            killed: 7,
            killed_by: 6,
            damages_given: 42,
            damages_taken: 24,
        };
        clients[opponent].team_kills = 5;
        // My team counters are match-local too.
        clients[me].team_kills = 3;
        clients[me].team_killed = 2;
        clients[me].team_damages_given = 300;
        clients[me].team_damages_taken = 120;

        assign_client_instance(
            &mut client_match,
            &mut home,
            &mut player_score,
            &mut clients,
            me as c_int,
            2,
        );

        // The move itself: new instance and identity, per-match score copy reset.
        assert_eq!(client_match[me], 2);
        assert_eq!(home[me], 2);
        assert_eq!(player_score[me], 0);
        // Neither my row nor my column keeps a kill, death or damage point.
        for slot in 0..MAX_CLIENTS {
            let row = clients[me].game_stats[slot];
            assert_eq!(
                (
                    row.killed,
                    row.killed_by,
                    row.damages_given,
                    row.damages_taken
                ),
                (0, 0, 0, 0),
                "my row vs slot {slot} survived the move"
            );
            let column = clients[slot].game_stats[me];
            assert_eq!(
                (
                    column.killed,
                    column.killed_by,
                    column.damages_given,
                    column.damages_taken
                ),
                (0, 0, 0, 0),
                "slot {slot}'s record of me survived the move"
            );
        }
        assert_eq!(
            (
                clients[me].team_kills,
                clients[me].team_killed,
                clients[me].team_damages_given,
                clients[me].team_damages_taken
            ),
            (0, 0, 0, 0)
        );

        // Other players' mutual stats and their own team counters are intact.
        let kept = clients[opponent].game_stats[other];
        assert_eq!(
            (
                kept.killed,
                kept.killed_by,
                kept.damages_given,
                kept.damages_taken
            ),
            (7, 6, 42, 24)
        );
        assert_eq!(clients[opponent].team_kills, 5);
    }

    /// The game-side half of the same move: `PERS_SCORE`/`PERS_KILLED` (the
    /// final K/D columns) are zeroed, and nothing around them is touched.
    #[test]
    fn joining_another_instance_resets_game_score_and_deaths() {
        use crate::sdk::{OFFSET_GCLIENT_PS, OFFSET_PS_PERSISTANT, PERS_KILLED, PERS_SCORE};
        let score_at = OFFSET_GCLIENT_PS + OFFSET_PS_PERSISTANT + PERS_SCORE * 4;
        let killed_at = OFFSET_GCLIENT_PS + OFFSET_PS_PERSISTANT + PERS_KILLED * 4;
        let end = score_at.max(killed_at) + 4;
        let mut client = vec![0x5au8; end];
        let base = client.as_mut_ptr() as usize;
        // SAFETY: the scratch buffer covers both persistant slots.
        unsafe {
            write_i32(base + score_at, 9);
            write_i32(base + killed_at, 4);
            reset_game_scores_at(base);
        }

        // SAFETY: the same scratch buffer, still alive and not aliased.
        unsafe {
            assert_eq!(read_i32(base + score_at), 0);
            assert_eq!(read_i32(base + killed_at), 0);
        }
        for (i, byte) in client.iter().enumerate() {
            if (score_at..score_at + 4).contains(&i) || (killed_at..killed_at + 4).contains(&i) {
                continue;
            }
            assert_eq!(*byte, 0x5a, "reset touched byte {i}");
        }
    }

    /// Only a non-zero → zero flip of `proxy_parallel_tffas_enable` shuts the
    /// matches down: turning it on, leaving it on/off, and the frames after a disable
    /// all stay quiet (a repeated shutdown would re-send every message and
    /// reset the overlay every frame).
    #[test]
    fn disable_edge_only_fires_on_a_nonzero_to_zero_flip() {
        let mut latched = false;
        // Off at start and still off: nothing to close.
        assert!(!enable_turned_off(&mut latched, false));
        // Turning the feature on is not a disable...
        assert!(!enable_turned_off(&mut latched, true));
        assert!(!enable_turned_off(&mut latched, true));
        // ...turning it off is exactly one...
        assert!(enable_turned_off(&mut latched, false));
        // ...and the next frame must not repeat it.
        assert!(!enable_turned_off(&mut latched, false));
        // A later re-enable/disable shuts down again.
        assert!(!enable_turned_off(&mut latched, true));
        assert!(enable_turned_off(&mut latched, false));
    }

    /// D-035 mid-map enable: main was seeded with the server's globals while
    /// the feature was off; switching it on drops that seed (and any end it
    /// queued) so main does not time out like the server ceiling did.
    #[test]
    fn enabling_parallel_tffa_drops_mains_inherited_limits() {
        let mut t = state::TffaState::default();
        let main = &mut t.matches[MAIN_MATCH as usize];
        main.active = true;
        main.frag_limit = 30;
        main.time_limit = 15;
        main.base_frag_limit = 30;
        main.base_time_limit = 15;
        main.end_queued_at = 12_345;
        main.team_rule = Some(crate::rules::Rule {
            size: 2,
            time_limit: Some(5),
            frag_limit: Some(50),
            capture_limit: None,
        });

        reset_main_limits_for_parallel_tffa(&mut t);

        let main = &t.matches[MAIN_MATCH as usize];
        assert_eq!((main.frag_limit, main.time_limit), (0, 0));
        assert_eq!((main.base_frag_limit, main.base_time_limit), (0, 0));
        assert_eq!(main.end_queued_at, 0);
        // A stale applied rule is cleared so the per-frame reconciler re-applies
        // it instead of believing main already has it.
        assert_eq!(main.team_rule, None);
        // The slot itself stays the running main game.
        assert!(main.active);
    }

    /// A disable closes every created match (active slots only) and leaves the
    /// main game standing with its own tallies, while the closed instances'
    /// members come back to main with clean per-match stats.
    #[test]
    fn a_disable_closes_every_created_match_but_main() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize] = state::TffaMatch {
            active: true,
            red: 5,
            blue: 3,
            ..Default::default()
        };
        matches[1] = state::TffaMatch {
            active: true,
            red: 2,
            blue: 1,
            ..Default::default()
        };
        matches[4] = state::TffaMatch {
            active: true,
            red: 0,
            blue: 0,
            ..Default::default()
        };
        // A slot above a lowered `proxy_parallel_tffas_maxMatches` is still an
        // open match: a disable closes it like any other (only `map_restart`'s carry
        // applies the limit).
        matches[TOTAL_MATCH_SLOTS - 1].active = true;
        assert!(matches[1].set_password(b"hunter2"));
        // An inactive slot stays out of the sweep (and main is never one).
        assert_eq!(
            created_matches_to_close(&matches),
            vec![1, 4, TOTAL_MATCH_SLOTS as u8 - 1]
        );

        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[0] = 1;
        table[7] = 4;
        table[9] = TOTAL_MATCH_SLOTS as u8 - 1;
        let mut score = [0i32; MAX_CLIENTS];
        score[0] = 9;
        score[7] = 2;
        score[9] = 4;
        let mut home = [MAIN_MATCH; MAX_CLIENTS];
        home[0] = 1;
        home[7] = 4;
        home[9] = TOTAL_MATCH_SLOTS as u8 - 1;
        let mut pass_ok = [MAIN_MATCH; MAX_CLIENTS];
        pass_ok[0] = 1;
        pass_ok[7] = 4;
        for id in created_matches_to_close(&matches) {
            close_instance_state(
                &mut matches,
                &mut table,
                &mut home,
                &mut pass_ok,
                &mut score,
                id,
            );
        }
        // Closing an id drops everyone's authorisation to it, and its
        // protection dies with it.
        assert_eq!(pass_ok[0], MAIN_MATCH);
        assert_eq!(pass_ok[7], MAIN_MATCH);
        assert!(!matches[1].has_password());
        assert!(matches[MAIN_MATCH as usize].active);
        assert_eq!(
            (
                matches[MAIN_MATCH as usize].red,
                matches[MAIN_MATCH as usize].blue
            ),
            (5, 3)
        );
        assert!(matches.iter().skip(1).all(|m| !m.active));
        assert!(matches.iter().skip(1).all(|m| m.red == 0 && m.blue == 0));
        assert_eq!(table[0], MAIN_MATCH);
        assert_eq!(table[7], MAIN_MATCH);
        assert_eq!(table[9], MAIN_MATCH);
        assert_eq!(score[0], 0);
        assert_eq!(score[7], 0);
        assert_eq!(score[9], 0);
        // Nothing left for a second pass to close.
        assert!(created_matches_to_close(&matches).is_empty());
    }

    /// The message a member of a closed match receives explains what happened:
    /// a player is told they are spectating now and how to play again, a
    /// spectator is only told the match is gone.
    #[test]
    fn disable_notice_explains_the_spectator_move() {
        let moved = disable_notice(3, true);
        assert!(moved.starts_with("print \""));
        assert!(moved.contains("match 3"));
        assert!(moved.contains("moved to spectator"));
        assert!(moved.contains("/team red"));
        assert!(moved.ends_with("\n\""));
        let watching = disable_notice(3, false);
        assert!(watching.contains("match 3"));
        assert!(!watching.contains("moved to spectator"));
        assert!(watching.contains("main game"));
        // No quote or newline can break the `print "..."` wire format.
        for text in [moved, watching] {
            assert_eq!(text.matches('"').count(), 2);
            assert_eq!(text.matches('\n').count(), 1);
        }
    }

    /// The disable hands main's tally back to `level.teamScores` instead of
    /// leaving the neutralised `0-0`: the write lands exactly on the RED/BLUE
    /// slots the neutraliser subtracts from and touches nothing around them, so
    /// the pristine `CheckExitRules`/scoreboard/`CalculateRanks` continue from
    /// the running score.
    #[test]
    fn disable_restores_main_tally_into_the_global_scores() {
        // A `level_locals_t` scratch buffer around the three `teamScores`
        // slots (`+44` TEAM_FREE, `+48` RED, `+52` BLUE).
        let mut level = [0u8; 64];
        fn read(level: *const u8, off: usize) -> c_int {
            // SAFETY: the test buffer covers every offset it reads.
            unsafe { core::ptr::read_unaligned(level.add(off) as *const c_int) }
        }
        unsafe {
            core::ptr::write_unaligned(
                level.as_mut_ptr().add(crate::sdk::OFFSET_LEVEL_TEAM_SCORES) as *mut c_int,
                7,
            );
            core::ptr::write_unaligned(level.as_mut_ptr().add(56) as *mut c_int, 9);
            // What the overlay left: neutralised to 0-0 (D-006.3).
            write_global_team_scores(level.as_mut_ptr() as usize, 0, 0);
        }
        assert_eq!(
            read(level.as_ptr(), crate::sdk::OFFSET_LEVEL_TEAM_SCORES_RED),
            0
        );
        assert_eq!(
            read(level.as_ptr(), crate::sdk::OFFSET_LEVEL_TEAM_SCORES_BLUE),
            0
        );

        // Main was 5-3 when the admin turned the feature off.
        unsafe { write_global_team_scores(level.as_mut_ptr() as usize, 5, 3) };
        assert_eq!(
            read(level.as_ptr(), crate::sdk::OFFSET_LEVEL_TEAM_SCORES_RED),
            5
        );
        assert_eq!(
            read(level.as_ptr(), crate::sdk::OFFSET_LEVEL_TEAM_SCORES_BLUE),
            3
        );
        // Neighbouring slots are untouched (a wrong offset would clobber them).
        assert_eq!(
            read(level.as_ptr(), crate::sdk::OFFSET_LEVEL_TEAM_SCORES),
            7
        );
        assert_eq!(read(level.as_ptr(), 56), 9);
    }

    /// Closing a created instance deactivates it, resets its tallies and
    /// returns its remaining (spectating) members to main with clean stats.
    #[test]
    fn closing_an_instance_returns_its_spectators_to_main() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize] = state::TffaMatch {
            active: true,
            red: 4,
            blue: 2,
            ..Default::default()
        };
        matches[1] = state::TffaMatch {
            active: true,
            red: 3,
            blue: 1,
            ..Default::default()
        };
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[0] = 1;
        table[1] = 1;
        table[2] = MAIN_MATCH;
        let mut home = [MAIN_MATCH; MAX_CLIENTS];
        home[0] = 1;
        home[1] = 1;
        let mut score = [0i32; MAX_CLIENTS];
        score[0] = 7;
        score[1] = 2;
        score[2] = 5;

        let mut pass_ok = [MAIN_MATCH; MAX_CLIENTS];
        pass_ok[0] = 1;
        pass_ok[1] = 1;
        let moved = close_instance_state(
            &mut matches,
            &mut table,
            &mut home,
            &mut pass_ok,
            &mut score,
            1,
        );
        assert_eq!(moved, vec![0, 1]);
        assert!(!matches[1].active);
        assert_eq!((matches[1].red, matches[1].blue), (0, 0));
        // Main and another main member are untouched.
        assert!(matches[MAIN_MATCH as usize].active);
        assert_eq!(
            (
                matches[MAIN_MATCH as usize].red,
                matches[MAIN_MATCH as usize].blue
            ),
            (4, 2)
        );
        assert_eq!(table[0], MAIN_MATCH);
        assert_eq!(table[1], MAIN_MATCH);
        assert_eq!(table[2], MAIN_MATCH);
        // The id is gone, so its clients' identities return to main too.
        assert_eq!(home[0], MAIN_MATCH);
        assert_eq!(home[1], MAIN_MATCH);
        assert_eq!(score[0], 0);
        assert_eq!(score[1], 0);
        assert_eq!(score[2], 5);

        // Main is never closed through this path.
        assert!(
            close_instance_state(
                &mut matches,
                &mut table,
                &mut home,
                &mut pass_ok,
                &mut score,
                MAIN_MATCH
            )
            .is_empty()
        );
        assert!(matches[MAIN_MATCH as usize].active);
    }

    /// D-006.12: the proxy stays silent through `SV_MapRestart_f`'s settle
    /// frames, the reconnect loop and its trailing frame, and only re-arms on
    /// the frame after that (where the clients' acknowledgements have been
    /// read). The bounded fallback ends the burst if the trailing frame never
    /// arrives.
    #[test]
    fn the_restart_burst_defers_proxy_sends_until_after_the_trailing_frame() {
        let mut t = state::TffaState {
            restart_burst: true,
            ..state::TffaState::default()
        };

        // Three settle frames run before the reconnect loop: still bursting.
        for _ in 0..3 {
            advance_restart_burst_state(&mut t);
            assert!(t.restart_burst);
            assert!(!t.restart_burst_trailing);
        }
        // The reconnect loop begins clients: the next frame is the trailing one.
        t.restart_burst_connects = true;
        advance_restart_burst_state(&mut t);
        assert!(
            t.restart_burst,
            "the trailing frame is still inside the burst"
        );
        assert!(t.restart_burst_trailing);
        // The first frame after it ends the burst.
        advance_restart_burst_state(&mut t);
        assert!(!t.restart_burst);
        assert!(!t.restart_burst_connects);
        assert!(!t.restart_burst_trailing);
        assert_eq!(t.restart_burst_frames, 0);

        // A restart nobody reconnected for (empty server) ends after the
        // bounded wait, so a modified engine can never freeze the proxy.
        t.restart_burst = true;
        for _ in 0..RESTART_BURST_MAX_FRAMES {
            advance_restart_burst_state(&mut t);
        }
        assert!(!t.restart_burst);
    }

    /// A `map_restart` keeps the matches that were open and each client's
    /// instance, but starts the new round with clean tallies.
    #[test]
    fn map_restart_keeps_open_matches_and_assignments() {
        let mut t = state::TffaState::default();
        t.matches[1].active = true;
        t.matches[1].red = 4;
        t.matches[1].blue = 2;
        t.matches[3].active = true;
        t.client_match[2] = 1;
        t.client_match[5] = 3;
        t.home[2] = 1;
        t.home[5] = 3;
        t.player_score[2] = 6;
        t.cs_players_base[2] = b"\\n\\Bob\\t\\1".to_vec();

        let kept = reset_round_state(&mut t, true, MAX_MATCHES);
        assert!(kept);
        // The overlay survives...
        assert!(t.matches[1].active);
        assert!(t.matches[3].active);
        assert_eq!(t.client_match[2], 1);
        assert_eq!(t.client_match[5], 3);
        assert!(t.matches[MAIN_MATCH as usize].active);
        // ...with the round's tallies and per-player copies gone.
        assert_eq!((t.matches[1].red, t.matches[1].blue), (0, 0));
        assert_eq!(t.player_score[2], 0);
        // The last round's `CS_PLAYERS` mirrors are not current any more.
        assert!(t.cs_players_base[2].is_empty());
    }

    /// A full map change starts from main, and so does an instance above a
    /// lowered `proxy_parallel_tffas_maxMatches` even on a restart: its members
    /// cannot stay in a slot that no longer exists.
    #[test]
    fn reset_round_closes_matches_a_restart_does_not_keep() {
        let mut t = state::TffaState::default();
        t.matches[1].active = true;
        t.matches[1].red = 2;
        t.client_match[2] = 1;
        t.home[2] = 1;
        t.player_score[2] = 3;

        assert!(!reset_round_state(&mut t, false, MAX_MATCHES));
        assert!(!t.matches[1].active);
        assert_eq!((t.matches[1].red, t.matches[1].blue), (0, 0));
        assert_eq!(t.client_match[2], MAIN_MATCH);
        assert_eq!(t.home[2], MAIN_MATCH);
        assert_eq!(t.player_score[2], 0);

        let mut t = state::TffaState::default();
        t.matches[1].active = true;
        t.matches[5].active = true;
        t.client_match[2] = 5;
        t.home[2] = 5;

        assert!(reset_round_state(&mut t, true, 3));
        assert!(t.matches[1].active);
        assert!(!t.matches[5].active);
        assert_eq!(t.client_match[2], MAIN_MATCH);
        assert_eq!(t.home[2], MAIN_MATCH);
    }

    /// Only active created slots inside the live limit get their world rebuilt.
    #[test]
    fn restorable_instances_select_active_slots_inside_the_limit() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[1].active = true;
        matches[4].active = true;
        assert_eq!(restorable_instances(&matches, MAX_MATCHES), vec![1, 4]);
        // Above the live `proxy_parallel_tffas_maxMatches` (closed by the reset
        // already).
        assert_eq!(restorable_instances(&matches, 2), vec![1]);
        assert!(restorable_instances(&matches, 0).is_empty());
    }

    /// D-006.10/D-006.11: a game that ended remembers who was playing, for
    /// which team, and only for the clients whose identity is that game's —
    /// a spectator is not remembered, and neither is a client another game owns
    /// (the old main's spectator in a promoted main game).
    #[test]
    fn a_finished_match_remembers_the_teams_its_players_had() {
        let members = vec![2, 5, 7, 9];
        let teams = vec![
            TEAM_RED as u8,
            REMEMBERED_NONE,
            TEAM_BLUE as u8,
            TEAM_RED as u8,
        ];
        let mut home = [MAIN_MATCH; MAX_CLIENTS];
        home[2] = 1;
        home[5] = 1;
        home[7] = 1;
        // Client 9 belongs to another id: it is a runtime member only.
        home[9] = 3;
        let roster = roster_from_members(&members, &teams, &home, 1);
        assert_eq!(roster[2], TEAM_RED as u8);
        assert_eq!(roster[7], TEAM_BLUE as u8);
        assert_eq!(roster[5], REMEMBERED_NONE);
        assert_eq!(roster[9], REMEMBERED_NONE);
        // Out-of-range members (never in `members` in practice) are ignored.
        assert_eq!(roster.iter().filter(|t| **t != REMEMBERED_NONE).count(), 2);
    }

    /// D-006.10: a `map_restart` re-creates a finished instance from its
    /// remembered roster, puts each member back in it and schedules the team
    /// auto-join; the roster is consumed by that restart.
    #[test]
    fn a_remembered_match_is_recreated_on_a_map_restart() {
        let mut t = state::TffaState::default();
        t.matches[1].remembered[3] = TEAM_RED as u8;
        t.matches[1].remembered[4] = TEAM_BLUE as u8;
        t.client_match[3] = MAIN_MATCH;
        t.client_match[4] = MAIN_MATCH;
        t.home[3] = 1;
        t.home[4] = 1;

        let kept = reset_round_state(&mut t, true, MAX_MATCHES);
        assert!(kept);
        assert!(t.matches[1].active);
        assert_eq!(t.client_match[3], 1);
        assert_eq!(t.client_match[4], 1);
        assert_eq!(t.pending_join[3], TEAM_RED as u8);
        assert_eq!(t.pending_join[4], TEAM_BLUE as u8);
        assert_eq!(t.home[3], 1);
        assert_eq!((t.matches[1].red, t.matches[1].blue), (0, 0));
        // Applied once: the instance is now a normal active match.
        assert!(!t.matches[1].has_remembered());
        let _ = reset_round_state(&mut t, true, MAX_MATCHES);
        assert_eq!(t.pending_join[3], REMEMBERED_NONE);
    }

    /// D-006.11: a finished game's roster is stored under the game's TFFA id,
    /// not under the slot it ran in. The identity filter keeps the old main's
    /// spectators (runtime members of a promoted main game) out of the promoted
    /// game's roster, and a `REMEMBERED_NONE` entry never erases a team.
    #[test]
    fn a_finished_game_remembers_its_players_under_its_own_id() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        let mut home = [MAIN_MATCH; MAX_CLIENTS];
        // Clients 2, 3 belong to TFFA 0 (the game being replaced); client 4
        // belongs to TFFA 1 and is only a runtime member of this main game.
        home[2] = MAIN_MATCH;
        home[3] = MAIN_MATCH;
        home[4] = 1;
        home[5] = 1;

        let roster = roster_from_members(
            &[2, 3, 4],
            &[TEAM_RED as u8, TEAM_BLUE as u8, TEAM_RED as u8],
            &home,
            MAIN_MATCH,
        );
        store_return_roster(&mut matches, MAIN_MATCH, &roster);
        assert_eq!(matches[MAIN_MATCH as usize].remembered[2], TEAM_RED as u8);
        assert_eq!(matches[MAIN_MATCH as usize].remembered[3], TEAM_BLUE as u8);
        assert_eq!(
            matches[MAIN_MATCH as usize].remembered[4], REMEMBERED_NONE,
            "another id's client must not join this roster"
        );

        // The promoted game's roster goes to its own (created) slot.
        let promoted = roster_from_members(
            &[2, 4, 5],
            &[TEAM_BLUE as u8, TEAM_RED as u8, TEAM_BLUE as u8],
            &home,
            1,
        );
        store_return_roster(&mut matches, 1, &promoted);
        assert_eq!(matches[1].remembered[4], TEAM_RED as u8);
        assert_eq!(matches[1].remembered[5], TEAM_BLUE as u8);
        assert_eq!(matches[1].remembered[2], REMEMBERED_NONE);
        // Merging keeps an earlier entry for the same client.
        let later = roster_from_members(&[4], &[REMEMBERED_NONE], &home, 1);
        store_return_roster(&mut matches, 1, &later);
        assert_eq!(matches[1].remembered[4], TEAM_RED as u8);
        // Main's roster is untouched by the promoted id's capture.
        assert_eq!(matches[MAIN_MATCH as usize].remembered[2], TEAM_RED as u8);
    }

    /// D-006.11 (the reported bug): TFFA 0 finishes, TFFA 1 is promoted into
    /// main and finishes too. The restart puts each original group back in its
    /// own id — TFFA 0 in slot 0, TFFA 1 in slot 1 — with its own team.
    #[test]
    fn a_promoted_game_returns_to_its_own_id_on_a_map_restart() {
        let mut t = state::TffaState::default();
        // Runtime end state: everyone is assigned to main; TFFA 0's players are
        // spectators remembered in slot 0, TFFA 1's players are remembered in
        // slot 1, and main is running TFFA 1's identity.
        t.matches[MAIN_MATCH as usize].remembered[2] = TEAM_RED as u8;
        t.matches[MAIN_MATCH as usize].remembered[3] = TEAM_BLUE as u8;
        t.matches[1].remembered[4] = TEAM_RED as u8;
        t.matches[1].remembered[5] = TEAM_BLUE as u8;
        t.client_match = [MAIN_MATCH; MAX_CLIENTS];
        t.home[2] = MAIN_MATCH;
        t.home[3] = MAIN_MATCH;
        t.home[4] = 1;
        t.home[5] = 1;
        t.main_origin = 1;

        assert!(reset_round_state(&mut t, true, MAX_MATCHES));
        // Two groups, two ids.
        assert_eq!(t.client_match[2], MAIN_MATCH);
        assert_eq!(t.client_match[3], MAIN_MATCH);
        assert_eq!(t.client_match[4], 1);
        assert_eq!(t.client_match[5], 1);
        assert!(t.matches[1].active);
        assert_eq!(t.pending_join[2], TEAM_RED as u8);
        assert_eq!(t.pending_join[3], TEAM_BLUE as u8);
        assert_eq!(t.pending_join[4], TEAM_RED as u8);
        assert_eq!(t.pending_join[5], TEAM_BLUE as u8);
        // Main hosts its own game again; the promoted game is back in its slot.
        assert_eq!(t.main_origin, MAIN_MATCH);
        assert!(!t.matches[1].has_remembered());
        assert!(!t.matches[MAIN_MATCH as usize].has_remembered());
    }

    /// D-006.11: a promoted game that is still being played (no finished
    /// roster) also returns to its own id; its players keep their session team.
    #[test]
    fn a_live_promoted_game_returns_to_its_own_id() {
        let mut t = state::TffaState::default();
        // TFFA 1 was promoted (its slot inactive), its players are runtime
        // members of main; TFFA 0 finished earlier and waits in main.
        t.home[4] = 1;
        t.home[5] = 1;
        t.client_match[4] = MAIN_MATCH;
        t.client_match[5] = MAIN_MATCH;
        t.matches[MAIN_MATCH as usize].remembered[2] = TEAM_RED as u8;
        t.home[2] = MAIN_MATCH;
        t.main_origin = 1;

        assert!(reset_round_state(&mut t, true, MAX_MATCHES));
        assert!(t.matches[1].active);
        assert_eq!(t.client_match[4], 1);
        assert_eq!(t.client_match[5], 1);
        // A still-playing client keeps the team the base game restores.
        assert_eq!(t.pending_join[4], REMEMBERED_NONE);
        assert_eq!(t.pending_join[5], REMEMBERED_NONE);
        // The finished TFFA 0 group is in main.
        assert_eq!(t.client_match[2], MAIN_MATCH);
        assert_eq!(t.pending_join[2], TEAM_RED as u8);
    }

    /// D-006.11: main's (identity 0) return roster is consumed by a
    /// `map_restart` — each client auto-joins its old team in main, main stays
    /// open — and dropped by a full map change.
    #[test]
    fn main_finishers_come_back_on_their_teams_after_a_map_restart() {
        let mut t = state::TffaState::default();
        t.matches[MAIN_MATCH as usize].remembered[2] = TEAM_RED as u8;
        t.matches[MAIN_MATCH as usize].remembered[3] = TEAM_BLUE as u8;

        let _ = reset_round_state(&mut t, true, MAX_MATCHES);
        assert!(t.matches[MAIN_MATCH as usize].active);
        assert!(!t.matches[MAIN_MATCH as usize].has_remembered());
        assert_eq!(t.client_match[2], MAIN_MATCH);
        assert_eq!(t.client_match[3], MAIN_MATCH);
        assert_eq!(t.pending_join[2], TEAM_RED as u8);
        assert_eq!(t.pending_join[3], TEAM_BLUE as u8);
        // Consumed once: a second restart has nothing left to apply.
        let _ = reset_round_state(&mut t, true, MAX_MATCHES);
        assert_eq!(t.pending_join[2], REMEMBERED_NONE);

        let mut t = state::TffaState::default();
        t.matches[MAIN_MATCH as usize].remembered[2] = TEAM_RED as u8;
        assert!(!reset_round_state(&mut t, false, MAX_MATCHES));
        assert!(!t.matches[MAIN_MATCH as usize].has_remembered());
        assert_eq!(t.pending_join[2], REMEMBERED_NONE);
    }

    /// D-006.11: playing again drops the remembered return team (so a stale
    /// entry cannot override the team the client chose); the id itself is kept,
    /// so the restart still returns them to their own TFFA.
    #[test]
    fn playing_again_forgets_the_remembered_team() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].remembered[4] = TEAM_RED as u8;
        matches[2].remembered[4] = TEAM_BLUE as u8;
        forget_return_rosters_in(&mut matches, 4);
        assert_eq!(matches[MAIN_MATCH as usize].remembered[4], REMEMBERED_NONE);
        assert_eq!(matches[2].remembered[4], REMEMBERED_NONE);
        // Another client's memory is untouched.
        matches[2].remembered[5] = TEAM_BLUE as u8;
        forget_return_rosters_in(&mut matches, 4);
        assert_eq!(matches[2].remembered[5], TEAM_BLUE as u8);
    }

    /// D-006.11: promotion keeps the identity rosters — the finished game's
    /// memory lives in its own slot and the promoted slot is the one cleared.
    /// D-032: the surviving game's limits, clock and vote move with it.
    #[test]
    fn promoting_a_created_match_keeps_the_other_ids_rosters() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[MAIN_MATCH as usize].remembered[5] = TEAM_RED as u8;
        matches[MAIN_MATCH as usize].frag_limit = 10;
        matches[1].active = true;
        matches[1].remembered[6] = TEAM_BLUE as u8;
        matches[1].frag_limit = 30;
        matches[1].time_limit = 15;
        matches[1].started_at = 40_000;
        matches[1].vote.active = true;
        matches[1].vote.kind = VOTE_KIND_FRAGLIMIT;
        matches[1].vote.value = 20;
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[0] = 1;
        promote_into_main(&mut matches, &mut table, 1, 2, 1, &[0]);
        // Main's slot is now TFFA 1's game, but TFFA 0's roster (slot 0) and the
        // promoted slot's own bookkeeping are separate: the promoted slot is
        // cleared, the finishing ids keep their memory.
        assert_eq!(matches[MAIN_MATCH as usize].remembered[5], TEAM_RED as u8);
        assert!(!matches[1].has_remembered());
        assert_eq!(table[0], MAIN_MATCH);
        // The surviving game's own rules travelled with it.
        assert_eq!(matches[MAIN_MATCH as usize].frag_limit, 30);
        assert_eq!(matches[MAIN_MATCH as usize].time_limit, 15);
        assert_eq!(matches[MAIN_MATCH as usize].started_at, 40_000);
        assert!(matches[MAIN_MATCH as usize].vote.active);
        assert_eq!(matches[MAIN_MATCH as usize].vote.value, 20);
        assert_eq!(matches[1].frag_limit, 0);
        assert_eq!(matches[1].started_at, 0);
        assert!(!matches[1].vote.active);
    }

    /// A full map change (or a lowered match limit) drops the memory and the
    /// identities: those players reconnect in main and are not auto-joined.
    #[test]
    fn a_full_map_change_drops_a_remembered_roster() {
        let mut t = state::TffaState::default();
        t.matches[2].remembered[6] = TEAM_RED as u8;
        t.matches[2].started_at = 12_345;
        t.matches[2].vote.active = true;
        t.home[6] = 2;
        assert!(!reset_round_state(&mut t, false, MAX_MATCHES));
        assert!(!t.matches[2].active);
        assert!(!t.matches[2].has_remembered());
        assert_eq!(t.matches[2].started_at, 0);
        assert!(!t.matches[2].vote.active);
        assert_eq!(t.pending_join[6], REMEMBERED_NONE);
        assert_eq!(t.home[6], MAIN_MATCH);

        let mut t = state::TffaState::default();
        t.matches[5].remembered[6] = TEAM_BLUE as u8;
        t.matches[5].started_at = 12_345;
        t.matches[MAIN_MATCH as usize].started_at = 12_345;
        t.home[6] = 5;
        assert!(!reset_round_state(&mut t, true, 3));
        assert!(!t.matches[5].active);
        assert!(!t.matches[5].has_remembered());
        assert_eq!(t.matches[5].started_at, 0);
        assert_eq!(t.matches[MAIN_MATCH as usize].started_at, 0);
        assert_eq!(t.client_match[6], MAIN_MATCH);
        assert_eq!(t.home[6], MAIN_MATCH);
        assert_eq!(t.pending_join[6], REMEMBERED_NONE);
    }

    /// A new match takes an empty slot first and only evicts a waiting group
    /// when no empty slot is left; the id of a live promoted game is never
    /// handed out.
    #[test]
    fn a_new_match_prefers_a_slot_without_a_waiting_group() {
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        matches[1].remembered[0] = TEAM_RED as u8;
        let table = [MAIN_MATCH; MAX_CLIENTS];
        let mut home = [MAIN_MATCH; MAX_CLIENTS];
        home[0] = 1;

        assert_eq!(
            select_create_slot(&matches, &table, &home, MAX_MATCHES, MAIN_MATCH),
            Some(2)
        );
        // Only the waiting slot is left: the new match reuses it (and
        // `cmd_create` clears the old roster and identity).
        assert_eq!(
            select_create_slot(&matches, &table, &home, 1, MAIN_MATCH),
            Some(1)
        );

        // An active or still-assigned slot is never taken.
        matches[1].active = true;
        let mut table = [MAIN_MATCH; MAX_CLIENTS];
        table[3] = 2;
        matches[2].remembered[0] = TEAM_RED as u8;
        home[0] = 2;
        assert_eq!(
            select_create_slot(&matches, &table, &home, 2, MAIN_MATCH),
            None
        );

        // A game promoted into the main slot keeps its own id reserved, even
        // though its slot is inactive and nobody is assigned to it.
        let mut matches = [state::TffaMatch::default(); TOTAL_MATCH_SLOTS];
        matches[MAIN_MATCH as usize].active = true;
        let free_table = [MAIN_MATCH; MAX_CLIENTS];
        let no_home = [MAIN_MATCH; MAX_CLIENTS];
        assert_eq!(
            select_create_slot(&matches, &free_table, &no_home, 2, 1),
            Some(2)
        );
        assert_eq!(
            select_create_slot(&matches, &free_table, &no_home, 1, 1),
            None,
            "the live promoted id is reserved"
        );
    }

    #[test]
    fn follow_sentinels_resolve_through_level_follow1_and_follow2() {
        // `team follow1`/`follow2` store -1/-2 in `sess.spectatorClient`;
        // pristine `SpectatorClientEndFrame` resolves them to `level.follow1`
        // / `level.follow2` (`g_active.c:3660-3668`). The CS_PLAYERS/scores
        // view must use the same target or a spectator watching through an
        // alias keeps their own instance while the snapshot shows the
        // followed one (the reported `(TFFA N)` names on live players).
        assert_eq!(resolve_follow_target(-1, 7, 3), Some(7));
        assert_eq!(resolve_follow_target(-2, 7, 3), Some(3));
        // A direct clientNum is its own target.
        assert_eq!(resolve_follow_target(5, 7, 3), Some(5));
        // No playing client (CalculateRanks leaves them -1) / out of range:
        // nothing to follow.
        assert_eq!(resolve_follow_target(-1, -1, 3), None);
        assert_eq!(resolve_follow_target(-2, 7, -1), None);
        assert_eq!(resolve_follow_target(MAX_CLIENTS as c_int, 7, 3), None);
        assert_eq!(resolve_follow_target(-3, 7, 3), None);
    }
}
