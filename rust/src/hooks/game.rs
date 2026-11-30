//! Game-module hook wrappers (`Patches/game/Proxy_g_*.cpp`) — all D-002
//! wanted game-side features as entry wrappers over pristine game functions
//! (`crate::patch::GAME_HOOKS`): stats accounting (`G_Damage`, `player_die`,
//! `BeginIntermission`), anti-HP teller (`G_AddEvent`) and minimum jump time
//! (`ClientThink_real`), plus the Rust-only parallel-TFFA hooks (`AddScore`
//! accounting; `G_Damage`/`player_die` cross-match gating; the per-instance
//! world-entity gates; `ClientSpawn` for per-instance spawn points).
use core::ffi::{CStr, c_char, c_int};

use crate::hooks::engine_sv::read_i32;
use crate::hooks::original_call;
use crate::original;
use crate::sdk::{
    MAX_CLIENTS, MAX_NETNAME, OFFSET_ENTITY_CLIENT_NUM, OFFSET_GCLIENT_PERS, OFFSET_GCLIENT_PS,
    OFFSET_GCLIENT_SESS, OFFSET_GENTITY_CLIENT, OFFSET_GENTITY_DAMAGE_REDIRECT,
    OFFSET_GENTITY_PLAYER_STATE, OFFSET_GENTITY_S, OFFSET_LEVEL_TIME, OFFSET_PERS_CMD,
    OFFSET_PERS_NETNAME, OFFSET_PS_CLIENT_NUM, OFFSET_PS_PERSISTANT, OFFSET_PS_STATS,
    OFFSET_SESS_SESSION_TEAM, PERS_KILLED, PERS_SCORE, PERS_TEAM, SIZEOF_GENTITY, STAT_ARMOR,
    STAT_HEALTH, TEAM_BLUE, TEAM_RED, TEAM_SPECTATOR,
};
use crate::state;
use crate::syscall;
use crate::utils;

/// `proxy_sv_enableEndGameStats` (default on): gates the end-of-game stats
/// feature — damage/death accounting and the intermission tables.
fn end_game_stats_enabled() -> bool {
    state::with_state(|s| s.cvars[crate::state::CVAR_ENABLE_END_GAME_STATS].integer != 0)
}

/// `EV_PAIN` event number (SDK `bg_public.h:851`, oracle-verified).
const EV_PAIN: c_int = 89;

/// `proxy.g_entities` (recorded by `G_LOCATE_GAME_DATA`).
fn g_entities() -> usize {
    state::with_state(|s| s.located_game_data.g_entities)
}

/// `proxy.level` (exported by the original module, R-004).
fn level() -> usize {
    original::level_address()
}

/// `ent->s.clientNum`.
///
/// # Safety
///
/// `ent` must be a valid `gentity_t*`.
unsafe fn ent_client_num(ent: usize) -> c_int {
    // SAFETY: caller guarantees a valid gentity.
    unsafe { read_i32(ent + OFFSET_GENTITY_S + OFFSET_ENTITY_CLIENT_NUM) }
}

/// `ent->client` (the `gclient_t*`), or 0.
///
/// # Safety
///
/// `ent` must be a valid `gentity_t*`.
unsafe fn ent_client(ent: usize) -> usize {
    // SAFETY: caller guarantees a valid gentity.
    unsafe { core::ptr::read_unaligned((ent + OFFSET_GENTITY_CLIENT) as *const usize) }
}

/// `ent->playerState` (the `playerState_t*`), or 0.
///
/// # Safety
///
/// `ent` must be a valid `gentity_t*`.
unsafe fn ent_player_state(ent: usize) -> usize {
    // SAFETY: caller guarantees a valid gentity.
    unsafe { core::ptr::read_unaligned((ent + OFFSET_GENTITY_PLAYER_STATE) as *const usize) }
}

/// `client->ps.stats[index]`.
///
/// # Safety
///
/// `client` must be a valid `gclient_t*`.
unsafe fn ps_stat(client: usize, index: usize) -> c_int {
    // SAFETY: caller guarantees a valid gclient; stats is an int array.
    unsafe { read_i32(client + OFFSET_GCLIENT_PS + OFFSET_PS_STATS + index * 4) }
}

/// `client->ps.persistant[index]`.
///
/// # Safety
///
/// `client` must be a valid `gclient_t*`.
unsafe fn ps_persistant(client: usize, index: usize) -> c_int {
    // SAFETY: caller guarantees a valid gclient; persistant is an int array.
    unsafe { read_i32(client + OFFSET_GCLIENT_PS + OFFSET_PS_PERSISTANT + index * 4) }
}

/// `client->sess.sessionTeam`.
///
/// # Safety
///
/// `client` must be a valid `gclient_t*`.
unsafe fn session_team(client: usize) -> c_int {
    // SAFETY: caller guarantees a valid gclient.
    unsafe { read_i32(client + OFFSET_GCLIENT_SESS + OFFSET_SESS_SESSION_TEAM) }
}

/// `usercmd_t.upmove` offset within `pers.cmd` (SDK `q_shared.h:2524-2533`:
/// `server_time@0, angles@4[12], buttons@16, weapon@20, forcesel@21,
/// invensel@22, generic@23, forwardmove@24, rightmove@25, upmove@26`).
const OFFSET_USERCMD_UPMOVE: usize = 26;

/// Whether the team pair counts as a teamkill/damage (RED or BLUE + same team).
fn is_same_team(a: c_int, b: c_int) -> bool {
    (a == TEAM_RED || a == TEAM_BLUE) && a == b
}

/// Player slot (`0..32`) for a player entity, or `None` for world/non-player
/// entities. Uses the `g_entities` index math (player entities are slots
/// `0..MAX_CLIENTS`) and requires a live client pointer.
fn tffa_player_slot(ent: usize) -> Option<c_int> {
    if ent == 0 {
        return None;
    }
    let base = g_entities();
    if base == 0 || ent < base {
        return None;
    }
    let idx = (ent - base) / SIZEOF_GENTITY;
    if idx >= MAX_CLIENTS {
        return None;
    }
    // SAFETY: ent is inside the g_entities array; client is a pointer field.
    let client = unsafe { ent_client(ent) };
    if client == 0 {
        return None;
    }
    Some(idx as c_int)
}

/// Cross-match damage gate for `G_Damage`/`player_die`: `Some(true)` = drop,
/// `Some(false)` = same match, `None` = not a player-vs-player hit (allow).
fn tffa_damage_blocked(targ: usize, attacker: usize) -> Option<bool> {
    if !crate::state::instances_enabled() {
        return Some(false);
    }
    let targ_num = tffa_player_slot(targ);
    let attacker_num = tffa_player_slot(attacker);
    // Parallel duels: a decided court's pair is damage-void for the 1 s
    // window before both move to spectator (the pristine intermissionQueued
    // shape).
    if crate::state::instance_mode() == crate::state::InstanceMode::Duel
        && [targ_num, attacker_num]
            .into_iter()
            .flatten()
            .any(crate::duel::damage_void)
    {
        return Some(true);
    }
    // End-of-match delay: once a match's outcome is decided (fraglimit, or the
    // timelimit expired untied) its players neither deal nor take damage for
    // `tffa::END_DELAY_MS`, exactly like pristine `G_Damage` returning on
    // `level.intermissionQueued` "so don't allow any extra scoring"
    // (`g_combat.c:4520-4524`). This is per match, so other instances keep
    // fighting normally. It also covers a player's hit on a door/trigger (the
    // victim has no client, the attacker does).
    let (targ_match, attacker_match, ending) = state::with_state(|s| {
        // SAFETY: `tffa_player_slot` only yields `[0, MAX_CLIENTS)` indices.
        let targ_match = targ_num.map(|n| s.tffa.client_match[n as usize]);
        let attacker_match = attacker_num.map(|n| s.tffa.client_match[n as usize]);
        let ending = crate::tffa::damage_void_in(&s.tffa.matches, targ_match, attacker_match);
        (targ_match, attacker_match, ending)
    });
    if ending {
        return Some(true);
    }
    let (Some(targ_match), Some(attacker_match)) = (targ_match, attacker_match) else {
        return None;
    };
    if targ_num == attacker_num {
        return Some(false);
    }
    Some(crate::tffa::damage_blocked(attacker_match, targ_match))
}

// ---------------------------------------------------------------------------
// G_Damage — stats damage accounting (entry wrapper)
// ---------------------------------------------------------------------------

/// `Proxy_G_Damage` (`Proxy_g_combat.cpp:6-33`): run the pristine damage, then
/// account the delta on the proxy's per-client `gameStats`.
///
/// `vec3_t` parameters decay to `float*` in C (the pristine prototype), so the
/// wrapper receives pointers for `dir`/`point`.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_Damage` argument list.
pub unsafe extern "C" fn g_damage(
    targ: usize,
    inflictor: usize,
    attacker: usize,
    dir: *const f32,
    point: *const f32,
    damage: c_int,
    dflags: c_int,
    mod_: c_int,
) {
    // Parallel TFFA: cross-match player-vs-player hits deal no damage.
    // Environment (world/trigger, no client) always passes through.
    if tffa_damage_blocked(targ, attacker) == Some(true) {
        return;
    }
    // Null entity pointers first: reading client fields at address 864/1488
    // would fault. World/environment hits (null) go straight through.
    if targ == 0 || attacker == 0 {
        // SAFETY: trampoline attached at GAME_INIT.
        let original = original_call(crate::hooks::game_hook_original_g_damage);
        unsafe { original(targ, inflictor, attacker, dir, point, damage, dflags, mod_) };
        return;
    }
    let targ_client = unsafe { ent_client(targ) };
    let attacker_client = unsafe { ent_client(attacker) };
    let targ_redirect = unsafe { read_i32(targ + OFFSET_GENTITY_DAMAGE_REDIRECT) };

    if targ != 0 && targ_client != 0 && attacker != 0 && attacker_client != 0 && targ_redirect == 0
    {
        // SAFETY: both clients are valid gclient_t.
        let total_health = unsafe {
            ps_stat(targ_client, STAT_ARMOR).max(0) + ps_stat(targ_client, STAT_HEALTH).max(0)
        };
        // SAFETY: trampoline attached at GAME_INIT.
        let original = original_call(crate::hooks::game_hook_original_g_damage);
        unsafe { original(targ, inflictor, attacker, dir, point, damage, dflags, mod_) };
        // SAFETY: both clients are valid gclient_t.
        let damages = unsafe {
            total_health
                - ps_stat(targ_client, STAT_ARMOR).max(0)
                - ps_stat(targ_client, STAT_HEALTH).max(0)
        };
        let targ_num = unsafe { ent_client_num(targ) };
        let attacker_num = unsafe { ent_client_num(attacker) };
        if (0..MAX_CLIENTS as c_int).contains(&attacker_num)
            && (0..MAX_CLIENTS as c_int).contains(&targ_num)
        {
            // SAFETY: both clients are valid gclient_t.
            let a_team = unsafe { session_team(attacker_client) };
            let t_team = unsafe { session_team(targ_client) };
            let is_team = is_same_team(t_team, a_team);
            state::with_state(|s| {
                s.clients[attacker_num as usize].game_stats[targ_num as usize].damages_given +=
                    damages;
            });
            state::with_state(|s| {
                s.clients[targ_num as usize].game_stats[attacker_num as usize].damages_taken +=
                    damages;
            });
            if is_team {
                state::with_state(|s| {
                    s.clients[targ_num as usize].team_damages_taken += damages;
                });
                state::with_state(|s| {
                    s.clients[attacker_num as usize].team_damages_given += damages;
                });
            }
        }
    } else {
        // SAFETY: trampoline attached at GAME_INIT.
        let original = original_call(crate::hooks::game_hook_original_g_damage);
        unsafe { original(targ, inflictor, attacker, dir, point, damage, dflags, mod_) };
    }
}

// ---------------------------------------------------------------------------
// player_die — stats kill accounting (entry wrapper)
// ---------------------------------------------------------------------------

/// `Proxy_player_die` (`Proxy_g_combat.cpp:35-55`): pristine death, then
/// account `killed`/`killedBy` (+ team tallies).
///
/// # Safety
///
/// Entered from the game module with the pristine `player_die` argument list.
pub unsafe extern "C" fn player_die(
    self_: usize,
    inflictor: usize,
    attacker: usize,
    damage: c_int,
    means_of_death: c_int,
) {
    // D-025: snapshot the stock duel suicide credit (global top two) before
    // the pristine body awards it, then move the win to the court opponent.
    let duel_suicide = crate::duel::suicide_snapshot(self_, attacker);
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_player_die);
    // D-006 extension (S9): a dying player's code creates the items they drop
    // (`TossClientItems`/`TossClientWeapon` → `Drop_Item` → `LaunchItem`,
    // `g_combat.c:612-624`, the only item-creating path in the shipped game), and
    // a dropped item is interactive (`CONTENTS_TRIGGER` + `Touch_Item`,
    // `g_items.c:2653-2680`) but carries no owner, so the owned-entity machinery
    // does not isolate it. The dying player's own match is the scope here: the
    // S8 flush tags each dropped item with it, after which the visibility, trace
    // and touch gates scope the item like any other per-instance world entity.
    let scope = if crate::state::instances_enabled() {
        Some(crate::tffa::open_acting_scope(self_))
    } else {
        None
    };
    unsafe { original(self_, inflictor, attacker, damage, means_of_death) };
    if let Some(previous) = scope {
        crate::tffa::close_acting_scope(previous);
    }
    if let Some(snapshot) = duel_suicide {
        crate::duel::compensate_suicide(&snapshot);
    }

    let self_client = unsafe { ent_client(self_) };
    let attacker_client = unsafe { ent_client(attacker) };
    // Parallel TFFA: cross-match kills (e.g. telefrag on shared spawns) still
    // die, but they must not pollute per-match personal stats.
    let cross_match = tffa_damage_blocked(self_, attacker) == Some(true);
    if !cross_match && self_ != 0 && self_client != 0 && attacker != 0 && attacker_client != 0 {
        let self_num = unsafe { ent_client_num(self_) };
        let attacker_num = unsafe { ent_client_num(attacker) };
        if (0..MAX_CLIENTS as c_int).contains(&self_num)
            && (0..MAX_CLIENTS as c_int).contains(&attacker_num)
        {
            // SAFETY: both clients are valid gclient_t.
            let a_team = unsafe { session_team(attacker_client) };
            let s_team = unsafe { session_team(self_client) };
            let is_team = is_same_team(s_team, a_team);
            state::with_state(|s| {
                s.clients[attacker_num as usize].game_stats[self_num as usize].killed += 1;
            });
            state::with_state(|s| {
                s.clients[self_num as usize].game_stats[attacker_num as usize].killed_by += 1;
            });
            if is_team {
                state::with_state(|s| {
                    s.clients[self_num as usize].team_killed += 1;
                });
                state::with_state(|s| {
                    s.clients[attacker_num as usize].team_kills += 1;
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// G_AddEvent — anti HP teller (entry wrapper)
// ---------------------------------------------------------------------------

/// `Proxy_G_AddEvent` (`Proxy_g_local.cpp:5-29`): quantise `EV_PAIN`
/// `eventParm` to 24/49/74/100 while `proxy_sv_antiHpTeller` is on.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_AddEvent` argument list.
pub unsafe extern "C" fn g_add_event(ent: usize, event: c_int, mut event_parm: c_int) {
    if event == EV_PAIN {
        let anti_hp =
            state::with_state(|s| s.cvars[crate::state::CVAR_ANTI_HP_TELLER].integer != 0);
        if anti_hp {
            event_parm = if event_parm < 25 {
                24
            } else if event_parm < 50 {
                49
            } else if event_parm < 75 {
                74
            } else {
                100
            };
        }
    }
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_g_add_event);
    unsafe { original(ent, event, event_parm) };
}

// ---------------------------------------------------------------------------
// ClientThink_real — minimum jump time (entry wrapper)
// ---------------------------------------------------------------------------

/// `Proxy_ClientThink_real` (`Proxy_g_local.cpp:31-67`): hold `upmove` for a
/// minimum duration when `proxy_sv_minJumpTime` is set.
///
/// # Safety
///
/// Entered from the game module with the pristine `ClientThink_real` argument.
pub unsafe extern "C" fn client_think_real(ent: usize) {
    let client_num = {
        let ps = unsafe { ent_player_state(ent) };
        if ps == 0 {
            -1
        } else {
            // SAFETY: ps is a valid playerState_t.
            unsafe { read_i32(ps + OFFSET_PS_CLIENT_NUM) }
        }
    };

    // D-033: a player or watcher of a match in its own intermission is frozen
    // (skip the pristine think, exactly like the stock global intermission's
    // early return) and its attack/use press marks it ready.
    let ent_client_ptr = unsafe { ent_client(ent) };
    // SAFETY: ent_client_ptr is the live gclient of this think (or 0).
    if unsafe { crate::tffa::intermission_think(client_num, ent_client_ptr) } {
        return;
    }

    let min_jump_time = state::with_state(|s| s.cvars[crate::state::CVAR_MIN_JUMP_TIME].integer);
    if min_jump_time > 0 && (0..MAX_CLIENTS as c_int).contains(&client_num) {
        let ent_cl = unsafe { ent_client(ent) };
        let gents = g_entities();
        let ent_self_client = if gents != 0 {
            // SAFETY: g_entities is a valid gentity array of the loaded game.
            unsafe { ent_client(gents + client_num as usize * crate::sdk::SIZEOF_GENTITY) }
        } else {
            0
        };
        let is_spectator =
            ent_self_client != 0 && unsafe { session_team(ent_self_client) } == TEAM_SPECTATOR;
        // ent->client->pers.cmd.upmove
        let upmove = if ent_cl != 0 {
            // SAFETY: ent_cl is a valid gclient_t; pers.cmd.upmove is an i8.
            unsafe {
                core::ptr::read_unaligned(
                    (ent_cl + OFFSET_GCLIENT_PERS + OFFSET_PERS_CMD + OFFSET_USERCMD_UPMOVE)
                        as *const i8,
                ) as i32
            }
        } else {
            0
        };
        let level_time = if level() != 0 {
            // SAFETY: level is a valid level_locals_t.
            unsafe { read_i32(level() + OFFSET_LEVEL_TIME) }
        } else {
            0
        };

        let set_upmove = |v: i8| {
            if ent_cl != 0 {
                // SAFETY: ent_cl is a valid gclient_t; pers.cmd.upmove is an i8.
                unsafe {
                    *((ent_cl + OFFSET_GCLIENT_PERS + OFFSET_PERS_CMD + OFFSET_USERCMD_UPMOVE)
                        as *mut i8) = v
                };
            }
        };

        if !is_spectator && upmove > 0 {
            state::with_state(|s| {
                if s.jump_start_time[client_num as usize] == 0 {
                    // Player started to jump.
                    s.jump_start_time[client_num as usize] = level_time;
                    set_upmove(127);
                }
            });
        } else {
            let jump_start = state::with_state(|s| s.jump_start_time[client_num as usize]);
            if jump_start != 0 {
                // Forward-only elapsed time: no `.abs()` (which can overflow
                // on i32::MIN), and a clock rewind (map_restart resets
                // level.time) or a stale slot reused by a new client resets
                // the timer instead of forcing a jump.
                let elapsed = level_time.wrapping_sub(jump_start);
                if elapsed >= 0 && elapsed < min_jump_time {
                    // Player is scripting, force him jumping a little longer.
                    set_upmove(127);
                } else {
                    // Restart jump timer.
                    state::with_state(|s| s.jump_start_time[client_num as usize] = 0);
                }
            }
        }
    }

    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_client_think_real);
    // D-006 extension (S9): a player's think runs game code on their behalf —
    // force powers that make a pushed player drop a weapon (`ForceThrow` →
    // `TossClientWeapon`, `w_force.c:3609`), weapon radius damage
    // (`DEMP2_AltRadiusDamage`), `G_TouchTriggers`/`G_TouchEnts` and their box
    // queries. Opening the scope here gives all of that the player's instance;
    // entities the think spawns that carry an owner (missiles, saber entities)
    // are left to the owned-entity machinery, so only what nothing else scopes
    // (a weapon-force drop) is tagged.
    let scope = if crate::state::instances_enabled() {
        Some(crate::tffa::open_acting_scope(ent))
    } else {
        None
    };
    unsafe { original(ent) };
    if let Some(previous) = scope {
        crate::tffa::close_acting_scope(previous);
    }
}

// ---------------------------------------------------------------------------
// WP_ForcePowersUpdate — parallel-TFFA force-sound attribution (entry wrapper)
// ---------------------------------------------------------------------------

/// `void WP_ForcePowersUpdate(gentity_t *self, usercmd_t *ucmd)`: open the
/// acting scope of the player whose force powers are updated.
///
/// `G_RunFrame` calls this every frame for every client (`g_main.c:3949`) and
/// NPC (`g_main.c:3976`), outside every other acting scope, and it is where
/// the owner-less `EV_PREDEFSOUND` force sounds are built (`G_PreDefSound`:
/// the force-jump sound `w_force.c:5390`, force grip `5398`, the knockdown
/// getup `5200`, `G_SpecialRollGetup`'s `5070`) — the same shape as the think
/// wrapper above: game code running on the player's behalf belongs to that
/// player's instance. Without the scope those events take the world stamp and
/// the force-jump sound is heard in every TFFA instance.
///
/// # Safety
///
/// Entered from the game module with the pristine `WP_ForcePowersUpdate`
/// argument list.
pub unsafe extern "C" fn wp_force_powers_update(self_: usize, ucmd: usize) {
    let scope = if crate::state::instances_enabled() {
        Some(crate::tffa::open_acting_scope(self_))
    } else {
        None
    };
    // SAFETY: trampoline attached at GAME_INIT; args forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_wp_force_powers_update);
    unsafe { original(self_, ucmd) };
    if let Some(previous) = scope {
        crate::tffa::close_acting_scope(previous);
    }
}

// ---------------------------------------------------------------------------
// WP_SaberPositionUpdate — parallel-instance saber effect attribution
// ---------------------------------------------------------------------------

/// `void WP_SaberPositionUpdate(gentity_t *self, usercmd_t *ucmd)`: open the
/// acting scope of the player whose saber is updated.
///
/// `G_RunFrame` calls this every frame for every client and NPC
/// (`g_main.c:4051,4078`) outside every other acting scope (the `ClientThink_real`
/// call is commented out, `g_active.c:2803`), and it is where the game builds the
/// owner-less saber effects: `WP_SaberDoClash`'s clash `EV_SABER_BLOCK`
/// (`w_saber.c`), the saber-lock tick's `EV_SABER_BLOCK` (which sets no
/// `s.otherEntityNum2` at all) and the wall-hit `EV_SABER_CLASHFLARE` that cgame
/// turns into the `saberhitwall` sound/flash (`cg_event.c:2318-2426`). Without
/// the scope those events take the world stamp, so every other instance sees and
/// hears them; `EV_SABER_BLOCK`'s attacker field is also ambiguous with the
/// memset zero when the attacker is client 0. The constructor stamp (see
/// `tffa::temp_stamp_source`) resolves all of them to the acting player's
/// instance.
///
/// # Safety
///
/// Entered from the game module with the pristine `WP_SaberPositionUpdate`
/// argument list.
pub unsafe extern "C" fn wp_saber_position_update(self_: usize, ucmd: usize) {
    let scope = if crate::state::instances_enabled() {
        Some(crate::tffa::open_acting_scope(self_))
    } else {
        None
    };
    // SAFETY: trampoline attached at GAME_INIT; args forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_wp_saber_position_update);
    unsafe { original(self_, ucmd) };
    if let Some(previous) = scope {
        crate::tffa::close_acting_scope(previous);
    }
}

// ---------------------------------------------------------------------------
// ClientSpawn — per-instance spawn point selection (S11)
// ---------------------------------------------------------------------------

/// `ClientSpawn(gentity_t *ent)` wrapper (D-006 extension, S11 spawn
/// separation): a client placed fresh in the world picks its spawn point with
/// `SelectSpawnPoint` → `SelectRandomFurthestSpawnPoint`/`SelectRandomTeamSpawnPoint`,
/// which ask `SpotWouldTelefrag` about every candidate (`g_client.c:529-552`).
/// That question is a `trap_EntitiesInBox` query, so it can only answer for the
/// acting instance — and the spawn paths reach here with no scope of their own
/// (the first `ClientBegin` and the `SetTeam` join path are entered from
/// vmMain, outside every other acting scope). Opening the spawning player's
/// scope around the pristine body makes the world-query gate (S9 + S11) drop
/// the players of the other matches: spawn-point occupancy is then judged
/// against the player's own instance only, so a match never counts another
/// match's bodies as occupying a shared spawn point and never exhausts its own
/// pool into the game's first-spawn-point fallback (which drops its players on
/// top of each other — the spawn-kill report).
///
/// # Safety
///
/// Entered from the game module with the pristine `ClientSpawn` argument.
pub unsafe extern "C" fn client_spawn(ent: usize) {
    // SAFETY: trampoline attached at GAME_INIT; arg forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_client_spawn);
    let scope = if ent != 0 && crate::state::instances_enabled() {
        Some(crate::tffa::open_acting_scope(ent))
    } else {
        None
    };
    unsafe { original(ent) };
    if let Some(previous) = scope {
        crate::tffa::close_acting_scope(previous);
    }
}

// ---------------------------------------------------------------------------
// BeginIntermission — stats tables (entry wrapper)
// ---------------------------------------------------------------------------

/// `formatScore(w, l)` (`Proxy_g_cmds.cpp:5-8`): `w/l(+diff) [ratio]` with
/// colors.
fn format_score(w: c_int, l: c_int) -> String {
    format!(
        "{w}/{l}(^3{:+}^7) [^5{:.2}^7]",
        w - l,
        utils::calc_ratio(w, l)
    )
}

/// The `(proxy.g_entities + n)->client` pointer (the `gclient_s*`).
fn client_of(client_num: c_int) -> usize {
    let base = g_entities();
    if base == 0 || !(0..MAX_CLIENTS as c_int).contains(&client_num) {
        return 0;
    }
    // SAFETY: g_entities is a valid gentity array of the loaded game.
    unsafe { ent_client(base + client_num as usize * crate::sdk::SIZEOF_GENTITY) }
}

/// `client->ps.persistant[PERS_KILLED]` of a client slot — the game's own
/// death count, read live at `scores`-send time by `crate::scoreboard`. Slots
/// without a client yet (or an unlocated game) read as `0`.
pub(crate) fn pers_killed(client_num: c_int) -> c_int {
    let client = client_of(client_num);
    if client == 0 {
        return 0;
    }
    // SAFETY: client came from a live gentity's `client` pointer.
    unsafe { ps_persistant(client, PERS_KILLED) }
}

/// `(proxy.g_entities + n)->client->pers.netname`, colour-stripped into `out`.
///
/// Shared with the admin `mute`/`unmute` name lookup (`crate::mute`), which
/// resolves names against the players that are actually in game.
pub(crate) fn client_clean_netname(client_num: c_int, out: &mut [u8]) {
    let client = client_of(client_num);
    if client == 0 {
        out[0] = 0;
        return;
    }
    // SAFETY: client is a valid gclient_t; netname is a NUL-terminated string.
    let netname_ptr = client + OFFSET_GCLIENT_PERS + OFFSET_PERS_NETNAME;
    let bytes = unsafe { core::ffi::CStr::from_ptr(netname_ptr as *const c_char) }.to_bytes();
    let copy = out.len().saturating_sub(1).min(bytes.len());
    out[..copy].copy_from_slice(&bytes[..copy]);
    out[copy] = 0;
    utils::strip_color(out);
}

/// The `Q_strncpyz(dst, src, size)` + `%<width>.<width>s` combination: copy at
/// most `size-1` bytes of `src`, then print right-justified in a `width`-wide
/// field (truncating to `width`). Mirrors the original's
/// `Q_strncpyz(kd, formatScore(...), N)` + `va("...%N.Ns...")` chains.
fn printf_str(src: &str, size: usize, width: usize) -> String {
    let bytes = src.as_bytes();
    let cap = size.saturating_sub(1).min(width);
    // Cut at a UTF-8 char boundary so multi-byte names cannot panic the
    // server (panic = abort in the cdylib).
    let mut len = cap.min(bytes.len());
    while len > 0 && !src.is_char_boundary(len) {
        len -= 1;
    }
    // Avoid leaving a bare `^` color escape at the cut.
    if len > 0 && bytes[len - 1] == b'^' {
        len -= 1;
    }
    let mut out = vec![b' '; width];
    out[width - len..].copy_from_slice(&bytes[..len]);
    // SAFETY: out is spaces + a valid UTF-8 prefix of src (cut on a boundary,
    // and `^` is ASCII so stepping back keeps the boundary).
    String::from_utf8(out).unwrap_or_else(|_| " ".repeat(width))
}

/// `trap_SendServerCommand(clientNum, text)`. Drops (fail closed) instead of
/// invoking UB when the payload contains an interior NUL.
fn send_server_command(client_num: c_int, text: &[u8]) {
    let Ok(text) = std::ffi::CString::new(text) else {
        return;
    };
    // SAFETY: engine syscall registered.
    unsafe { syscall::send_server_command(client_num, &text) };
}

/// `Proxy_BeginIntermission` (`Proxy_g_cmds.cpp:9-144`): run the pristine
/// intermission, then print the personal/global/best-player stats tables.
///
/// # Safety
///
/// Entered from the game module with no arguments.
pub unsafe extern "C" fn begin_intermission() {
    run_begin_intermission();
}

/// Run the pristine intermission plus the end-game stats tables. Shared by
/// the `BeginIntermission` detour and by the parallel-TFFA solo-main finish
/// (no other active instance: the map ends normally instead of silently
/// restarting a fresh main round).
pub fn run_begin_intermission() {
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_begin_intermission);
    // Set before the pristine body: it moves every client to the intermission
    // point (which stops following) and then sends the final scoreboard from
    // inside the call, so the scores rewrite must already know an intermission
    // is running to keep showing a watching spectator's match (see
    // `tffa::viewer_board_match`). Also gates further fraglimit handling.
    crate::tffa::snapshot_intermission_boards();
    state::with_state(|s| s.tffa.intermission = true);
    unsafe { original() }

    // Demo recorder: keep the intermission tail for a few seconds so the demo
    // shows the final scores, then close and print the download links to the
    // clients (handled by the recorder tick; see `proxy_sv_demoIntermissionSecs`).
    crate::demo::recorder::on_begin_intermission();

    if !end_game_stats_enabled() {
        return;
    }

    // Print per-client stats.
    for viewer in 0..MAX_CLIENTS as c_int {
        let connected = state::with_state(|s| s.clients[viewer as usize].is_connected);
        if !connected {
            continue;
        }
        send_server_command(
            viewer,
            b"print \"========================== PERSONAL STATS ==========================\n           Name   K/D(^3diff.^7) [^5ratio^7]          Damages(^3diff.^7) [^5ratio^7]\n--------------- -------------------- -------------------------------\n\"",
        );
        for opponent in 0..MAX_CLIENTS as c_int {
            let (given, taken) = state::with_state(|s| {
                let gs = &s.clients[viewer as usize].game_stats[opponent as usize];
                (gs.damages_given, gs.damages_taken)
            });
            if given > 0 || taken > 0 {
                let mut client_name = [0u8; MAX_NETNAME];
                client_clean_netname(opponent, &mut client_name);
                let name = String::from_utf8_lossy(&client_name[..utils::c_strlen(&client_name)]);
                let (killed, killed_by) = state::with_state(|s| {
                    let gs = &s.clients[viewer as usize].game_stats[opponent as usize];
                    (gs.killed, gs.killed_by)
                });
                let kd = printf_str(&format_score(killed, killed_by), 28, 28);
                let dmg = printf_str(&format_score(given, taken), 39, 39);
                let row = format!("print \"{} {} {}\n\"", printf_str(&name, 36, 15), kd, dmg);
                send_server_command(viewer, row.as_bytes());
            }
        }
        send_server_command(viewer, b"print \"\n\"");
    }

    // Print global stats.
    let (mut highest_dmg_dealt, mut highest_dmg_dealer_client_num) = (i32::MIN, -1);
    let (mut best_dmg_dealer_diff, mut best_dmg_dealer_client_num) = (i32::MIN, -1);
    let (mut best_fragger_diff, mut best_fragger_client_num) = (i32::MIN, -1);

    send_server_command(
        -1,
        b"print \"======================================= GLOBAL STATS =======================================\n           Name   K/D(^3diff.^7) [^5ratio^7]          Damages(^3diff.^7) [^5ratio^7] Teamkills  Team damages\n--------------- -------------------- ------------------------------- --------- -------------\n\"",
    );

    for client_num in 0..MAX_CLIENTS as c_int {
        if !state::with_state(|s| s.clients[client_num as usize].is_connected) {
            continue;
        }
        let (mut damages_given, damages_taken) = state::with_state(|s| {
            let cl = &s.clients[client_num as usize];
            let mut given = 0i32;
            let mut taken = 0i32;
            for gs in &cl.game_stats {
                given += gs.damages_given;
                taken += gs.damages_taken;
            }
            (given, taken)
        });

        if damages_given > 0 || damages_taken > 0 {
            let client = client_of(client_num);
            let (score, killed) = if client != 0 {
                // SAFETY: client is a valid gclient_t.
                (unsafe { ps_persistant(client, PERS_SCORE) }, unsafe {
                    ps_persistant(client, PERS_KILLED)
                })
            } else {
                (0, 0)
            };
            let kills_diff = score - killed;

            let mut client_name = [0u8; MAX_NETNAME];
            client_clean_netname(client_num, &mut client_name);
            let name = String::from_utf8_lossy(&client_name[..utils::c_strlen(&client_name)]);
            let kd = printf_str(&format_score(score, killed), 28, 28);
            damages_given -=
                state::with_state(|s| s.clients[client_num as usize].team_damages_given);
            let dmg = printf_str(&format_score(damages_given, damages_taken), 39, 39);
            let (team_kills, team_killed, team_dmg_given, team_dmg_taken) =
                state::with_state(|s| {
                    let cl = &s.clients[client_num as usize];
                    (
                        cl.team_kills,
                        cl.team_killed,
                        cl.team_damages_given,
                        cl.team_damages_taken,
                    )
                });
            let tk = printf_str(&format!("{team_kills}/{team_killed}"), 9, 9);
            let tdmg = printf_str(&format!("{team_dmg_given}/{team_dmg_taken}"), 13, 13);
            let row = format!(
                "print \"{} {} {} {} {}\n\"",
                printf_str(&name, 36, 15),
                kd,
                dmg,
                tk,
                tdmg
            );
            send_server_command(-1, row.as_bytes());

            // Update best players.
            let damages_diff = damages_given - damages_taken;
            if damages_diff > best_dmg_dealer_diff {
                best_dmg_dealer_diff = damages_diff;
                best_dmg_dealer_client_num = client_num;
            }
            if damages_given > highest_dmg_dealt {
                highest_dmg_dealt = damages_given;
                highest_dmg_dealer_client_num = client_num;
            }
            if kills_diff > best_fragger_diff {
                best_fragger_diff = kills_diff;
                best_fragger_client_num = client_num;
            }
        }
    }

    // Print best players.
    if best_fragger_client_num >= 0
        || best_dmg_dealer_client_num >= 0
        || highest_dmg_dealer_client_num >= 0
    {
        send_server_command(-1, b"print \"\n\"");
        if best_dmg_dealer_client_num >= 0 {
            let mut name = [0u8; MAX_NETNAME];
            client_clean_netname(best_dmg_dealer_client_num, &mut name);
            let name = String::from_utf8_lossy(&name[..utils::c_strlen(&name)]);
            send_server_command(
                -1,
                format!("print \"MVP: {name} (^3{:+}^7)\n\"", best_dmg_dealer_diff).as_bytes(),
            );
        }
        if highest_dmg_dealer_client_num >= 0 {
            let mut name = [0u8; MAX_NETNAME];
            client_clean_netname(highest_dmg_dealer_client_num, &mut name);
            let name = String::from_utf8_lossy(&name[..utils::c_strlen(&name)]);
            send_server_command(
                -1,
                format!(
                    "print \"Highest damage dealer: {name} (^3{:+}^7)\n\"",
                    highest_dmg_dealt
                )
                .as_bytes(),
            );
        }
        if best_fragger_client_num >= 0 {
            let mut name = [0u8; MAX_NETNAME];
            client_clean_netname(best_fragger_client_num, &mut name);
            let name = String::from_utf8_lossy(&name[..utils::c_strlen(&name)]);
            send_server_command(
                -1,
                format!(
                    "print \"Best fragger: {name} (^3{:+}^7)\n\"",
                    best_fragger_diff
                )
                .as_bytes(),
            );
        }
    }
}

/// Print end-of-match stats for one finished TFFA instance, filtered to its
/// members: personal tables go to each member (only same-match opponents),
/// the global table + best players go to members and to current spectators.
/// No-op when `proxy_sv_enableEndGameStats` is off. Called from
/// `tffa::on_run_frame_post` after the fraglimit, *not* via intermission.
pub fn print_tffa_match_stats(members: &[c_int]) {
    print_tffa_match_stats_in(members, None);
}

/// [`print_tffa_match_stats`] for one match: `instance` restricts the
/// spectator recipients to viewers whose effective match is that slot (D-033).
pub fn print_tffa_match_stats_in(members: &[c_int], instance: Option<u8>) {
    if !end_game_stats_enabled() || members.is_empty() {
        return;
    }
    // NOTE: deliberately a linear scan, not a HashSet: this path runs once
    // per match finish with a handful of members, and must not depend on
    // hasher/thread-local machinery inside the engine's frame.
    // Spectators that should also see the global table. Derived from the
    // stored CS_PLAYERS bases (`t` team) instead of raw game reads: every
    // team change (including the finish-moves above) refreshes the base via
    // ClientUserinfoChanged, so it is current here.
    let candidates: Vec<c_int> = state::with_state(|s| {
        (0..MAX_CLIENTS as c_int)
            .filter(|cn| {
                if members.contains(cn) {
                    return false;
                }
                if !s.clients[*cn as usize].is_connected {
                    return false;
                }
                let base = &s.tffa.cs_players_base[*cn as usize];
                crate::tffa::info_value_bytes(base, b"t")
                    .and_then(|t| core::str::from_utf8(t).ok()?.parse::<i32>().ok())
                    == Some(TEAM_SPECTATOR)
            })
            .collect()
    });
    // `effective_match` takes the state lock, so filter outside it.
    let specs: Vec<c_int> = candidates
        .into_iter()
        .filter(|cn| instance.is_none_or(|slot| crate::tffa::effective_match(*cn) == slot))
        .collect();
    let mut recipients: Vec<c_int> = members.to_vec();
    recipients.extend(specs.iter().copied());

    // Personal tables (members only, same-match opponents only).
    for viewer in members {
        let viewer = *viewer;
        send_server_command(
            viewer,
            b"print \"========================== PERSONAL STATS ==========================\n           Name   K/D(^3diff.^7) [^5ratio^7]          Damages(^3diff.^7) [^5ratio^7]\n--------------- -------------------- -------------------------------\n\"",
        );
        for opponent in members {
            let opponent = *opponent;
            if opponent == viewer {
                continue;
            }
            let (given, taken) = state::with_state(|s| {
                let gs = &s.clients[viewer as usize].game_stats[opponent as usize];
                (gs.damages_given, gs.damages_taken)
            });
            if given > 0 || taken > 0 {
                let mut client_name = [0u8; MAX_NETNAME];
                client_clean_netname(opponent, &mut client_name);
                let name = String::from_utf8_lossy(&client_name[..utils::c_strlen(&client_name)]);
                let (killed, killed_by) = state::with_state(|s| {
                    let gs = &s.clients[viewer as usize].game_stats[opponent as usize];
                    (gs.killed, gs.killed_by)
                });
                let kd = printf_str(&format_score(killed, killed_by), 28, 28);
                let dmg = printf_str(&format_score(given, taken), 39, 39);
                let row = format!("print \"{} {} {}\n\"", printf_str(&name, 36, 15), kd, dmg);
                send_server_command(viewer, row.as_bytes());
            }
        }
        send_server_command(viewer, b"print \"\n\"");
    }

    // Global table (members only, sent to members + specs).
    let (mut highest_dmg_dealt, mut highest_dmg_dealer_client_num) = (i32::MIN, -1);
    let (mut best_dmg_dealer_diff, mut best_dmg_dealer_client_num) = (i32::MIN, -1);
    let (mut best_fragger_diff, mut best_fragger_client_num) = (i32::MIN, -1);
    for target in &recipients {
        send_server_command(
            *target,
            b"print \"======================================= GLOBAL STATS =======================================\n           Name   K/D(^3diff.^7) [^5ratio^7]          Damages(^3diff.^7) [^5ratio^7] Teamkills  Team damages\n--------------- -------------------- ------------------------------- --------- -------------\n\"",
        );
    }
    for client_num in members {
        let client_num = *client_num;
        let (mut damages_given, damages_taken) = state::with_state(|s| {
            let cl = &s.clients[client_num as usize];
            let mut given = 0i32;
            let mut taken = 0i32;
            for opp in members {
                let gs = &cl.game_stats[*opp as usize];
                given += gs.damages_given;
                taken += gs.damages_taken;
            }
            (given, taken)
        });
        if damages_given > 0 || damages_taken > 0 {
            let client = client_of(client_num);
            let (score, killed) = if client != 0 {
                // SAFETY: client is a valid gclient_t.
                (unsafe { ps_persistant(client, PERS_SCORE) }, unsafe {
                    ps_persistant(client, PERS_KILLED)
                })
            } else {
                (0, 0)
            };
            let kills_diff = score - killed;
            let mut client_name = [0u8; MAX_NETNAME];
            client_clean_netname(client_num, &mut client_name);
            let name = String::from_utf8_lossy(&client_name[..utils::c_strlen(&client_name)]);
            let kd = printf_str(&format_score(score, killed), 28, 28);
            damages_given -=
                state::with_state(|s| s.clients[client_num as usize].team_damages_given);
            let dmg = printf_str(&format_score(damages_given, damages_taken), 39, 39);
            let (team_kills, team_killed, team_dmg_given, team_dmg_taken) =
                state::with_state(|s| {
                    let cl = &s.clients[client_num as usize];
                    (
                        cl.team_kills,
                        cl.team_killed,
                        cl.team_damages_given,
                        cl.team_damages_taken,
                    )
                });
            let tk = printf_str(&format!("{team_kills}/{team_killed}"), 9, 9);
            let tdmg = printf_str(&format!("{team_dmg_given}/{team_dmg_taken}"), 13, 13);
            let row = format!(
                "print \"{} {} {} {} {}\n\"",
                printf_str(&name, 36, 15),
                kd,
                dmg,
                tk,
                tdmg
            );
            for target in &recipients {
                send_server_command(*target, row.as_bytes());
            }
            let damages_diff = damages_given - damages_taken;
            if damages_diff > best_dmg_dealer_diff {
                best_dmg_dealer_diff = damages_diff;
                best_dmg_dealer_client_num = client_num;
            }
            if damages_given > highest_dmg_dealt {
                highest_dmg_dealt = damages_given;
                highest_dmg_dealer_client_num = client_num;
            }
            if kills_diff > best_fragger_diff {
                best_fragger_diff = kills_diff;
                best_fragger_client_num = client_num;
            }
        }
    }
    if best_fragger_client_num >= 0
        || best_dmg_dealer_client_num >= 0
        || highest_dmg_dealer_client_num >= 0
    {
        for target in &recipients {
            send_server_command(*target, b"print \"\n\"");
        }
        if best_dmg_dealer_client_num >= 0 {
            let mut name = [0u8; MAX_NETNAME];
            client_clean_netname(best_dmg_dealer_client_num, &mut name);
            let name = String::from_utf8_lossy(&name[..utils::c_strlen(&name)]);
            for target in &recipients {
                send_server_command(
                    *target,
                    format!("print \"MVP: {name} (^3{:+}^7)\n\"", best_dmg_dealer_diff).as_bytes(),
                );
            }
        }
        if highest_dmg_dealer_client_num >= 0 {
            let mut name = [0u8; MAX_NETNAME];
            client_clean_netname(highest_dmg_dealer_client_num, &mut name);
            let name = String::from_utf8_lossy(&name[..utils::c_strlen(&name)]);
            for target in &recipients {
                send_server_command(
                    *target,
                    format!(
                        "print \"Highest damage dealer: {name} (^3{:+}^7)\n\"",
                        highest_dmg_dealt
                    )
                    .as_bytes(),
                );
            }
        }
        if best_fragger_client_num >= 0 {
            let mut name = [0u8; MAX_NETNAME];
            client_clean_netname(best_fragger_client_num, &mut name);
            let name = String::from_utf8_lossy(&name[..utils::c_strlen(&name)]);
            for target in &recipients {
                send_server_command(
                    *target,
                    format!(
                        "print \"Best fragger: {name} (^3{:+}^7)\n\"",
                        best_fragger_diff
                    )
                    .as_bytes(),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// AddScore — parallel-TFFA per-match accounting (entry wrapper)
// ---------------------------------------------------------------------------

/// `AddScore(gentity_t*, vec3_t, int)` wrapper: run the pristine body (keeps
/// `PERS_SCORE`, warmup guard and `CalculateRanks`), then attribute the score
/// to the scorer's match and neutralise the global `level.teamScores` bump so
/// pristine `CheckExitRules` never ends the server early. Each match shares
/// the server's own `fraglimit`, checked in `tffa::on_run_frame_post`.
///
/// `vec3_t` decays to `float*`, so the wrapper takes an origin pointer.
///
/// # Safety
///
/// Entered from the game module with the pristine `AddScore` argument list.
pub unsafe extern "C" fn add_score(ent: usize, origin: *const f32, score: c_int) {
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_add_score);
    unsafe { original(ent, origin, score) };

    if !crate::state::instances_enabled() || score == 0 || ent == 0 {
        return;
    }
    let client = unsafe { ent_client(ent) };
    if client == 0 {
        return;
    }
    // SAFETY: client is a valid gclient_t; persistant[PERS_TEAM] is an int.
    let team = unsafe { ps_persistant(client, PERS_TEAM) };
    if team != TEAM_RED && team != TEAM_BLUE {
        return;
    }
    let ent_num = unsafe { ent_client_num(ent) };
    if !(0..MAX_CLIENTS as c_int).contains(&ent_num) {
        return;
    }
    crate::tffa::on_add_score(ent_num, team, score);
}

// ---------------------------------------------------------------------------
// LogExit — parallel-TFFA pristine-exit swallow (entry wrapper)
// ---------------------------------------------------------------------------

/// `LogExit(const char*)` wrapper: while parallel TFFA matches run, swallow
/// pristine fraglimit exits (`"Kill limit hit."`) — pristine `CheckExitRules`
/// runs inside `CalculateRanks` inside `AddScore`, i.e. before the `AddScore`
/// wrapper can neutralise the bump, so neutralising alone can never win that
/// race (SIGSEGV 139: our post-handler `SetTeam` then collides with the queued
/// intermission). The proxy's own `on_run_frame_post` owns ALL fraglimit
/// endings. Every other exit string (timelimit, capturelimit, duel) passes
/// through untouched, so the global `timelimit` still ends the map.
///
/// # Safety
///
/// Entered from the game module with the pristine `LogExit` argument list.
pub unsafe extern "C" fn log_exit(string: *const c_char) {
    // SAFETY: the game passes a NUL-terminated exit string (or null).
    let bytes: &[u8] = if string.is_null() {
        b""
    } else {
        unsafe { CStr::from_ptr(string) }.to_bytes()
    };
    // Parallel duels own every end: the per-duel fraglimit (including the
    // `fraglimit 1` empty string), the win limit and the map timelimit.
    if crate::duel::swallow_log_exit(bytes) {
        return;
    }
    let kill_limit = bytes == b"Kill limit hit.";
    if kill_limit && crate::state::instances_enabled() {
        return;
    }
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_log_exit);
    unsafe { original(string) };
}

// ---------------------------------------------------------------------------
// G_Sound / G_SoundTempEntity / G_TempEntity — parallel-TFFA sound isolation
// ---------------------------------------------------------------------------

/// `void G_Sound(gentity_t *ent, int channel, int soundIndex)`: record which
/// match's action owns the temp entity the pristine body is about to
/// construct (the `G_SoundTempEntity` handshake — `G_SoundTempEntity` is the
/// sole creator of that temp entity, objdump-verified).
///
/// # Safety
///
/// Entered from the game module with the pristine `G_Sound` argument list.
pub unsafe extern "C" fn g_sound(ent: usize, channel: c_int, sound_index: c_int) {
    let previous = crate::tffa::begin_sound_source(ent);
    // SAFETY: trampoline attached at GAME_INIT; args forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_sound);
    unsafe { original(ent, channel, sound_index) };
    crate::tffa::end_sound_source(previous);
}

/// `gentity_t *G_SoundTempEntity(vec3_t origin, int event, int channel)`:
/// stamp the created temp entity with the pending `G_Sound` attribution.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_SoundTempEntity`
/// argument list.
pub unsafe extern "C" fn g_sound_temp_entity(origin: usize, event: c_int, channel: c_int) -> usize {
    // SAFETY: trampoline attached at GAME_INIT; args forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_sound_temp_entity);
    let te = unsafe { original(origin, event, channel) };
    if te != 0 {
        crate::tffa::stamp_temp_source(te);
    }
    te
}

/// `gentity_t *G_TempEntity(vec3_t origin, int event)`: stamp the created
/// temp entity — world attribution for the `G_SoundAtLoc`/`G_EntitySound`/
/// `G_SoundOnEnt` helpers and the direct map-sound callers, except an
/// owner-less `EV_PREDEFSOUND` (`G_PreDefSound`: force jump/protect/absorb),
/// which belongs to the acting scope's instance. Stamping every construction
/// keeps a reused slot from inheriting a stale sound attribution.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_TempEntity` argument
/// list.
pub unsafe extern "C" fn g_temp_entity(origin: usize, event: c_int) -> usize {
    // SAFETY: trampoline attached at GAME_INIT; args forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_temp_entity);
    let te = unsafe { original(origin, event) };
    if te != 0 {
        crate::tffa::stamp_temp_source_event(te, event);
    }
    te
}

/// `G_FreeEntity` wrapper (D-006 extension): the pristine body first, then the
/// per-instance world keeps the freed slot's instance tag in step with the
/// slot. `G_Spawn` recycles freed slots (temp entities included), so a stale
/// tag would hide the slot's next occupant from every other instance.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_FreeEntity` argument.
pub unsafe extern "C" fn g_free_entity(ed: usize) {
    // SAFETY: trampoline attached at GAME_INIT; arg forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_free_entity);
    unsafe { original(ed) };
    crate::tffa::note_entity_freed(ed);
}

/// `G_TouchTriggers(gentity_t *ent)` wrapper (D-006 extension touch gate):
/// while parallel TFFA matches run, clear `CONTENTS_TRIGGER` on every trigger of
/// another instance for the duration of the call, so a player only touches
/// their own instance's triggers, door triggers and items. Pristine
/// `G_TouchTriggers` already skips an entity whose `r.contents` lacks
/// `CONTENTS_TRIGGER` (`g_active.c:548`), so no game logic is reimplemented;
/// the entities of the *requester's own* instance are left untouched.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_TouchTriggers` argument.
pub unsafe extern "C" fn g_touch_triggers(ent: usize) {
    // SAFETY: trampoline attached at GAME_INIT; arg forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_touch_triggers);
    // `enabled()` must not run under the state lock (it reads a cvar engine-side)
    // and the pristine body early-returns for a non-player entity anyway.
    if ent == 0 || !crate::state::instances_enabled() {
        unsafe { original(ent) };
        return;
    }
    // The same reusable save list the trace gate uses, taken out of the state so
    // a trace issued *inside* this call (an item dropping to the floor, a mover
    // think) gets an empty one instead of sharing this window's entries.
    let mut flips = crate::state::with_state(|s| core::mem::take(&mut s.tffa.flip_buf));
    let n = crate::tffa::touch_flips(ent, &mut flips);
    if n > 0 {
        crate::tffa::flip_apply(&flips[..n]);
    }
    // SAFETY: trampoline attached at GAME_INIT; pristine argument forwarded.
    unsafe { original(ent) };
    // The window ran game code, so `flip_restore` guards each slot (it is not
    // ours to write back once the game changed or freed it).
    if n > 0 {
        crate::tffa::flip_restore(&flips[..n]);
    }
    flips.clear();
    crate::state::with_state(|s| s.tffa.flip_buf = flips);
}

/// `G_UseTargets2(gentity_t *ent, gentity_t *activator, const char *string)`
/// wrapper (D-006 extension link gate): while parallel TFFA matches run, a
/// target chain resolves inside the instance that fired it. The pristine body
/// resolves the chain with `G_Find(…, FOFS(targetname), string)` (objdump: the
/// two calls at `0x16d68e`/`0x16d6de` pass `0x31c`), so opening a link window
/// here is enough — the `G_Find` wrapper below does the filtering, and no
/// resolution is reimplemented. All chain callers funnel through this function:
/// `G_UseTargets` is a tail that calls it (`0x170545`), so one hook covers both.
/// The same call opens the acting scope (S7 link gate + S8 runtime-spawn gate):
/// the chain resolves inside the firing entity's instance, and a `use` handler
/// that creates an interactive entity creates it there too.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_UseTargets2` arguments.
pub unsafe extern "C" fn g_use_targets2(ent: usize, activator: usize, string: usize) {
    // SAFETY: trampoline attached at GAME_INIT; args forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_use_targets2);
    // `enabled()` must not run under the state lock (it reads a cvar
    // engine-side); the pristine body returns early for a null target anyway.
    if ent == 0 || !crate::state::instances_enabled() {
        unsafe { original(ent, activator, string) };
        return;
    }
    let previous = crate::tffa::open_acting_scope(ent);
    // SAFETY: trampoline attached at GAME_INIT; pristine arguments forwarded.
    // The chain runs game code, which is why the scope is a plain state field
    // restored right after: it never outlives this call.
    unsafe { original(ent, activator, string) };
    crate::tffa::close_acting_scope(previous);
}

/// `G_Find(gentity_t *from, int fieldofs, const char *match)` wrapper (D-006
/// extension link gate): while an acting scope is open, a `targetname` search
/// skips entities tagged to another instance, so the chain reaches the acting
/// instance's copies only. Only `FOFS(targetname)` lookups are filtered (the
/// offset is pinned; objdump shows `G_UseTargets2` passes `0x31c`), leaving
/// `classname`/`script_targetname` searches — spawn-point pickers, ICARUS — to
/// behave as before. Every step is delegated to the pristine `G_Find`, so its
/// `level.num_entities` bound and `Q_stricmp` stay the game's own.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_Find` arguments;
/// `fieldofs` must be a field offset inside `gentity_t`.
pub unsafe extern "C" fn g_find(from: usize, fieldofs: c_int, match_: usize) -> usize {
    // SAFETY: trampoline attached at GAME_INIT; args forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_find);
    let window = crate::state::with_state(|s| s.tffa.acting_scope);
    if window == crate::tffa::SCOPE_NONE
        || fieldofs != crate::sdk::OFFSET_GENTITY_TARGETNAME as c_int
    {
        return unsafe { original(from, fieldofs, match_) };
    }
    // SAFETY: the closures only ever call the pristine search with arguments it
    // was going to receive anyway, and resume from a pointer it returned.
    unsafe {
        crate::tffa::find_visible(
            from,
            |cur| original(cur, fieldofs, match_),
            |found| crate::tffa::link_hides(found, window),
        )
    }
}

/// `G_Spawn(void)` wrapper (D-006 extension runtime world entities): the
/// pristine allocation first, then the slot is remembered while a world entity
/// is running game code. A fresh `G_Spawn` sets no callbacks, so the interactive
/// predicate cannot be applied here — `G_RunThink`'s flush does that once the
/// spawning code has finished initialising the entity.
///
/// # Safety
///
/// Entered from the game module with no arguments; the returned pointer is the
/// pristine `G_Spawn` slot (or `0`, which carries no instance).
pub unsafe extern "C" fn g_spawn() -> usize {
    // SAFETY: trampoline attached at GAME_INIT; no arguments.
    let original = original_call(crate::hooks::game_hook_original_g_spawn);
    let ent = unsafe { original() };
    crate::tffa::note_spawned(ent);
    ent
}

/// `G_RunThink(gentity_t *ent)` wrapper (D-006 extension): while the think runs,
/// the acting entity's instance is the scope both gates read.
///
/// - Runtime-spawn gate (S8): a `G_Spawn` the think makes is remembered and, once
///   the think returns, an interactive entity among them joins that instance — a
///   door's `trigger_door` (`Think_SpawnNewDoorTrigger`, `g_mover.c:1158`), an
///   asteroid field's `func_rotating` asteroids (`g_trigger.c:1856`), an ICARUS
///   `spawn` callback — instead of being shared by all instances.
/// - Link gate (S7): a `targetname` search the think makes resolves inside that
///   instance. This is what keeps a *deferred* activation scripted or timed code
///   started earlier in the same instance: `target_scriptrunner_use` may defer
///   `scriptrunner_run` to a think (`g_target.c:748`), and ICARUS resolves names
///   through `G_Find(targetname)` (`g_ICARUScb.c:1025,1972,3058`), as do train
///   path lookups (`g_mover.c:1826`) and `asteroid_field_think`'s target
///   (`g_trigger.c:1796`). The `runicarus` tail runs inside this scope too, so
///   task-manager callbacks are covered.
///
/// The pristine body is the only dispatcher of `ent->think`, so one hook covers
/// every thinker.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_RunThink` argument.
pub unsafe extern "C" fn g_run_think(ent: usize) {
    // SAFETY: trampoline attached at GAME_INIT; arg forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_run_think);
    // `enabled()` must not run under the state lock (it reads a cvar
    // engine-side); an unattributable think is the pristine call.
    if ent == 0 || !crate::state::instances_enabled() {
        unsafe { original(ent) };
        return;
    }
    let previous = crate::tffa::open_acting_scope(ent);
    // SAFETY: trampoline attached at GAME_INIT; pristine argument forwarded.
    unsafe { original(ent) };
    crate::tffa::close_acting_scope(previous);
}

/// `G_RunMissile(gentity_t *ent)` wrapper (D-006 extension world queries, S9):
/// the missile's trajectory, impact (`G_MissileImpact` → `G_RadiusDamage`) and
/// its own think run in the missile's acting scope. A missile carries no
/// instance of its own, but its `r.ownerNum` does, so the scope resolves to the
/// firing player's match: the blast's `G_RadiusDamage`/`G_RadiusList` box query
/// then only sees that instance's entities, and a foreign instance's door or
/// breakable can no longer be damaged from the explosion of a rocket fired in
/// another match.
///
/// # Safety
///
/// Entered from the game module with the pristine `G_RunMissile` argument.
pub unsafe extern "C" fn g_run_missile(ent: usize) {
    // SAFETY: trampoline attached at GAME_INIT; arg forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_g_run_missile);
    if ent == 0 || !crate::state::instances_enabled() {
        unsafe { original(ent) };
        return;
    }
    let previous = crate::tffa::open_acting_scope(ent);
    // SAFETY: trampoline attached at GAME_INIT; pristine argument forwarded.
    unsafe { original(ent) };
    crate::tffa::close_acting_scope(previous);
}

/// `team_t TeamCount(int ignoreClientNum, team_t team)` wrapper (parallel TFFA
/// auto team balance): with the feature on, the census is scoped to one
/// instance, so `PickTeam` (the game's own auto pick behind `team free`/empty
/// and `g_teamAutoJoin`) balances the joining client's instance and `SetTeam`'s
/// `g_teamForceBalance` check agrees with that pick instead of refusing it
/// against a level-wide count. Falls through to the pristine count when the
/// feature is off or the census has no instance context.
///
/// # Safety
///
/// Entered from the game module with the pristine `TeamCount` argument list.
pub unsafe extern "C" fn team_count(ignore_client_num: c_int, team: c_int) -> c_int {
    if let Some(count) = crate::tffa::instance_team_count(ignore_client_num, team) {
        return count;
    }
    // Detour missing (attach failed or raced with detach): fail closed rather
    // than calling a null trampoline.
    if crate::patch::GAME_HOOKS[18].original() == 0 {
        return 0;
    }
    // SAFETY: trampoline attached at GAME_INIT; arguments forwarded unchanged.
    let original = original_call(crate::hooks::game_hook_original_team_count);
    unsafe { original(ignore_client_num, team) }
}

/// `qboolean ScoreIsTied(void)` wrapper (parallel TFFA): the pristine
/// `CheckExitRules` consults it before the timelimit check, so answering
/// "tied" keeps the game module from ending the map on its own. TFFA owns the
/// shared timelimit per match instead (`tffa::on_run_frame_post`): an untied
/// match ends at the limit, a tied match keeps playing until a frag separates
/// the teams, and the map enters the normal intermission once no tied match
/// with players remains. This also skips the pristine global fraglimit exits,
/// which the proxy owns per match for the same reason.
///
/// # Safety
///
/// Entered from the game module with no arguments.
pub unsafe extern "C" fn score_is_tied() -> c_int {
    if crate::state::instances_enabled() {
        // "Tied": CheckExitRules returns before the timelimit/fraglimit
        // checks. The proxy runs them per match.
        return 1;
    }
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_score_is_tied);
    unsafe { original() }
}

// ---------------------------------------------------------------------------
// CheckIntermissionExit / AdjustTournamentScores — stock duel suppression
// ---------------------------------------------------------------------------

/// `void CheckIntermissionExit(void)` wrapper (D-025): while the duel ladder
/// runs, the stock 2 s/4 s intermission cycle is a no-op. The pristine body
/// would move the "loser" to spectator and pull a spectator in at 2 s, then
/// call `ExitLevel` → `map_restart` at 4 s; the ladder drives its own board
/// window and arms its own round restart instead.
///
/// # Safety
///
/// Entered from the game module with no arguments.
pub unsafe extern "C" fn check_intermission_exit() {
    if crate::duel::suppress_stock_intermission() {
        return;
    }
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_check_intermission_exit);
    unsafe { original() };
}

/// `void AdjustTournamentScores(void)` wrapper (D-025): the pristine
/// `BeginIntermission` calls it to add a win/loss to the top two scorers. The
/// ladder records its own W/L and injects it into per-viewer `CS_PLAYERS`;
/// no-opping the write keeps `sess.wins` at 0, so `DuelLimitHit` stays inert.
///
/// # Safety
///
/// Entered from the game module with no arguments.
pub unsafe extern "C" fn adjust_tournament_scores() {
    if crate::duel::suppress_stock_intermission() {
        return;
    }
    // SAFETY: trampoline attached at GAME_INIT.
    let original = original_call(crate::hooks::game_hook_original_adjust_tournament_scores);
    unsafe { original() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_score_matches_proxy() {
        // `%d/%d(^3%+d^7) [^5%.2f^7]` with colors from q_shared.h.
        assert_eq!(format_score(3, 1), "3/1(^3+2^7) [^53.00^7]");
        assert_eq!(format_score(0, 1), "0/1(^3-1^7) [^50.00^7]");
        assert_eq!(format_score(2, 2), "2/2(^3+0^7) [^51.00^7]");
        assert_eq!(format_score(5, 2), "5/2(^3+3^7) [^52.50^7]");
    }

    #[test]
    fn printf_str_reproduces_strncpyz_then_field() {
        // Q_strncpyz(dst, src, size) + `%<width>.<width>s`.
        assert_eq!(printf_str("abc", 36, 15), "            abc");
        assert_eq!(
            printf_str("abcdefghijklmnopqrstuvwxyz0123456789ABCDEF", 36, 15),
            "abcdefghijklmno"
        );
        // kd: Q_strncpyz size 28 (max 27) then %28.28s.
        assert_eq!(printf_str("12/3(^3+9^7) [^54.00^7]", 28, 28).len(), 28);
        // tk: Com_sprintf size 9 (max 8) then %9.9s → 6 spaces + "2/1".
        assert_eq!(printf_str("2/1", 9, 9), "      2/1");
    }

    #[test]
    fn strip_color_removes_color_escapes() {
        let mut s = *b"^3red^7";
        utils::strip_color(&mut s);
        assert_eq!(&s[..4], b"red\0");
    }
}
