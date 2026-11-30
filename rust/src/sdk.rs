//! SDK ABI surface the proxy must reproduce exactly.
//!
//! Every number and layout here is either
//!   - an SDK enum ordinal (verified by compiling `g_public.h` with the i386
//!     toolchain, `tools/` oracle), or
//!   - a layout offset/size produced by the same compiler from the SDK headers
//!     (the pristine `original/jedi-academy-sdk/`; the former proxy `src/sdk/`
//!     subset was verified byte-identical to it for these types before the
//!     proxy source was removed — see `docs/architecture.md` and U-003).
//!
//! Do not change a value without re-running the layout oracle and updating the
//! corresponding unit test.
#![allow(dead_code)] // version-locked reference table; the cfg(test) pins gate it

use core::ffi::c_char;

// ---------------------------------------------------------------------------
// Constants (SDK `q_shared.h` / `g_local.h` / `qcommon.h`)
// ---------------------------------------------------------------------------

pub const MAX_CLIENTS: usize = 32;
pub const MAX_NETNAME: usize = 36;
pub const MAX_INFO_STRING: usize = 1024;
pub const MAX_STRING_CHARS: usize = 1024;
pub const MAX_TOKEN_CHARS: usize = 1024;
pub const MAX_CVAR_VALUE_STRING: usize = 256;
pub const MAX_OSPATH: usize = 4096; // PATH_MAX on Linux
pub const CVAR_ARCHIVE: u32 = 0x0000_0001;
/// `CVAR_SERVERINFO` (`q_shared.h:1786`): included in `CS_SERVERINFO`.
pub const CVAR_SERVERINFO: u32 = 0x0000_0004;
/// `CVAR_ROM` (`q_shared.h:1794`): display only, set by code with a forced
/// `Cvar_Set` but never from the console.
pub const CVAR_ROM: u32 = 0x0000_0040;
pub const Q_COLOR_ESCAPE: u8 = b'^';
/// `BIG_INFO_STRING` (`q_shared.h:360`) — bounds the tokenizer copy.
pub const BIG_INFO_STRING: usize = 8192;

// server.h / q_shared.h / qcommon.h constants the hook layer reads.
pub const MAX_GENTITIES: usize = 1024;
pub const MAX_STRING_TOKENS: usize = 1024;
pub const PACKET_BACKUP: usize = 32;
pub const PACKET_MASK: usize = PACKET_BACKUP - 1;
pub const MAX_RELIABLE_COMMANDS: usize = 128;
pub const MAX_QPATH: usize = 64;
pub const MAX_NAME_LENGTH: usize = 32;

// clientState_t (server.h:96-103).
pub const CS_FREE: i32 = 0;
pub const CS_ZOMBIE: i32 = 1;
pub const CS_CONNECTED: i32 = 2;
pub const CS_PRIMED: i32 = 3;
pub const CS_ACTIVE: i32 = 4;

/// `clc_move` (binary: `SV_ExecuteClientMessage` dispatches `c == 2` to
/// `SV_UserMove` with `delta = 1`).
pub const CLC_MOVE: i32 = 2;
/// `clc_moveNoDelta` (dispatched with `delta = 0`).
pub const CLC_MOVE_NO_DELTA: i32 = 3;

// team_t (bg_public.h:997-1003).
pub const TEAM_FREE: i32 = 0;
pub const TEAM_RED: i32 = 1;
pub const TEAM_BLUE: i32 = 2;
pub const TEAM_SPECTATOR: i32 = 3;
pub const TEAM_NUM_TEAMS: i32 = 4;

/// Game types (`bg_public.h:185-197`): duel modes allow spectators to call
/// votes (`Cmd_CallVote_f`, `g_cmds.c:1906-1913`).
pub const GT_FFA: i32 = 0;
pub const GT_DUEL: i32 = 3;
pub const GT_POWERDUEL: i32 = 4;

/// `PSG_VOTED` (`g_local.h:430-432`): the client already cast its vote.
pub const PSG_VOTED: u32 = 1 << 0;
/// `MAX_VOTE_COUNT` (`g_local.h:436`): votes one client may call.
pub const MAX_VOTE_COUNT: i32 = 3;

/// `TEAM_MAXOVERLAY` (`bg_public.h:1031`): the stock `tinfo` parser's array
/// size in every cgame (`sortedTeamPlayers[TEAM_MAXOVERLAY]`). A `tinfo` count
/// above this overflows a stock cgame's array (its parser has no bounds check)
/// and makes a TaystJK cgame drop the client (`trap_Error`).
pub const TEAM_MAXOVERLAY: usize = 32;

// gametype_t (bg_public.h:183-198): the team modes the proxy features apply to.
pub const GT_TEAM: i32 = 6;
pub const GT_CTF: i32 = 8;

// clientConnected_t (g_local.h:366-371): `pers.connected` values.
pub const CON_DISCONNECTED: i32 = 0;
/// Fully connected (pristine `numPlayingClients` counts only this state).
pub const CON_CONNECTED: i32 = 2;

// PERS_* (server.h:16-18), STAT_* (q_shared.h) used by the stats printer.
pub const PERS_SCORE: usize = 0;
pub const PERS_TEAM: usize = 3;
pub const PERS_KILLED: usize = 8;
pub const STAT_HEALTH: usize = 0;
pub const STAT_ARMOR: usize = 5;

// angles indices (SDK `q_shared.h:374-376`)
pub const PITCH: usize = 0;
pub const YAW: usize = 1;
pub const ROLL: usize = 2;

// force powers (SDK `q_shared.h:590-612`)
pub const FP_LEVITATION: u8 = 1;
pub const NUM_FORCE_POWERS: u8 = 18;

/// Version string the engine must report in its `version` cvar
/// (`Proxy_Header.hpp:31`, matches `linuxjampded`'s `JAmp: v1.0.1.1 …`).
pub const ORIGINAL_ENGINE_VERSION: &str = "JAmp: v1.0.1.1 linux-i386 Nov 10 2003";

/// Name the pristine game module is installed under next to the proxy.
pub const ORIGINAL_LIBRARY_NAME: &str = "jampgame_original.so";
/// Subdirectory the engine loads game modules from when `fs_game` is unset.
pub const DEFAULT_BASE_GAME_FOLDER_NAME: &str = "base";

// ---------------------------------------------------------------------------
// System trap ordinals (SDK `gameImport_t`, `g_public.h:102-276`)
//
// Consecutive from `G_PRINT = 0` up to the `G_MEMSET = 100` re-anchor; the
// values below were produced by compiling the SDK header (oracle), not by hand.
// Only the traps the proxy itself uses are listed.
// ---------------------------------------------------------------------------

/// `G_PRINT` (`g_public.h:105`): `void trap_Print(const char *string)` — the
/// server console. During an rcon packet the engine has a `Com_BeginRedirect`
/// open, so the text is sent back to the remote admin.
pub const G_PRINT: i32 = 0;
pub const G_CVAR_REGISTER: i32 = 5;
pub const G_CVAR_UPDATE: i32 = 6;
pub const G_CVAR_SET: i32 = 7;
pub const G_CVAR_VARIABLE_INTEGER_VALUE: i32 = 8;
pub const G_CVAR_VARIABLE_STRING_BUFFER: i32 = 9;
pub const G_ARGV: i32 = 11;
pub const G_LOCATE_GAME_DATA: i32 = 17;
pub const G_DROP_CLIENT: i32 = 18;
pub const G_SEND_SERVER_COMMAND: i32 = 19;
pub const G_SET_CONFIGSTRING: i32 = 20;
pub const G_GET_CONFIGSTRING: i32 = 21;
pub const G_GET_USERINFO: i32 = 22;
pub const G_SET_USERINFO: i32 = 23;
pub const G_GET_USERCMD: i32 = 40;
/// `G_SEND_CONSOLE_COMMAND(int exec_when, const char *text)` (`g_public.h:138`,
/// enum-counted 16). S14 screens the vote's `EXEC_APPEND clientkick`.
pub const G_SEND_CONSOLE_COMMAND: i32 = 16;
/// `cbufExec_t` (`qcommon.h`): execute the command now, or append it to the
/// buffer that `Cbuf_Execute` drains next.
pub const EXEC_NOW: i32 = 0;
pub const EXEC_APPEND: i32 = 2;
pub const G_NAV_FREE: i32 = 201;
/// `G_NAV_LOAD` (`g_public.h:298-300`, right after `G_NAV_FREE`): the game's
/// single nav load (`g_main.c:1034`).
pub const G_NAV_LOAD: i32 = 202;

/// Trace-family traps (`g_public.h:182-185,235`; compiled-oracle verified —
/// `G_TRACE` 27, `G_G2TRACE` 28, `G_TRACECAPSULE` 49, all forwarding to
/// `SV_Trace(results, start, mins, maxs, end, passEntityNum=args[6],
/// contentmask=args[7], …)` per `sv_game.cpp:599-606`). All share the same
/// word layout, so the parallel-TFFA physics isolation intercepts them
/// together.
pub const G_TRACE: i32 = 27;
pub const G_G2TRACE: i32 = 28;
pub const G_TRACECAPSULE: i32 = 49;
/// `G_LINKENTITY` (`g_public.h:199`; enum-counted 34) — links a gentity into
/// the engine's world/area lists. The clone pass links each copy through the
/// engine rather than hand-rolling movement code.
pub const G_LINKENTITY: i32 = 34;
/// `G_UNLINKENTITY` (`g_public.h:204`; enum-counted 35).
pub const G_UNLINKENTITY: i32 = 35;
/// `G_ENTITIES_IN_BOX` (`g_public.h:207`; enum-counted 36, right after
/// `G_UNLINKENTITY` 35 and before `G_GET_USERCMD` 40): the engine fills the
/// game's `int *list` with the linked entities whose bounding box overlaps
/// `mins..maxs` and returns the count. Filtering keeps only the acting scope's
/// entities (S9 world-query gate).
pub const G_ENTITIES_IN_BOX: i32 = 36;
/// `G_ENTITY_CONTACT` (`g_public.h:211`; enum-counted 37): exact brush-model
/// contact test against one gentity.
pub const G_ENTITY_CONTACT: i32 = 37;
/// `G_ENTITY_CONTACTCAPSULE` (`g_public.h:236`; enum-counted 50, right after
/// `G_TRACECAPSULE` 49): the capsule variant of `G_ENTITY_CONTACT`.
pub const G_ENTITY_CONTACTCAPSULE: i32 = 50;

// Ghoul2 traps (`g_public.h:507-569`, enum-counted from
// `BOTLIB_PC_SOURCE_FILE_AND_LINE` = 581; `G_R_REGISTERSKIN` = 582). S19
// answers a null instance without entering the engine, which dereferences it
// without a test.
//
// The first block takes the instance as the first argument and returns 0 when
// it is null.
pub const G_G2_HAVEWEGHOULMODELS: i32 = 585;
pub const G_G2_SETMODELS: i32 = 586;
pub const G_G2_GETBOLT: i32 = 587;
pub const G_G2_GETBOLT_NOREC: i32 = 588;
pub const G_G2_GETBOLT_NOREC_NOROT: i32 = 589;
pub const G_G2_SETSKIN: i32 = 591;
pub const G_G2_SIZE: i32 = 592;
pub const G_G2_SETBOLTINFO: i32 = 594;
pub const G_G2_ANGLEOVERRIDE: i32 = 595;
pub const G_G2_PLAYANIM: i32 = 596;
pub const G_G2_GETBONEANIM: i32 = 597;
pub const G_G2_GETGLANAME: i32 = 598;
pub const G_G2_SETROOTSURFACE: i32 = 608;
pub const G_G2_SETSURFACEONOFF: i32 = 609;
pub const G_G2_SETNEWORIGIN: i32 = 610;
pub const G_G2_DOESBONEEXIST: i32 = 611;
pub const G_G2_ABSURDSMOOTHING: i32 = 613;
pub const G_G2_SETRAGDOLL: i32 = 614;
pub const G_G2_ANIMATEG2MODELS: i32 = 615;
pub const G_G2_RAGPCJCONSTRAINT: i32 = 616;
pub const G_G2_RAGPCJGRADIENTSPEED: i32 = 617;
pub const G_G2_RAGEFFECTORGOAL: i32 = 618;
pub const G_G2_GETRAGBONEPOS: i32 = 619;
pub const G_G2_RAGEFFECTORKICK: i32 = 620;
pub const G_G2_RAGFORCESOLVE: i32 = 621;
pub const G_G2_SETBONEIKSTATE: i32 = 622;
pub const G_G2_IKMOVE: i32 = 623;
pub const G_G2_REMOVEBONE: i32 = 624;
pub const G_G2_ATTACHINSTANCETOENTNUM: i32 = 625;
pub const G_G2_OVERRIDESERVER: i32 = 628;
pub const G_G2_GETSURFACENAME: i32 = 629;

/// These return -1 for a null instance.
pub const G_G2_ADDBOLT: i32 = 593;
pub const G_G2_GETSURFACERENDERSTATUS: i32 = 612;

/// `(void* from, void* to)`; either null returns 0.
pub const G_G2_COPYGHOUL2INSTANCE: i32 = 599;
pub const G_G2_DUPLICATEGHOUL2INSTANCE: i32 = 601;
/// `(void* from, int modelFrom, void* to, int modelTo)`; `from` or `to` null
/// returns 0.
pub const G_G2_COPYSPECIFICGHOUL2MODEL: i32 = 600;

/// `(CollisionRecord_t*, void* instance, …)`; a null instance returns 0.
pub const G_G2_COLLISIONDETECT: i32 = 606;
pub const G_G2_COLLISIONDETECTCACHE: i32 = 607;

/// `(void** instancePtr, …)`; a null pointer, or a null `*pointer`, returns 0.
pub const G_G2_HASGHOUL2MODELONINDEX: i32 = 602;
pub const G_G2_REMOVEGHOUL2MODEL: i32 = 603;
pub const G_G2_REMOVEGHOUL2MODELS: i32 = 604;

/// `trap_Milliseconds` ordinal (`g_public.h:110`).
pub const G_MILLISECONDS: i32 = 2;

/// `svc_download` byte written to download-error messages (`qcommon.h:141`).
pub const SVC_DOWNLOAD: i32 = 6;

/// `errorParm_t::ERR_DROP` (`q_shared.h:425`).
pub const ERR_DROP: i32 = 1;

/// `TAG_BSP_DISKIMAGE` (`tags.hpp:38`; `TAGDEF(ALL)` 0, `BOTLIB` 1,
/// `CLIENTS` 2, `BOTGAME` 3, `DOWNLOAD` 4, `GENERAL` 5, `CLIPBOARD` 6,
/// `SND_MP3STREAMHDR` 7, `SND_DYNAMICMUSIC` 8, `BSP_DISKIMAGE` 9). S20 frees
/// this tag after `GAME_INIT` (sub-BSP images the engine leaves behind).
pub const TAG_BSP_DISKIMAGE: i32 = 9;

// ---------------------------------------------------------------------------
// vmMain commands (SDK `gameExport_t`, `g_public.h:735+`)
// ---------------------------------------------------------------------------

pub const GAME_INIT: i32 = 0;
pub const GAME_SHUTDOWN: i32 = 1;
pub const GAME_CLIENT_CONNECT: i32 = 2;
pub const GAME_CLIENT_BEGIN: i32 = 3;
pub const GAME_CLIENT_USERINFO_CHANGED: i32 = 4;
pub const GAME_CLIENT_DISCONNECT: i32 = 5;
pub const GAME_CLIENT_COMMAND: i32 = 6;
pub const GAME_RUN_FRAME: i32 = 8;
/// `GAME_CONSOLE_COMMAND` (`g_public.h`): the engine hands a command it does not
/// know to the game module (`qcommon/cmd_console.cpp:122` → `SV_GameCommand`).
/// The rcon path reaches it through `SVC_RemoteCommand` → `Cmd_ExecuteString`.
/// Returning qtrue stops the engine from treating the line as a server chat.
pub const GAME_CONSOLE_COMMAND: i32 = 9;

// ---------------------------------------------------------------------------
// Layout oracle: sizes/offsets produced by compiling the SDK headers with the
// i386 toolchain (g++ 12, Debian bookworm i386). The `cfg(test)` constants are
// the regression-gate pins consumed by the unit tests at the bottom of this
// file; the ones used by production code sit next to the fields they describe.
// Do not "optimise" the structures below away from these.
// ---------------------------------------------------------------------------

/// `sizeof(gentity_t) == 1516`, `offsetof(gentity_t, client) == 864`
/// (SDK `g_local.h:133`).
pub const SIZEOF_GENTITY: usize = 1516;
pub const OFFSET_GENTITY_CLIENT: usize = 864;

/// `offsetof(gclient_t, saber)` — the server-side saber info, including the
/// hilt's `soundLoop` game sound index (the same value `w_saber.c:7039` copies
/// to a floating saber entity's `s.loopSound`).
pub const OFFSET_GCLIENT_SABER: usize = 1952;
/// `sizeof(saberInfo_t)` (SDK `q_shared.h`) — the stride between
/// `gclient_t.saber[0]` and `saber[1]`.
pub const SIZEOF_SABER_INFO: usize = 2156;
/// `offsetof(saberInfo_t, soundLoop)` — game sound index of the hum.
pub const OFFSET_SABER_SOUND_LOOP: usize = 204;
/// `offsetof(saberInfo_t, numBlades)` — blades actually configured for this
/// saber (0-8).
pub const OFFSET_SABER_NUM_BLADES: usize = 212;
/// `offsetof(saberInfo_t, blade)` — `bladeInfo_t blade[MAX_BLADES]`.
pub const OFFSET_SABER_BLADE: usize = 216;
/// `sizeof(bladeInfo_t)` — stride between `saber.blade[i]` entries.
pub const SIZEOF_BLADE_INFO: usize = 204;
/// `offsetof(bladeInfo_t, active)` (`qboolean`) — the blade is switched on.
pub const OFFSET_BLADE_ACTIVE: usize = 0;
/// `offsetof(bladeInfo_t, length)` — rendered/active blade length, in world
/// units (`0` when the blade is off).
pub const OFFSET_BLADE_LENGTH: usize = 12;
/// `offsetof(bladeInfo_t, muzzlePoint)` — world position of the blade base
/// (the hilt), updated server-side by `WP_SaberPositionUpdate`
/// (`w_saber.c:7655`, run from `g_main.c:4051`).
pub const OFFSET_BLADE_MUZZLE_POINT: usize = 28;
/// `offsetof(bladeInfo_t, muzzleDir)` — unit direction from the hilt toward the
/// blade tip.
pub const OFFSET_BLADE_MUZZLE_DIR: usize = 52;
/// `MAX_BLADES` (`q_shared.h`) — maximum blades in one `saberInfo_t`.
pub const MAX_BLADES: usize = 8;
/// `MAX_SABERS` (`q_shared.h`) — `gclient_t.saber` entries (right/left hand).
pub const MAX_SABERS: usize = 2;

/// `sizeof(gclient_t) == 7232`, `offsetof(gclient_t, pers) == 1552`,
/// `offsetof(clientPersistant_t, netname) == 48` (SDK `g_local.h:440,535`).
#[allow(dead_code)] // sizeof pin; offsets below are what production code reads
pub const SIZEOF_GCLIENT: usize = 7232;
pub const OFFSET_GCLIENT_PERS: usize = 1552;
pub const OFFSET_PERS_NETNAME: usize = 48;

/// `offsetof(gentity_t, s)` — entityState_t.
pub const OFFSET_GENTITY_S: usize = 0;
/// `offsetof(gentity_t, playerState)` — `playerState_t*`.
pub const OFFSET_GENTITY_PLAYER_STATE: usize = 532;
/// `offsetof(gentity_t, damageRedirect)`.
pub const OFFSET_GENTITY_DAMAGE_REDIRECT: usize = 1488;

/// `entityState_t` field offsets inside `gentity_t.s` (`s` at 0, SDK
/// `q_shared.h:2670-2832` PC layout; `clientNum` at 232 matches the existing
/// `OFFSET_ENTITY_CLIENT_NUM` pin, which anchors the whole table).
pub const OFFSET_GENTITY_S_ETYPE: usize = 4;
/// `offsetof(entityState_t, eFlags)` (`q_shared.h` field order: `number` @0,
/// `eType` @4, `eFlags` @8 — the `OFFSET_GENTITY_S_ETYPE` pin anchors it).
pub const OFFSET_GENTITY_S_EFLAGS: usize = 8;
pub const OFFSET_GENTITY_S_OTHER_ENTITY_NUM: usize = 188;
pub const OFFSET_GENTITY_S_OTHER_ENTITY_NUM2: usize = 192;
/// `entityState_t.owner` (crosshair owner).
pub const OFFSET_GENTITY_S_OWNER: usize = 280;
/// `entityShared_t.r.ownerNum`: `r` starts at 560
/// (`sizeof(entityState_t)` 532 + playerState* 4 + Vehicle* 4 + ghoul2 4 +
/// localAnimIndex 4 + modelScale 12), `ownerNum` 100 bytes into `r`
/// (linked 0, linkcount 4, svFlags 8, singleClient 12, bmodel 16, mins 20,
/// maxs 32, contents 44, absmin 48, absmax 60, currentOrigin 72,
/// currentAngles 84, mIsRoffing 96, ownerNum 100).
pub const OFFSET_GENTITY_R_OWNER: usize = 660;
/// `entityShared_t.mins` (`r` at 560 + `mins` 20) — local bounding-box minimum
/// relative to `currentOrigin`. For a player the game sets this to
/// `playerMins = {-15,-15,-24}` (`g_client.c`).
pub const OFFSET_GENTITY_R_MINS: usize = 580;
/// `entityShared_t.maxs` (`r` at 560 + `maxs` 32) — local bounding-box maximum.
/// For a player: `playerMaxs = {15,15,40}` (`g_client.c`).
pub const OFFSET_GENTITY_R_MAXS: usize = 592;
/// `entityShared_t.contents` (`r` at 560 + `contents` 44). The parallel-TFFA
/// trace isolation zeroes this field for cross-match entities for the
/// duration of a single `SV_Trace`.
pub const OFFSET_GENTITY_R_CONTENTS: usize = 604;
/// `entityShared_t.linked` (`r` at 560, first field).
pub const OFFSET_GENTITY_R_LINKED: usize = 560;

/// `offsetof(entityState_t, number)` — the entity's own slot index.
pub const OFFSET_GENTITY_S_NUMBER: usize = 0;
/// `entityState_t.pos` (`trajectory_t`) — mover world position.
pub const OFFSET_GENTITY_S_POS: usize = 16;
/// `entityState_t.apos` — mover world angles.
pub const OFFSET_GENTITY_S_APOS: usize = 52;
/// `entityState_t.time` (trajectory timing).
pub const OFFSET_GENTITY_S_TIME: usize = 88;
/// `entityState_t.time2`.
pub const OFFSET_GENTITY_S_TIME2: usize = 92;
/// `entityState_t.modelindex` — `*N` bmodel for movers.
pub const OFFSET_GENTITY_S_MODELINDEX: usize = 224;
/// `entityState_t.modelindex2`.
pub const OFFSET_GENTITY_S_MODELINDEX2: usize = 228;
/// `entityState_t.solid`.
pub const OFFSET_GENTITY_S_SOLID: usize = 268;
/// `entityState_t.weapon` (`byte`) — `WP_SABER` when a drawn saber is in hand.
pub const OFFSET_GENTITY_S_WEAPON: usize = 296;
/// `entityState_t.saberHolstered` (`byte`): `0`/`1` draw the blade, `2` hides
/// it (`cg_players.c:9940`). Also gates the client's native saber hum.
pub const OFFSET_GENTITY_S_SABER_HOLSTERED: usize = 256;
/// `entityState_t.saberInFlight` (`byte`) — the floating (thrown) saber case.
pub const OFFSET_GENTITY_S_SABER_IN_FLIGHT: usize = 240;
/// `entityState_t.loopSound` (`byte`) — game sound index the client loops at
/// the entity (`CG_EntityEffects`).
pub const OFFSET_GENTITY_S_LOOP_SOUND: usize = 204;
/// `offsetof(entityState_t, iModelScale)` — PC `int` (`q_shared.h:2764`);
/// `0` means 100%, `1` means 1% (`cg_players.c` divides by 100).
pub const OFFSET_GENTITY_S_IMODEL_SCALE: usize = 332;
/// `offsetof(entityState_t, pos.trBase)` (`pos` @16, `trajectory_t.trBase` @12).
/// The current world position of a player entity, which the FOV wedge test
/// reads.
pub const OFFSET_GENTITY_S_POS_TRBASE: usize = 28;
/// `entityState_t.trickedentindex` … `trickedentindex4` (`q_shared.h:2688-2691`):
/// per-viewer bitmasks (16 clients each) of the clients the entity is
/// mind-tricking (`CG_IsMindTricked`, `cg_players.c:6369`).
pub const OFFSET_GENTITY_S_TRICKED_1: usize = 152;
pub const OFFSET_GENTITY_S_TRICKED_2: usize = 156;
pub const OFFSET_GENTITY_S_TRICKED_3: usize = 160;
pub const OFFSET_GENTITY_S_TRICKED_4: usize = 164;

/// `EF_DEAD` (`bg_public.h:554`, `1<<1`).
pub const EF_DEAD: i32 = 1 << 1;
/// `EF_NODRAW` (`bg_public.h:574`, `1<<8`): the client skips the entity's
/// model but keeps processing its snapshot events.
pub const EF_NODRAW: i32 = 1 << 8;

// `gentity_t` fields the per-instance world-entity clone pass reads/copies
// (i386 layout oracle, 2026-10-18: `sizeof == 1516`, `r == 560`, `client == 864`
// anchor the table). Only enough to decide the "interactive" predicate, copy a
// source entity, and re-point team/train links.
pub const OFFSET_GENTITY_TARGETNAME: usize = 796;
/// `gentity_t.classname` — `char*`.
pub const OFFSET_GENTITY_CLASSNAME: usize = 800;
/// `gentity_t.spawnflags`.
pub const OFFSET_GENTITY_SPAWNFLAGS: usize = 888;
/// `gentity_t.flags` (FL_*).
pub const OFFSET_GENTITY_FLAGS: usize = 960;
/// `gentity_t.neverFree` (`qboolean`).
pub const OFFSET_GENTITY_NEVER_FREE: usize = 956;
/// `gentity_t.freetime` — `level.time` when the slot was freed.
pub const OFFSET_GENTITY_FREETIME: usize = 972;
/// `gentity_t.clipmask`.
pub const OFFSET_GENTITY_CLIPMASK: usize = 996;
/// `gentity_t.inuse` (`qboolean`) — slot occupancy.
pub const OFFSET_GENTITY_INUSE: usize = 880;
/// `gentity_t.moverState` (`moverState_t`).
pub const OFFSET_GENTITY_MOVER_STATE: usize = 1012;
/// `gentity_t.parent` — mover owner (buttons/plats).
pub const OFFSET_GENTITY_PARENT: usize = 1036;
/// `gentity_t.nextTrain` (`func_train` chain).
pub const OFFSET_GENTITY_NEXT_TRAIN: usize = 1040;
/// `gentity_t.prevTrain`.
pub const OFFSET_GENTITY_PREV_TRAIN: usize = 1044;
/// `gentity_t.pos1` — mover rest position.
pub const OFFSET_GENTITY_POS1: usize = 1048;
/// `gentity_t.pos2` — mover activated position.
pub const OFFSET_GENTITY_POS2: usize = 1060;
/// `gentity_t.target` — `targetname` of entities this one triggers.
pub const OFFSET_GENTITY_TARGET: usize = 1096;
/// `gentity_t.target2`.
pub const OFFSET_GENTITY_TARGET2: usize = 1100;
/// `gentity_t.team` — shared team name for teamchain movers/doors.
pub const OFFSET_GENTITY_TEAM: usize = 1120;
/// `gentity_t.target_ent` — the resolved entity a turret/missile shoots or
/// mirrors (`g_turret.c:787`). A clone-set-internal pointer like the rest.
pub const OFFSET_GENTITY_TARGET_ENT: usize = 1132;
/// `gentity_t.nextthink`.
pub const OFFSET_GENTITY_NEXTTHINK: usize = 1188;
/// `gentity_t.think` — `void (*)(gentity_t*)`.
pub const OFFSET_GENTITY_THINK: usize = 1192;
/// `gentity_t.reached`.
pub const OFFSET_GENTITY_REACHED: usize = 1196;
/// `gentity_t.blocked`.
pub const OFFSET_GENTITY_BLOCKED: usize = 1200;
/// `gentity_t.touch` — `void (*)(gentity_t*, gentity_t*, trace_t*)`.
pub const OFFSET_GENTITY_TOUCH: usize = 1204;
/// `gentity_t.use` — `void (*)(gentity_t*, gentity_t*, gentity_t*)`.
pub const OFFSET_GENTITY_USE: usize = 1208;
/// `gentity_t.die`.
pub const OFFSET_GENTITY_DIE: usize = 1216;
/// `gentity_t.takedamage` (`qboolean`).
pub const OFFSET_GENTITY_TAKEDAMAGE: usize = 1236;
/// `gentity_t.count`.
pub const OFFSET_GENTITY_COUNT: usize = 1360;
/// `gentity_t.chain`.
pub const OFFSET_GENTITY_CHAIN: usize = 1372;
/// `gentity_t.teamchain` — next entity in a mover team.
pub const OFFSET_GENTITY_TEAMCHAIN: usize = 1388;
/// `gentity_t.teammaster` — team captain of a mover team.
pub const OFFSET_GENTITY_TEAMMASTER: usize = 1392;
/// `gentity_t.wait` — mover wait time.
pub const OFFSET_GENTITY_WAIT: usize = 1408;
/// `gentity_t.delay`.
pub const OFFSET_GENTITY_DELAY: usize = 1416;
/// `gentity_t.genericValue1`.
pub const OFFSET_GENTITY_GENERIC_VALUE1: usize = 1420;
/// `gentity_t.m_pVehicle` (`void*`, a Ghoul2/NPC-only field) — one of the
/// "cannot be duplicated" markers the eligibility scan looks for.
pub const OFFSET_GENTITY_M_P_VEHICLE: usize = 536;
/// `gentity_t.ghoul2` (`void*`) — the server-side Ghoul2 model instance of an
/// NPC/actor. Shared with a naive copy, so a cloned NPC would animate as one
/// entity and free the other's model (`G_FreeEntity`,
/// `g_utils.c:960-966`).
pub const OFFSET_GENTITY_GHOUL2: usize = 540;
/// `gentity_t.enemy` — runtime "who is using/blocking me" (a player usually),
/// or the training chain link. Remapped inside a clone set only.
pub const OFFSET_GENTITY_ENEMY: usize = 1376;
/// `gentity_t.lastEnemy`.
pub const OFFSET_GENTITY_LAST_ENEMY: usize = 1380;
/// `gentity_t.activator`.
pub const OFFSET_GENTITY_ACTIVATOR: usize = 1384;

/// `clientSnapshot_t` viewer: `areabytes(0) + areabits[32](4) + ps(36)`,
/// `playerState_t.clientNum` at +172 → frame+208 (SDK `server.h:96-114`,
/// `MAX_MAP_AREA_BYTES` 32 from `q_shared.h:416`).
pub const OFFSET_SNAPSHOT_FRAME_AREABYTES: usize = 0;
pub const OFFSET_SNAPSHOT_FRAME_AREABITS: usize = 4;
pub const OFFSET_SNAPSHOT_FRAME_PS: usize = 36;
pub const OFFSET_SNAPSHOT_FRAME_VPS: usize = 1588;
pub const OFFSET_SNAPSHOT_FRAME_NUM_ENTITIES: usize = 3140;
pub const OFFSET_SNAPSHOT_FRAME_FIRST_ENTITY: usize = 3144;
pub const OFFSET_SNAPSHOT_FRAME_PS_CLIENT_NUM: usize = 208;
/// `offsetof(clientSnapshot_t, ps.viewangles)` — `ps` starts at 36
/// (`areabytes` 4 + `areabits[MAX_MAP_AREA_BYTES]` 32) and `viewangles` is 184
/// bytes into `playerState_t`; `ps.clientNum` (172) pins the base.
pub const OFFSET_SNAPSHOT_FRAME_PS_VIEWANGLES: usize = 220;
/// `snapshotEntityNumbers_t` (`sv_snapshot.cpp:264-268`):
/// `numSnapshotEntities` first, then `snapshotEntities[1024]`.
pub const OFFSET_SNAPSHOT_ENUMS_COUNT: usize = 0;
pub const OFFSET_SNAPSHOT_ENUMS_LIST: usize = 4;
pub const MAX_SNAPSHOT_ENTITIES: usize = 1024;

/// Entity numbers (`q_shared.h:1991-2016`, `GENTITYNUM_BITS` 10 on PC).
pub const ENTITYNUM_NONE: i32 = 1023;
pub const ENTITYNUM_WORLD: i32 = 1022;
/// `ENTITYNUM_MAX_NORMAL` (`q_shared.h:2016`) — the last ordinary slot is
/// `ENTITYNUM_MAX_NORMAL - 1`; `G_Spawn` `G_Error`s at this index
/// (`g_utils.c:835-845`), so usable entity slots are `[MAX_CLIENTS,
/// ENTITYNUM_MAX_NORMAL)`.
pub const ENTITYNUM_MAX_NORMAL: i32 = 1022;

/// `entityState_t.eType` base for temp events (`bg_public.h`: `ET_EVENTS`,
/// 18 on PC: GENERAL 0 .. FX 17). Temp entities have
/// `eType = ET_EVENTS + event`.
/// `entityType_t::ET_ITEM` (`bg_public.h`): an item entity. `LaunchItem`
/// (`g_items.c:2653`) marks a *dropped* item with `s.modelindex2 = 1`, which is
/// how the proxy tells a player's dropped item from a map item (S9).
pub const ET_ITEM: i32 = 2;
pub const ET_EVENTS: i32 = 18;

/// Map mover (`bg_public.h:1189-1208`: GENERAL 0, PLAYER 1, ITEM 2, MISSILE 3,
/// SPECIAL 4, HOLOCRON 5, **MOVER 6**): doors, plats, elevators, `func_rotating`.
pub const ET_MOVER: i32 = 6;

/// `WP_SABER` (`bg_weapons.h:13`, right after `WP_NONE`).
pub const WP_SABER: u8 = 1;

/// `ET_GENERAL` (`bg_public.h:1189`) — the default `eType` of entities that are
/// not players/items/movers/temp events (spawn points, `misc_model_static`,
/// lights, most `func_*` helpers).
pub const ET_GENERAL: i32 = 0;

/// `ET_NPC` (`bg_public.h:1202`) — a Ghoul2 actor. NPCs carry a debt the clone
/// pass cannot pay (a shared `ghoul2` model instance and a dynamically
/// allocated `client`), so a map holding an *interactive* NPC is not eligible
/// for per-instance worlds at all (all-or-nothing, D-006.6).
pub const ET_NPC: i32 = 13;

/// `CONTENTS_TRIGGER` (`surfaceflags.h:20`) carried in `r.contents` by every
/// `SP_trigger_*`/item (`g_trigger.c:13`, `g_items.c:1313`) — the mask
/// `G_TouchTriggers` passes to `trap_EntitiesInBox` (`g_active.c:516-548`, the
/// `0x400` immediate at `0x119c95` in the shipped module).
pub const CONTENTS_TRIGGER: i32 = 0x0000_0400;

/// `CONTENTS_SOLID` (`surfaceflags.h:10`) — the bit every brush mover (door,
/// plat, elevator) carries in `r.contents`, and the base of the movement masks
/// (`MASK_PLAYERSOLID`, `bg_public.h:1170`). Used by the trace gate: an entity
/// whose contents do not intersect the trace's `contentmask` is already skipped
/// by the engine (`sv_world.cpp:637`), so it needs no flip.
pub const CONTENTS_SOLID: i32 = 0x0000_0001;
/// `CONTENTS_LAVA` (`surfaceflags.h:11`).
pub const CONTENTS_LAVA: i32 = 0x0000_0002;
/// `CONTENTS_TERRAIN` (`surfaceflags.h:22`).
pub const CONTENTS_TERRAIN: i32 = 0x0000_1000;
/// `CONTENTS_SLIME` (`surfaceflags.h:30`).
pub const CONTENTS_SLIME: i32 = 0x0002_0000;
/// `MASK_OPAQUE` (`bg_public.h:1174`): what blocks a line of sight. Solid
/// geometry, opaque liquids and terrain; water and other non-opaque contents do
/// not. The anti-wallhack trace uses it as its `contentmask`.
pub const MASK_OPAQUE: i32 = CONTENTS_SOLID | CONTENTS_SLIME | CONTENTS_LAVA | CONTENTS_TERRAIN;

/// `CONTENTS_PLAYERCLIP` (`surfaceflags.h:14`) — invisible movement blockers.
/// The client's third-person camera collision includes them (`MASK_CAMERACLIP`,
/// `cg_view.c:13`), so the server's camera estimate must too.
pub const CONTENTS_PLAYERCLIP: i32 = 0x0000_0010;
/// `MASK_CAMERACLIP` (`cg_view.c:13`): `MASK_SOLID|CONTENTS_PLAYERCLIP`.
/// Used to pull the estimated third-person camera in when a wall is behind the
/// viewer, matching the client's own camera traces.
pub const MASK_CAMERACLIP: i32 = CONTENTS_SOLID | CONTENTS_TERRAIN | CONTENTS_PLAYERCLIP;

/// `forcedata_t` / `playerState_t` layouts used by the anti-wallhack's Force
/// Sight exemption.
///
/// `offsetof(playerState_t, fd)` 804 + `offsetof(forcedata_t,
/// forcePowersActive)` 76, with `clientSnapshot_t.ps` starting at 36
/// (`areabytes` 4 + `areabits[32]`); the SDK oracle printed 880 and
/// `ps.viewangles` 184, matching the pinned `OFFSET_SNAPSHOT_FRAME_PS_*` base.
pub const OFFSET_SNAPSHOT_FRAME_PS_FORCE_POWERS_ACTIVE: usize = 916;
/// `FP_SEE` (`q_shared.h:607`, `forcePowers_t`): stock Force Sight, which
/// intentionally shows players through walls. The anti-wallhack pauses for a
/// viewer using it.
pub const FP_SEE: u8 = 14;

/// `trace_t` (`q_shared.h:1793-1817`) on i386: `allsolid` 0, `startsolid` 1,
/// `entityNum` 2, `fraction` 4, `endpos` 8, `plane` 20 (`cplane_t`: normal 0,
/// dist 12, type 16, signbits 17, pad 18), `surfaceFlags` 40, `contents` 44;
/// 48 bytes. The anti-wallhack reads `fraction`/`startsolid`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CPlane {
    pub normal: [f32; 3],
    pub dist: f32,
    pub kind: u8,
    pub signbits: u8,
    pub pad: [u8; 2],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Trace {
    pub allsolid: u8,
    pub startsolid: u8,
    pub entity_num: i16,
    pub fraction: f32,
    pub endpos: [f32; 3],
    pub plane: CPlane,
    pub surface_flags: i32,
    pub contents: i32,
}

/// Event numbers (`bg_public.h` `entity_event_t`, oracle-counted 2026-09-15;
/// the sound set re-counted 2026-10-18 and the owner-attributed set re-counted
/// 2026-11-01, all cross-checked against these pins).
pub const EV_GHOUL2_MARK: i32 = 13;
pub const EV_GLOBAL_DUEL: i32 = 14;
pub const EV_VEH_FIRE: i32 = 24;
pub const EV_SABER_HIT: i32 = 30;
pub const EV_SABER_BLOCK: i32 = 31;
pub const EV_SABER_CLASHFLARE: i32 = 32;
/// `EV_DISRUPTOR_SNIPER_SHOT` (`g_weapon.c:757,776`): the sniper beam trail.
/// Its `s.otherEntityNum` is the victim only when the shot hits a client
/// (`g_weapon.c:786`), so a zero there means "no target", not client 0.
pub const EV_DISRUPTOR_SNIPER_SHOT: i32 = 36;
/// `EV_DISRUPTOR_HIT` (`g_weapon.c:602,812,862`): a beam impact spark with no
/// owner field.
pub const EV_DISRUPTOR_HIT: i32 = 38;
/// `EV_LOCALTIMER` (`g_items.c:1405-1408`): the thrown-item timer HUD, tagged
/// with `s.owner = ps.clientNum`.
pub const EV_LOCALTIMER: i32 = 43;
/// `G_PreDefSound`'s event (`w_force.c:40-49`: force jump, protect and absorb
/// sounds). Built by `G_TempEntity`, so it carries no owner of its own; the
/// proxy stamps it with the acting scope's instance (see `tffa`).
pub const EV_PREDEFSOUND: i32 = 40;
/// `EV_PLAYER_TELEPORT_IN`/`EV_PLAYER_TELEPORT_OUT` (`bg_public.h:827-830`):
/// the player respawn / teleport / disconnect temp entities. Every game-side
/// creator sets `s.clientNum` to the player (`g_client.c:1226,2573,3872`,
/// `g_misc.c:189,192`, `g_cmds.c:921`, `g_main.c:1721`, `g_saga.c:849`), and
/// `ClientSpawn` syncs `ent->s.clientNum` from `ps.clientNum` before the
/// caller builds the event (`g_client.c:3788`). The snapshot filter therefore
/// attributes them to that player's match: `EV_PLAYER_TELEPORT_IN` is the
/// respawn sound (`sound/player/telein.wav`, `cg_event.c:2789`).
pub const EV_PLAYER_TELEPORT_IN: i32 = 64;
pub const EV_PLAYER_TELEPORT_OUT: i32 = 65;
/// `EV_PLAY_EFFECT`/`EV_PLAY_EFFECT_ID`/`EV_PLAY_PORTAL_EFFECT_ID`
/// (`bg_public.h` `entity_event_t`, 68-70): the positional effect temp
/// entities `G_PlayEffect`/`G_PlayEffectID` build (`g_utils.c:1250-1284`). They
/// carry the effect id in `s.eventParm` and name no player in any owner field,
/// so the proxy attributes them at construction from the open acting scope
/// (see `tffa::event_uses_construction_source`).
///
/// The shipped module (binary evidence): `G_PlayEffect` `0x16e624` calls
/// `G_TempEntity(origin, 0x44)` and `G_PlayEffectID` `0x16e684` the same with
/// `0x45`. Their player-driven call sites are inside `Pmove`:
/// `PM_CrashLandEffect` (`bg_pmove.c:3684-3724`) passes the landing material
/// ids 15-19 (mud/sand/dirt/snow/gravel) at `0xf6198`, and `PM_WaterEvents`
/// (`bg_pmove.c:5671-5734`) the splash ids 12-14 at
/// `0xf9685`/`0xf96a1`/`0xf96e3` (`.rel.text` `R_386_PC32` → `G_PlayEffect`).
pub const EV_PLAY_EFFECT: i32 = 68;
pub const EV_PLAY_EFFECT_ID: i32 = 69;
pub const EV_PLAY_PORTAL_EFFECT_ID: i32 = 70;
pub const EV_MUTE_SOUND: i32 = 74;
pub const EV_GENERAL_SOUND: i32 = 76;
pub const EV_GLOBAL_SOUND: i32 = 77;
pub const EV_GLOBAL_TEAM_SOUND: i32 = 78;
pub const EV_ENTITY_SOUND: i32 = 79;
/// `EV_GLASS_SHATTER` (`g_mover.c:2883,2904`): breakable glass shards, no
/// owner field (the broken mover rides `s.genericenemyindex`, not an owner).
pub const EV_GLASS_SHATTER: i32 = 81;
/// `EV_DEBRIS` (`g_mover.c:2370-2374`): breakable/missile chunks,
/// `s.owner = owner` (the exploding entity's number).
pub const EV_DEBRIS: i32 = 82;
/// `EV_CONC_ALT_IMPACT` (`g_weapon.c:3165-3168`): concussion-rifle impact,
/// `s.owner = ent->s.number` (the shooter).
pub const EV_CONC_ALT_IMPACT: i32 = 84;
/// `EV_MISSILE_MISS` (`g_weapon.c:789,2693`: impact mark, no owner field on
/// the temp entity — the detpack path tags `r.ownerNum`, which is not a
/// player slot).
pub const EV_MISSILE_MISS: i32 = 86;
pub const EV_OBITUARY: i32 = 93;
/// `EV_FORCE_DRAINED` (`w_force.c:2179-2181`): drain hit feedback,
/// `s.owner = traceEnt->s.number` (the victim).
pub const EV_FORCE_DRAINED: i32 = 96;
/// `EV_SCOREPLUM` (`g_combat.c:419-424`): the score plum,
/// `s.otherEntityNum = ent->s.number` (the player it belongs to).
pub const EV_SCOREPLUM: i32 = 98;
/// `EV_SHIELD_HIT` (`g_combat.c:5257-5259`): the shield shell flash when a
/// shielded player absorbs damage, `s.otherEntityNum = targ->s.number` (the
/// victim). `s.otherEntityNum2` is never set by the creator.
pub const EV_SHIELD_HIT: i32 = 110;
/// `EV_SIEGESPEC` (`g_client.c:1117-1119`): siege spectator HUD,
/// `s.owner = ent->s.number` (the player).
pub const EV_SIEGESPEC: i32 = 191;

/// `EF_PLAYER_EVENT` (`bg_public.h:570`, `1<<5`): the temp entity carries a
/// predicted player event (`SendPendingPredictableEvents`, `g_active.c:1058`),
/// whose generating player is `s.otherEntityNum` (`CG_CheckEvents`
/// `cg_event.c:3533` rewrites `number` to that player on the client).
pub const EF_PLAYER_EVENT: i32 = 1 << 5;

/// `CS_SERVERINFO = 0` and `CS_SYSTEMINFO = 1` (`q_shared.h:2041-2042`): the
/// demo recorder rewrites the former (its `taystJKinfo` key advertises a wire
/// layout that a single demo stream cannot satisfy for every cgame).
pub const CS_SERVERINFO: i32 = 0;
pub const CS_SYSTEMINFO: i32 = 1;

/// Configstring indices (`bg_public.h`): `CS_SCORES1/2` drive the mini HUD
/// (`cgs.scores1/2`), `CS_PLAYERS + n` carries client `n`'s `n\t\…` info.
pub const CS_SCORES1: i32 = 6;
pub const CS_SCORES2: i32 = 7;
/// `CS_CLIENT_DUELISTS` (`bg_public.h:86`): the pair the duel HUD draws.
/// The stock game sets it globally from `level.sortedClients[0..2]`; the
/// parallel ladder sends each viewer its own court instead.
pub const CS_CLIENT_DUELISTS: i32 = 30;
/// `CS_CLIENT_DUELHEALTHS` (`bg_public.h:87`, `g_showDuelHealths`):
/// `hp1|hp2|!` for the duel HUD.
pub const CS_CLIENT_DUELHEALTHS: i32 = 31;
/// `CS_VOTE_TIME` (`bg_public.h:65`): set to the vote start time, emptied at
/// the end. S14 snapshots the slot addresses when it becomes non-empty.
pub const CS_VOTE_TIME: i32 = 8;
/// `CS_VOTE_STRING` (`bg_public.h:66`): the text the vote UI shows.
pub const CS_VOTE_STRING: i32 = 9;
/// `CS_VOTE_YES` / `CS_VOTE_NO` (`bg_public.h:67-68`): the running tally.
pub const CS_VOTE_YES: i32 = 10;
pub const CS_VOTE_NO: i32 = 11;
/// `CS_LEVEL_START_TIME` (`bg_public.h:76`, SDK tree): the `level.time` the
/// level started at. The stock cgame derives its elapsed timer and its
/// 5-min/1-min warnings from `cg.time - cgs.levelStartTime`; D-032 sends each
/// viewer its match's value. (The `codemp` tree has 22 because its
/// configstring block differs; the SDK is authoritative for the module.)
pub const CS_LEVEL_START_TIME: i32 = 21;
/// `CS_INTERMISSION` (`bg_public.h:77`): "1" makes cgame treat the level as
/// ending (voices off, intermission board). D-033 sends it per viewer while a
/// match is in its own intermission.
pub const CS_INTERMISSION: i32 = 22;
/// `CS_PLAYERS = CS_ICONS + MAX_ICONS = 1131` (`bg_public.h` chain:
/// `CS_AMBIENT_SET 37 + MAX_AMBIENT_SETS 256 → … → CS_SOUNDS 811 +
/// MAX_SOUNDS 256 → CS_ICONS 1067 + MAX_ICONS 64`).
pub const CS_PLAYERS: i32 = 1131;

#[cfg(test)]
mod layout_pins {
    /// `sizeof(usercmd_t) == 28` (SDK `q_shared.h:2524`).
    pub const SIZEOF_USERCMD: usize = 28;
    /// `offsetof(usercmd_t, angles)`.
    pub const OFFSET_USERCMD_ANGLES: usize = 4;
    /// `offsetof(usercmd_t, forcesel)`.
    pub const OFFSET_USERCMD_FORCESEL: usize = 21;

    /// `sizeof(vmCvar_t) == 272` (SDK `q_shared.h:1412-1418`).
    pub const SIZEOF_VMCVAR: usize = 272;
    pub const OFFSET_VMCVAR_HANDLE: usize = 0;
    pub const OFFSET_VMCVAR_MODIFICATION_COUNT: usize = 4;
    pub const OFFSET_VMCVAR_VALUE: usize = 8;
    pub const OFFSET_VMCVAR_INTEGER: usize = 12;
    pub const OFFSET_VMCVAR_STRING: usize = 16;

    /// Configstring indices the cgame reads (`bg_public.h` in the SDK tree).
    #[test]
    fn configstring_indices_match_the_sdk() {
        assert_eq!(super::CS_SERVERINFO, 0);
        assert_eq!(super::CS_VOTE_TIME, 8);
        assert_eq!(super::CS_VOTE_STRING, 9);
        assert_eq!(super::CS_VOTE_YES, 10);
        assert_eq!(super::CS_VOTE_NO, 11);
        assert_eq!(super::CS_LEVEL_START_TIME, 21);
        assert_eq!(super::CS_INTERMISSION, 22);
    }
}

// ---------------------------------------------------------------------------
// Engine struct offsets (SDK `server.h`, `qcommon.h`, `g_public.h`), produced
// by the i386 layout oracle (`g++ -m32` over the SDK headers — see
// `tools/layout/`). The proxy's shared structs are layout-tested against the
// pristine SDK (U-003), and the shipped binary's `g_entities`/`level`/`g_clients`
// sizes match these layouts (R-004/R-013); the offsets below are the pins the
// hooks read through raw pointers.
// ---------------------------------------------------------------------------

/// `offsetof(client_t, state)` — the clientState_t.
pub const OFFSET_CLIENT_STATE: usize = 0;
/// `offsetof(client_t, userinfo)` — `char[MAX_INFO_STRING]`.
pub const OFFSET_CLIENT_USERINFO: usize = 4;
/// `offsetof(client_t, reliableCommands)` — `char[MAX_RELIABLE_COMMANDS][MAX_STRING_CHARS]`.
pub const OFFSET_CLIENT_RELIABLE_COMMANDS: usize = 1032;
/// `offsetof(client_t, reliableSequence)`.
pub const OFFSET_CLIENT_RELIABLE_SEQUENCE: usize = 132104;
/// `offsetof(client_t, reliableAcknowledge)`.
pub const OFFSET_CLIENT_RELIABLE_ACKNOWLEDGE: usize = 132108;
/// `offsetof(client_t, messageAcknowledge)`.
pub const OFFSET_CLIENT_MESSAGE_ACKNOWLEDGE: usize = 132116;
/// `offsetof(client_t, gamestateMessageNum)` (binary: `SV_ExecuteClientMessage`
/// compares the ack against `0x20418` for the dropped-gamestate resend).
pub const OFFSET_CLIENT_GAMESTATE_MESSAGE_NUM: usize = 132120;
/// `offsetof(client_t, lastUsercmd)` — `usercmd_t` (binary: the whole-struct
/// copy at the top of `SV_ClientThink` (0x804e634) stores 28 bytes at
/// `cl+0x20420`; `serverTime` is the first word, `cl+0x20420`).
pub const OFFSET_CLIENT_LAST_USERCMD: usize = 132128;
/// `offsetof(client_t, lastClientCommandString)` — `char[MAX_STRING_CHARS]`
/// (binary: `SV_ClientCommand` keeps it at `cl+0x20444`, right before `gentity`;
/// also the original proxy's `strstr(..., "nextdl")` haystack).
pub const OFFSET_CLIENT_LAST_CLIENT_COMMAND: usize = 132164;
/// `offsetof(client_t, deltaMessage)` (binary: `SV_UserMove` writes
/// `messageAcknowledge` to `0x20908` for delta packets, `-1` for noDelta).
pub const OFFSET_CLIENT_DELTA_MESSAGE: usize = 133384;
/// `offsetof(client_t, lastPacketTime)` (binary: `SV_ReadPackets` stores
/// `svs->time` at `0x20910` for every accepted packet).
pub const OFFSET_CLIENT_LAST_PACKET_TIME: usize = 133392;
/// `offsetof(client_t, gentity)` — `sharedEntity_t*`.
pub const OFFSET_CLIENT_GENTITY: usize = 133188;
/// `offsetof(client_t, name)` — `char[MAX_NAME_LENGTH]`.
pub const OFFSET_CLIENT_NAME: usize = 133192;
/// `offsetof(client_t, downloadName)` — `char[MAX_QPATH]`.
pub const OFFSET_CLIENT_DOWNLOAD_NAME: usize = 133224;
/// `offsetof(client_t, download)` — `fileHandle_t`.
pub const OFFSET_CLIENT_DOWNLOAD: usize = 133288;
/// `offsetof(client_t, frames)` — `clientSnapshot_t[PACKET_BACKUP]`.
pub const OFFSET_CLIENT_FRAMES: usize = 133412;
/// `offsetof(client_t, ping)`.
pub const OFFSET_CLIENT_PING: usize = 234532;
/// `offsetof(client_t, rate)`.
pub const OFFSET_CLIENT_RATE: usize = 234536;
/// `offsetof(client_t, snapshotMsec)`.
pub const OFFSET_CLIENT_SNAPSHOT_MSEC: usize = 234540;
/// `offsetof(client_t, netchan)` — `netchan_t`.
pub const OFFSET_CLIENT_NETCHAN: usize = 234548;

/// `offsetof(clientSnapshot_t, messageSent)`.
pub const OFFSET_CLIENT_SNAPSHOT_MESSAGE_SENT: usize = 3148;
/// `offsetof(clientSnapshot_t, messageAcked)`.
pub const OFFSET_CLIENT_SNAPSHOT_MESSAGE_ACKED: usize = 3152;
/// `sizeof(clientSnapshot_t)` — stride of `client_t.frames[PACKET_BACKUP]`.
///
/// Binary-verified (R-0XX; gdb batch `disassemble /r` of the shipped
/// `SV_CalcPings` at `0x8057204`, the R-022 tooling note): the frames walk
/// steps `0xc58` bytes per slot and loads `messageSent` at `+0xc4c` and
/// `messageAcked` at `+0xc50` of each slot, over exactly `PACKET_BACKUP`
/// (32) slots — `(OFFSET_CLIENT_PING - OFFSET_CLIENT_FRAMES) / 32`.
pub const SIZEOF_CLIENT_SNAPSHOT_T: usize = 3160;

/// `offsetof(server_t, svEntities)` — `svEntity_t[MAX_GENTITIES]`.
pub const OFFSET_SV_STATE: usize = 0;
pub const OFFSET_SV_CHECKSUM_FEED: usize = 16;
pub const OFFSET_SV_SNAPSHOT_COUNTER: usize = 20;
pub const OFFSET_SV_CONFIGSTRINGS: usize = 2080;
pub const OFFSET_SV_SV_ENTITIES: usize = 8880;
pub const OFFSET_SV_ENTITY_BASELINE: usize = 8;
pub const OFFSET_SV_ENTITY_SNAPSHOT_COUNTER: usize = 620;
pub const OFFSET_SV_NUM_ENTITIES: usize = 647868;
pub const MAX_CONFIGSTRINGS: usize = 1700;
/// `offsetof(server_t, gentities)` — `sharedEntity_t*`.
pub const OFFSET_SV_GENTITIES: usize = 647860;
/// `offsetof(server_t, gentitySize)`.
pub const OFFSET_SV_GENTITY_SIZE: usize = 647864;

/// `offsetof(serverStatic_t, time)`.
pub const OFFSET_SVS_TIME: usize = 4;
pub const OFFSET_SVS_SNAPFLAG_SERVER_BIT: usize = 8;
/// `offsetof(serverStatic_t, clients)` — `client_t[MAX_CLIENTS]` array start.
pub const OFFSET_SVS_CLIENTS: usize = 12;
/// `offsetof(serverStatic_t, numSnapshotEntities)` — snapshot capacity.
pub const OFFSET_SVS_NUM_SNAPSHOT_ENTITIES: usize = 16;
/// `offsetof(serverStatic_t, nextSnapshotEntities)` — grows by the entities of
/// every snapshot built; a map change resets it (S22 watches it).
pub const OFFSET_SVS_NEXT_SNAPSHOT_ENTITIES: usize = 20;
/// `offsetof(serverStatic_t, challenges)` — `challenge_t[MAX_CHALLENGES]`
/// (`server.h:222`). Fields before it are `initialized` (0), `time` (4),
/// `snapFlagServerBit` (8), `clients` (12), `numSnapshotEntities` (16),
/// `nextSnapshotEntities` (20), `snapshotEntities` (24) and
/// `nextHeartbeatTime` (28). Confirmed on the retail binary:
/// `SV_GetChallenge` uses `0x8312200` = `svs` (0x83121e0) + 32.
pub const OFFSET_SVS_CHALLENGES: usize = 32;
/// `sizeof(challenge_t)` on i386: `netadr_t` (20) + challenge/time/pingTime/
/// firstTime (16) + `qboolean connected` (4).
pub const SIZEOF_CHALLENGE_T: usize = 40;
/// `MAX_CHALLENGES` (`server.h:190`).
pub const MAX_CHALLENGES: usize = 1024;

/// `offsetof(sharedEntity_t, r.svFlags)` (binary: `SV_CalcPings` at
/// `0x8057273` loads `0x238(%gentity)` and tests bit 3 to identify bots).
pub const OFFSET_SHARED_SVFLAGS: usize = 0x238;
/// `SVF_BOT` (binary: `SV_CalcPings` tests `0x8` against `r.svFlags` and
/// writes `ping = 0` for bots).
pub const SVF_BOT: u8 = 8;

/// `offsetof(sharedEntity_t, s)` — the embedded `entityState_t`.
pub const OFFSET_SHARED_ENTITY_S: usize = 0;
/// `offsetof(entityState_t, number)`.
pub const OFFSET_ENTITY_NUMBER: usize = 0;
/// `offsetof(entityState_t, clientNum)`.
pub const OFFSET_ENTITY_CLIENT_NUM: usize = 232;
/// `offsetof(entityState_t, powerups)` — the `tinfo` powerup bitmask the game
/// sends as `player->s.powerups` (`g_team.c:TeamplayInfoMessage`).
pub const OFFSET_ENTITY_POWERUPS: usize = 292;

/// `offsetof(playerState_t, stats)` — `int[MAX_STATS]` (STAT_HEALTH/STAT_ARMOR).
pub const OFFSET_PS_STATS: usize = 244;
/// `offsetof(playerState_t, pm_type)` (`commandTime 0`, `pm_type 4`).
pub const OFFSET_PS_PM_TYPE: usize = 4;
/// `STAT_CLIENTS_READY` (`bg_public.h`: `HEALTH 0`, `HOLDABLE_ITEM 1`,
/// `HOLDABLE_ITEMS 2`, `PERSISTANT_POWERUP 3`, `WEAPONS 4`, `ARMOR 5`,
/// `DEAD_YAW 6`, `CLIENTS_READY 7`): the intermission-ready bitmask the stock
/// scoreboard draws.
pub const STAT_CLIENTS_READY: usize = 7;
/// `pmtype_t` (`bg_public.h`): `PM_INTERMISSION` freezes the client and makes
/// cgame draw the intermission board (`CG_Draw2D`).
pub const PM_NORMAL: i32 = 0;
pub const PM_SPECTATOR: i32 = 4;
pub const PM_INTERMISSION: i32 = 7;
/// `BUTTON_ATTACK` / `BUTTON_USE_HOLDABLE` (`q_shared.h:2451,2453`): either is
/// the stock intermission "ready" press (`ClientIntermissionThink`).
pub const BUTTON_ATTACK: i32 = 1;
pub const BUTTON_USE_HOLDABLE: i32 = 4;
/// `offsetof(usercmd_t, buttons)` (`serverTime 0`, `angles[3] 4`).
pub const OFFSET_USERCMD_BUTTONS: usize = 16;
/// `offsetof(playerState_t, ping)` — "server to game info for scoreboard"
/// (`q_shared.h:2252`). The engine's `SV_CalcPings` writes `cl->ping` and
/// copies it into `ps->ping` every `SV_Frame` before `GAME_RUN_FRAME`; the game
/// reads `cl->ps.ping` when it builds the `scores` string
/// (`g_cmds.c:DeathmatchScoreboardMessage`). D-028 overwrites it after the
/// forward with `cl->ping + applied_delay`. Verified with
/// `g++ -m32 offsetof` against the SDK header (2026-11-12), alongside the
/// `stats=244`, `persistant=308`, `sizeof=1552` anchors above.
pub const OFFSET_PS_PING: usize = 524;
/// `offsetof(playerState_t, persistant)` — `int[MAX_PERSISTANT]` (PERS_SCORE/PERS_KILLED).
pub const OFFSET_PS_PERSISTANT: usize = 308;
/// `offsetof(playerState_t, clientNum)`.
pub const OFFSET_PS_COMMAND_TIME: usize = 0;
pub const OFFSET_PS_PM_FLAGS: usize = 12;
pub const OFFSET_PS_ORIGIN: usize = 20;
pub const OFFSET_PS_VIEWHEIGHT: usize = 196;
pub const OFFSET_PS_CLIENT_NUM: usize = 172;
pub const OFFSET_PS_M_I_VEHICLE_NUM: usize = 1436;
pub const SIZEOF_PLAYER_STATE: usize = 1552;
pub const MAX_MAP_AREA_BYTES: usize = 32;
pub const MAX_MSGLEN: usize = 16384;
pub const PMF_FOLLOW: i32 = 4096;
pub const SS_GAME: i32 = 2;
/// `offsetof(playerState_t, weapon)` — the `tinfo` weapon field the game sends
/// as `player->client->ps.weapon` (`g_team.c:TeamplayInfoMessage`).
pub const OFFSET_PS_WEAPON: usize = 176;
/// `offsetof(playerState_t, legsFlip)` — "set to opposite when the same anim
/// needs restarting" (`q_shared.h:2202`; the shipped `BG_FlipPart` toggles it
/// at `0x78`). Changing it in the playerstate makes the cgame re-apply the
/// current legs animation (D-006.14).
pub const OFFSET_PS_LEGS_FLIP: usize = 120;
/// `offsetof(playerState_t, torsoFlip)` (`q_shared.h:2203`; toggled at `0x7c`).
pub const OFFSET_PS_TORSO_FLIP: usize = 124;

/// `offsetof(gclient_t, ps)` — playerState_t.
pub const OFFSET_GCLIENT_PS: usize = 0;
/// `offsetof(gclient_t, sess)` — clientSession_t.
pub const OFFSET_GCLIENT_SESS: usize = 1708;

/// `offsetof(clientPersistant_t, cmd)` — usercmd_t.
pub const OFFSET_PERS_CMD: usize = 4;
/// `offsetof(clientPersistant_t, connected)` — `clientConnected_t` (first
/// field, `g_local.h:441`); `TeamCount` skips `CON_DISCONNECTED` clients.
pub const OFFSET_PERS_CONNECTED: usize = 0;
/// `offsetof(clientPersistant_t, teamState.location)` — the `CS_LOCATIONS`
/// index the team overlay shows (`g_local.h:playerTeamState_t`).
pub const OFFSET_PERS_TEAM_STATE_LOCATION: usize = 100;
/// `offsetof(clientPersistant_t, teamInfo)` — `qboolean`, "send team overlay
/// updates?" (`g_local.h:454`), set from the `teamoverlay` userinfo key by
/// `ClientUserinfoChanged` (forced on in team gametypes, `g_client.c:2160`).
pub const OFFSET_PERS_TEAM_INFO: usize = 152;
/// `offsetof(clientPersistant_t, voteCount)` — the per-client vote-call count
/// `Cmd_CallVote_f` tests against `MAX_VOTE_COUNT`.
pub const OFFSET_PERS_VOTE_COUNT: usize = 144;
/// `offsetof(gclient_t, mGameFlags)` — `PSG_VOTED` lives here.
pub const OFFSET_GCLIENT_MGAMEFLAGS: usize = 7216;
/// `offsetof(gclient_t, switchTeamTime)` in the **shipped** module: the 5-second
/// team-switch debounce `Cmd_Team_f` applies. `Cmd_Team_f__FP9gentity_s`
/// (`0x1252b8`) reads `client->switchTeamTime` at `0x125444`
/// (`mov 0x173c(%edx),%eax`, after `mov 0x360(%ebx),%edx` loads `ent->client`)
/// and compares it with `level.time` (`level+32`), then re-arms it at
/// `0x1254b6` (`mov %eax,0x173c(%edx)` with `level.time + 0x1388`). The SDK
/// header layout computes 6444, but the shipped binary — authoritative per the
/// project rules — uses `0x173c` = 6396.
pub const OFFSET_GCLIENT_SWITCH_TEAM_TIME: usize = 0x173c;

/// `offsetof(clientSession_t, sessionTeam)` — team_t.
pub const OFFSET_SESS_SESSION_TEAM: usize = 0;
/// `offsetof(clientSession_t, spectatorState)` (`g_local.h`: `sessionTeam(0)`,
/// `spectatorTime(4)`, `spectatorState(8)`).
pub const OFFSET_SESS_SPECTATOR_STATE: usize = 8;
/// `offsetof(clientSession_t, spectatorClient)` (`spectatorState(8)` + 4).
pub const OFFSET_SESS_SPECTATOR_CLIENT: usize = 12;
/// `offsetof(clientSession_t, wins)` / `losses`: the duel tournament tallies
/// (`g_local.h:417`; `sessionTeam@0`, `spectatorTime@4`, `spectatorState@8`,
/// `spectatorClient@12`, `wins@16`, `losses@20`).
pub const OFFSET_SESS_WINS: usize = 16;
pub const OFFSET_SESS_LOSSES: usize = 20;

/// `spectatorState_t` (`g_local.h:373-378`).
pub const SPECTATOR_NOT: i32 = 0;
pub const SPECTATOR_FREE: i32 = 1;
pub const SPECTATOR_FOLLOW: i32 = 2;
pub const SPECTATOR_SCOREBOARD: i32 = 3;

/// `offsetof(level_locals_t, time)`.
pub const OFFSET_LEVEL_TIME: usize = 32;
/// `offsetof(level_locals_t, framenum)`.
pub const OFFSET_LEVEL_FRAMENUM: usize = 28;
/// `offsetof(level_locals_t, warmupTime)` (field order in SDK
/// `g_local.h:812-832`; the shipped binary's `AddScore`/`CheckExitRules` read
/// it at this offset).
pub const OFFSET_LEVEL_WARMUP_TIME: usize = 16;
/// `offsetof(level_locals_t, startTime)` — the time the map started, used by
/// the pristine timelimit check (`g_main.c:2667`).
pub const OFFSET_LEVEL_START_TIME: usize = 40;
/// `offsetof(level_locals_t, teamScores)` (base of `int[TEAM_NUM_TEAMS]`,
/// derived from the field order in SDK `g_local.h:812-832` and pinned by the
/// existing `OFFSET_LEVEL_FRAMENUM`/`OFFSET_LEVEL_TIME` anchors:
/// clients(0) gentities(4) gentitySize(8) num_entities(12) warmupTime(16)
/// logFile(20) maxclients(24) framenum(28) time(32) previousTime(36)
/// startTime(40) teamScores(44)).
pub const OFFSET_LEVEL_TEAM_SCORES: usize = 44;
/// `offsetof(level_locals_t, teamScores[TEAM_RED])`.
pub const OFFSET_LEVEL_TEAM_SCORES_RED: usize = 48;
/// `offsetof(level_locals_t, teamScores[TEAM_BLUE])`.
pub const OFFSET_LEVEL_TEAM_SCORES_BLUE: usize = 52;
/// `offsetof(level_locals_t, follow1)` / `follow2` — the two auto-follow
/// spectator targets (`g_main.c:CalculateRanks`). A spectator whose
/// `sess.spectatorClient` is `-1`/`-2` follows these instead
/// (`g_active.c:SpectatorClientEndFrame`).
pub const OFFSET_LEVEL_NUM_CONNECTED_CLIENTS: usize = 72;
/// `level.numNonSpectatorClients` (`g_local.h`, after `numConnectedClients`):
/// the counter the shipped `SetTeam` tests at `0x12b267` (`level+0x4c`).
pub const OFFSET_LEVEL_NUM_NON_SPECTATOR_CLIENTS: usize = 76;
pub const OFFSET_LEVEL_NUM_PLAYING_CLIENTS: usize = 80;
/// `offsetof(level_locals_t, sortedClients)` (`g_local.h:843`): clients sorted
/// by score, the array the stock duel credit and `CheckTournament` read.
pub const OFFSET_LEVEL_SORTED_CLIENTS: usize = 84;
pub const OFFSET_LEVEL_FOLLOW1: usize = 212;
pub const OFFSET_LEVEL_FOLLOW2: usize = 216;
/// `offsetof(level_locals_t, clients)` — the `gclient_t` array (`level.clients`,
/// first field of the SDK layout).
pub const OFFSET_LEVEL_CLIENTS: usize = 0;
/// `offsetof(level_locals_t, maxclients)` — the latched `sv_maxclients`.
pub const OFFSET_LEVEL_MAXCLIENTS: usize = 24;
/// `offsetof(level_locals_t, voteString)` / `voteDisplayString`: what is run
/// when the vote passes and what the vote UI shows.
pub const OFFSET_LEVEL_VOTE_STRING: usize = 240;
pub const OFFSET_LEVEL_VOTE_DISPLAY_STRING: usize = 1264;
/// `offsetof(level_locals_t, voteTime)` / `voteExecuteTime` / `voteYes` /
/// `voteNo` — the fields the game's `CheckVote` and `Cmd_Vote_f` drive.
pub const OFFSET_LEVEL_VOTE_TIME: usize = 2288;
pub const OFFSET_LEVEL_VOTE_EXECUTE_TIME: usize = 2292;
pub const OFFSET_LEVEL_VOTE_YES: usize = 2296;
pub const OFFSET_LEVEL_VOTE_NO: usize = 2300;

/// `offsetof(msg_t, oob)` — the three booleans before `data`
/// (`allowoverflow` 0, `overflowed` 4, `oob` 8; `qcommon.h:17-26`).
pub const OFFSET_MSG_OOB: usize = 8;
/// `offsetof(msg_t, data)` — the message bytes (`SV_ExecuteClientMessage` peek).
pub const OFFSET_MSG_DATA: usize = 12;
/// `offsetof(msg_t, cursize)`.
pub const OFFSET_MSG_CURSIZE: usize = 20;
/// `offsetof(msg_t, readcount)`.
pub const OFFSET_MSG_READCOUNT: usize = 24;
/// `offsetof(msg_t, bit)`.
pub const OFFSET_MSG_BIT: usize = 28;

/// `offsetof(netchan_t, remoteAddress)` — netadr_t (binary: `SV_ReadPackets`
/// passes `cl+0x3943c` to `NET_CompareBaseAdr`, so netchan starts at 234544).
pub const OFFSET_NETCHAN_REMOTE_ADDRESS: usize = 234556;
/// `offsetof(netchan_t, qport)`.
pub const OFFSET_NETCHAN_QPORT: usize = 28;
/// `offsetof(netchan_t, unsentFragments)`.
pub const OFFSET_NETCHAN_UNSENT_FRAGMENTS: usize = 49200;

/// `offsetof(netadr_t, port)`.
pub const OFFSET_NETADR_PORT: usize = 18;

/// `sizeof(client_t)` — stride of the `svs->clients` array (oracle).
pub const SIZEOF_CLIENT_T: usize = 332920;
/// `sizeof(svEntity_t)` — stride of `sv->svEntities` (oracle).
pub const SIZEOF_SV_ENTITY_T: usize = 624;

// ---------------------------------------------------------------------------
// #[repr(C)] mirror of the SDK types the proxy passes to the engine
// ---------------------------------------------------------------------------

/// `usercmd_t` — the command the engine stores for a client
/// (SDK `q_shared.h:2524-2533`).
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct Usercmd {
    pub server_time: i32,
    pub angles: [i32; 3],
    pub buttons: i32,
    pub weapon: u8,
    pub forcesel: u8,
    pub invensel: u8,
    pub generic_cmd: u8,
    pub forwardmove: i8,
    pub rightmove: i8,
    pub upmove: i8,
}

/// `vmCvar_t` — engine↔game cvar mirror (SDK `q_shared.h:1412-1418`).
/// The engine writes every field through `G_CVAR_REGISTER`/`G_CVAR_UPDATE`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VmCvar {
    pub handle: i32,
    pub modification_count: i32,
    pub value: f32,
    pub integer: i32,
    pub string: [c_char; MAX_CVAR_VALUE_STRING],
}

impl Default for VmCvar {
    fn default() -> Self {
        VmCvar {
            handle: 0,
            modification_count: 0,
            value: 0.0,
            integer: 0,
            string: [0; MAX_CVAR_VALUE_STRING],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::layout_pins::*;
    use super::*;
    use core::mem::{align_of, offset_of, size_of};

    #[test]
    fn duel_credit_offsets_follow_the_sdk_field_order() {
        // clientSession_t (`g_local.h:413-417`): sessionTeam, spectatorTime,
        // spectatorState, spectatorClient, wins, losses.
        assert_eq!(OFFSET_SESS_SESSION_TEAM, 0);
        assert_eq!(OFFSET_SESS_SPECTATOR_STATE, 8);
        assert_eq!(OFFSET_SESS_SPECTATOR_CLIENT, 12);
        assert_eq!(OFFSET_SESS_WINS, 16);
        assert_eq!(OFFSET_SESS_LOSSES, 20);
        // level_locals_t: the counter the shipped SetTeam tests is 0x4c
        // (objdump at 0x12b267 + the `level` relocation), and sortedClients
        // follows numPlayingClients.
        assert_eq!(OFFSET_LEVEL_NUM_NON_SPECTATOR_CLIENTS, 0x4c);
        assert_eq!(OFFSET_LEVEL_NUM_PLAYING_CLIENTS, 0x50);
        assert_eq!(OFFSET_LEVEL_SORTED_CLIENTS, 0x54);
    }

    #[test]
    fn server_static_challenge_layout_matches_sdk() {
        // `serverStatic_t` prefix and `challenge_t` on i386 (server.h:193-220).
        assert_eq!(OFFSET_SVS_CHALLENGES, 32);
        assert_eq!(SIZEOF_CHALLENGE_T, 40);
        assert_eq!(MAX_CHALLENGES, 1024);
        assert_eq!(core::mem::size_of::<crate::hooks::engine_sv::Netadr>(), 20);
    }

    #[test]
    fn usercmd_layout_matches_sdk() {
        assert_eq!(size_of::<Usercmd>(), SIZEOF_USERCMD);
        assert_eq!(align_of::<Usercmd>(), 4);
        assert_eq!(offset_of!(Usercmd, server_time), 0);
        assert_eq!(offset_of!(Usercmd, angles), OFFSET_USERCMD_ANGLES);
        assert_eq!(offset_of!(Usercmd, forcesel), OFFSET_USERCMD_FORCESEL);
    }

    #[test]
    fn vm_cvar_layout_matches_sdk() {
        assert_eq!(size_of::<VmCvar>(), SIZEOF_VMCVAR);
        assert_eq!(offset_of!(VmCvar, handle), OFFSET_VMCVAR_HANDLE);
        assert_eq!(
            offset_of!(VmCvar, modification_count),
            OFFSET_VMCVAR_MODIFICATION_COUNT
        );
        assert_eq!(offset_of!(VmCvar, value), OFFSET_VMCVAR_VALUE);
        assert_eq!(offset_of!(VmCvar, integer), OFFSET_VMCVAR_INTEGER);
        assert_eq!(offset_of!(VmCvar, string), OFFSET_VMCVAR_STRING);
    }

    #[test]
    fn trap_ordinals_match_sdk() {
        // Values verified by compiling g_public.h (oracle output committed in
        // the module docs); pin them so a header re-read cannot silently drift.
        assert_eq!(G_CVAR_REGISTER, 5);
        assert_eq!(G_CVAR_UPDATE, 6);
        assert_eq!(G_CVAR_SET, 7);
        assert_eq!(G_CVAR_VARIABLE_INTEGER_VALUE, 8);
        assert_eq!(G_CVAR_VARIABLE_STRING_BUFFER, 9);
        assert_eq!(G_ARGV, 11);
        // `G_PRINT` is the first trap; the console-command reply and the
        // `mute` feedback depend on this ordinal.
        assert_eq!(G_PRINT, 0);
        assert_eq!(G_LOCATE_GAME_DATA, 17);
        assert_eq!(G_DROP_CLIENT, 18);
        assert_eq!(G_SEND_SERVER_COMMAND, 19);
        assert_eq!(G_SET_CONFIGSTRING, 20);
        assert_eq!(G_GET_CONFIGSTRING, 21);
        assert_eq!(G_GET_USERINFO, 22);
        assert_eq!(G_SET_USERINFO, 23);
        assert_eq!(G_GET_USERCMD, 40);
        // Trace-family ordinals (compiled-oracle verified 2026-09-15).
        assert_eq!(G_TRACE, 27);
        assert_eq!(G_G2TRACE, 28);
        assert_eq!(G_TRACECAPSULE, 49);
        // Ghoul2 block (`g_public.h:507-569`, enum-counted after
        // BOTLIB_PC_SOURCE_FILE_AND_LINE = 581).
        assert_eq!(G_G2_HAVEWEGHOULMODELS, 585);
        assert_eq!(G_G2_REMOVEGHOUL2MODELS, 604);
        assert_eq!(G_G2_GETSURFACENAME, 629);
        // World-query ordinals (S9): `G_ENTITIES_IN_BOX`/`G_ENTITY_CONTACT` sit
        // between the pinned `G_UNLINKENTITY` 35 and `G_GET_USERCMD` 40, and
        // `G_ENTITY_CONTACTCAPSULE` follows the pinned `G_TRACECAPSULE` 49.
        assert_eq!(G_UNLINKENTITY, 35);
        assert_eq!(G_ENTITIES_IN_BOX, 36);
        assert_eq!(G_ENTITY_CONTACT, 37);
        assert_eq!(G_ENTITY_CONTACTCAPSULE, 50);
        // Nav traps (`g_public.h:298-300`): `G_NAV_INIT = 200` precedes them.
        assert_eq!(G_NAV_FREE, 201);
        assert_eq!(G_NAV_LOAD, 202);
    }

    #[test]
    fn vm_main_commands_match_sdk() {
        assert_eq!(GAME_INIT, 0);
        assert_eq!(GAME_SHUTDOWN, 1);
        assert_eq!(GAME_CLIENT_CONNECT, 2);
        assert_eq!(GAME_CLIENT_BEGIN, 3);
        assert_eq!(GAME_CLIENT_USERINFO_CHANGED, 4);
        assert_eq!(GAME_CLIENT_DISCONNECT, 5);
        assert_eq!(GAME_CLIENT_COMMAND, 6);
        assert_eq!(GAME_RUN_FRAME, 8);
        // `GAME_CLIENT_THINK` (7) sits between them; the console-command event
        // is what carries `rcon mute`/`unmute` to the module.
        assert_eq!(GAME_CONSOLE_COMMAND, 9);
    }

    #[test]
    fn engine_version_gate_string_is_ascii() {
        assert!(ORIGINAL_ENGINE_VERSION.is_ascii());
        assert_eq!(
            ORIGINAL_ENGINE_VERSION.as_bytes(),
            b"JAmp: v1.0.1.1 linux-i386 Nov 10 2003"
        );
    }

    #[test]
    fn team_mode_and_pers_connected_constants_match_sdk() {
        // gametype_t ordinals (bg_public.h) and the TeamCount skip value.
        assert_eq!(GT_TEAM, 6);
        assert_eq!(GT_CTF, 8);
        assert_eq!(CON_DISCONNECTED, 0);
        assert_eq!(CON_CONNECTED, 2);
        assert_eq!(OFFSET_PERS_CONNECTED, 0);
    }

    #[test]
    fn engine_struct_offsets_match_layout_oracle() {
        // Regression pins from the i386 layout oracle (g++ -m32, SDK headers).
        // Re-derive with tools/layout/ if the SDK surface is ever re-read.
        assert_eq!(OFFSET_CLIENT_USERINFO, 4);
        assert_eq!(OFFSET_CLIENT_RELIABLE_SEQUENCE, 132104);
        assert_eq!(OFFSET_CLIENT_RELIABLE_ACKNOWLEDGE, 132108);
        assert_eq!(OFFSET_CLIENT_MESSAGE_ACKNOWLEDGE, 132116);
        assert_eq!(OFFSET_CLIENT_GAMESTATE_MESSAGE_NUM, 132120);
        assert_eq!(OFFSET_CLIENT_LAST_USERCMD, 132128);
        // `lastUsercmd` (28) + `lastMessageNum` (4) + `lastClientCommand` (4)
        // end exactly where the binary places `lastClientCommandString`.
        assert_eq!(
            OFFSET_CLIENT_LAST_USERCMD + SIZEOF_USERCMD + 8,
            OFFSET_CLIENT_LAST_CLIENT_COMMAND
        );
        assert_eq!(OFFSET_CLIENT_LAST_CLIENT_COMMAND, 132164);
        assert_eq!(OFFSET_CLIENT_GENTITY, 133188);
        assert_eq!(OFFSET_CLIENT_DOWNLOAD_NAME, 133224);
        assert_eq!(OFFSET_CLIENT_DOWNLOAD, 133288);
        assert_eq!(OFFSET_CLIENT_FRAMES, 133412);
        assert_eq!(OFFSET_CLIENT_PING, 234532);
        assert_eq!(OFFSET_CLIENT_SNAPSHOT_MSEC, 234540);
        assert_eq!(OFFSET_CLIENT_NETCHAN, 234548);
        assert_eq!(OFFSET_SV_SV_ENTITIES, 8880);
        assert_eq!(OFFSET_SV_GENTITIES, 647860);
        assert_eq!(OFFSET_SV_GENTITY_SIZE, 647864);
        assert_eq!(OFFSET_SVS_CLIENTS, 12);
        assert_eq!(OFFSET_SHARED_SVFLAGS, 0x238);
        assert_eq!(SVF_BOT, 8);
        assert_eq!(OFFSET_GENTITY_CLIENT, 864);
        assert_eq!(OFFSET_GENTITY_DAMAGE_REDIRECT, 1488);
        assert_eq!(OFFSET_GCLIENT_PERS, 1552);
        assert_eq!(OFFSET_GCLIENT_SESS, 1708);
        assert_eq!(OFFSET_PERS_CMD, 4);
        assert_eq!(OFFSET_PERS_NETNAME, 48);
        assert_eq!(OFFSET_PERS_TEAM_STATE_LOCATION, 100);
        assert_eq!(OFFSET_PERS_TEAM_INFO, 152);
        assert_eq!(OFFSET_PERS_VOTE_COUNT, 144);
        assert_eq!(OFFSET_GCLIENT_MGAMEFLAGS, 7216);
        assert_eq!(OFFSET_GCLIENT_SWITCH_TEAM_TIME, 0x173c);
        assert_eq!(OFFSET_PS_WEAPON, 176);
        assert_eq!(OFFSET_PS_LEGS_FLIP, 120);
        assert_eq!(OFFSET_PS_TORSO_FLIP, 124);
        assert_eq!(OFFSET_ENTITY_POWERUPS, 292);
        assert_eq!(TEAM_MAXOVERLAY, 32);
        assert_eq!(OFFSET_SESS_SESSION_TEAM, 0);
        assert_eq!(OFFSET_LEVEL_TIME, 32);
        assert_eq!(OFFSET_LEVEL_FRAMENUM, 28);
        assert_eq!(OFFSET_LEVEL_WARMUP_TIME, 16);
        assert_eq!(OFFSET_LEVEL_START_TIME, 40);
        assert_eq!(OFFSET_LEVEL_TEAM_SCORES, 44);
        assert_eq!(OFFSET_LEVEL_TEAM_SCORES_RED, 48);
        assert_eq!(OFFSET_LEVEL_TEAM_SCORES_BLUE, 52);
        assert_eq!(OFFSET_LEVEL_FOLLOW1, 212);
        assert_eq!(OFFSET_LEVEL_FOLLOW2, 216);
        assert_eq!(OFFSET_LEVEL_CLIENTS, 0);
        assert_eq!(OFFSET_LEVEL_MAXCLIENTS, 24);
        assert_eq!(OFFSET_LEVEL_VOTE_STRING, 240);
        assert_eq!(OFFSET_LEVEL_VOTE_DISPLAY_STRING, 1264);
        assert_eq!(OFFSET_LEVEL_VOTE_TIME, 2288);
        assert_eq!(OFFSET_LEVEL_VOTE_EXECUTE_TIME, 2292);
        assert_eq!(OFFSET_LEVEL_VOTE_YES, 2296);
        assert_eq!(OFFSET_LEVEL_VOTE_NO, 2300);
        assert_eq!(OFFSET_GENTITY_S_ETYPE, 4);
        assert_eq!(OFFSET_GENTITY_S_EFLAGS, 8);
        assert_eq!(OFFSET_GENTITY_S_OTHER_ENTITY_NUM, 188);
        assert_eq!(OFFSET_GENTITY_S_OTHER_ENTITY_NUM2, 192);
        assert_eq!(OFFSET_GENTITY_S_OWNER, 280);
        assert_eq!(OFFSET_GENTITY_S_IMODEL_SCALE, 332);
        assert_eq!(OFFSET_GENTITY_S_WEAPON, 296);
        assert_eq!(OFFSET_GENTITY_S_SABER_HOLSTERED, 256);
        assert_eq!(OFFSET_GENTITY_S_SABER_IN_FLIGHT, 240);
        assert_eq!(OFFSET_GENTITY_S_LOOP_SOUND, 204);
        assert_eq!(OFFSET_GCLIENT_SABER, 1952);
        assert_eq!(SIZEOF_SABER_INFO, 2156);
        assert_eq!(OFFSET_SABER_SOUND_LOOP, 204);
        assert_eq!(OFFSET_SABER_NUM_BLADES, 212);
        assert_eq!(OFFSET_SABER_BLADE, 216);
        assert_eq!(SIZEOF_BLADE_INFO, 204);
        assert_eq!(OFFSET_BLADE_ACTIVE, 0);
        assert_eq!(OFFSET_BLADE_LENGTH, 12);
        assert_eq!(OFFSET_BLADE_MUZZLE_POINT, 28);
        assert_eq!(OFFSET_BLADE_MUZZLE_DIR, 52);
        assert_eq!(MAX_BLADES, 8);
        assert_eq!(MAX_SABERS, 2);
        assert_eq!(WP_SABER, 1);
        assert_eq!(OFFSET_GENTITY_S_POS_TRBASE, 28);
        assert_eq!(OFFSET_GENTITY_S_TRICKED_1, 152);
        assert_eq!(OFFSET_GENTITY_S_TRICKED_2, 156);
        assert_eq!(OFFSET_GENTITY_S_TRICKED_3, 160);
        assert_eq!(OFFSET_GENTITY_S_TRICKED_4, 164);
        assert_eq!(EF_DEAD, 0x02);
        assert_eq!(EF_NODRAW, 0x100);
        assert_eq!(OFFSET_GENTITY_R_OWNER, 660);
        assert_eq!(OFFSET_GENTITY_R_MINS, 580);
        assert_eq!(OFFSET_GENTITY_R_MAXS, 592);
        assert_eq!(OFFSET_GENTITY_R_CONTENTS, 604);
        assert_eq!(OFFSET_GENTITY_R_LINKED, 560);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_AREABYTES, 0);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_AREABITS, 4);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_PS, 36);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_VPS, 1588);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_NUM_ENTITIES, 3140);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_FIRST_ENTITY, 3144);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_PS_CLIENT_NUM, 208);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_PS_VIEWANGLES, 220);
        assert_eq!(OFFSET_SNAPSHOT_ENUMS_LIST, 4);
        assert_eq!(OFFSET_SV_STATE, 0);
        assert_eq!(OFFSET_SV_CHECKSUM_FEED, 16);
        assert_eq!(OFFSET_SV_SNAPSHOT_COUNTER, 20);
        assert_eq!(OFFSET_SV_CONFIGSTRINGS, 2080);
        assert_eq!(OFFSET_SV_SV_ENTITIES, 8880);
        assert_eq!(SIZEOF_SV_ENTITY_T, 624);
        assert_eq!(OFFSET_SV_ENTITY_BASELINE, 8);
        assert_eq!(OFFSET_SV_ENTITY_SNAPSHOT_COUNTER, 620);
        assert_eq!(OFFSET_SVS_SNAPFLAG_SERVER_BIT, 8);
        assert_eq!(SIZEOF_PLAYER_STATE, 1552);
        assert_eq!(OFFSET_PS_COMMAND_TIME, 0);
        assert_eq!(OFFSET_PS_PM_TYPE, 4);
        assert_eq!(OFFSET_PS_PM_FLAGS, 12);
        assert_eq!(OFFSET_PS_ORIGIN, 20);
        assert_eq!(OFFSET_USERCMD_BUTTONS, 16);
        assert_eq!(OFFSET_PS_VIEWHEIGHT, 196);
        assert_eq!(OFFSET_PS_PING, 524);
        assert_eq!(OFFSET_PS_M_I_VEHICLE_NUM, 1436);
        assert_eq!(MAX_CONFIGSTRINGS, 1700);
        assert_eq!(MAX_MAP_AREA_BYTES, 32);
        assert_eq!(MAX_MSGLEN, 16384);
        assert_eq!(PMF_FOLLOW, 4096);
        assert_eq!(SS_GAME, 2);
        assert_eq!(ENTITYNUM_NONE, 1023);
        assert_eq!(ENTITYNUM_WORLD, 1022);
        assert_eq!(ENTITYNUM_MAX_NORMAL, 1022);
        assert_eq!(ET_GENERAL, 0);
        assert_eq!(ET_ITEM, 2);
        assert_eq!(ET_MOVER, 6);
        assert_eq!(CONTENTS_TRIGGER, 0x400);
        assert_eq!(CONTENTS_SOLID, 1);
        assert_eq!(CONTENTS_LAVA, 0x2);
        assert_eq!(CONTENTS_TERRAIN, 0x1000);
        assert_eq!(CONTENTS_SLIME, 0x2_0000);
        assert_eq!(MASK_OPAQUE, 0x2_1003);
        assert_eq!(CONTENTS_PLAYERCLIP, 0x10);
        assert_eq!(MASK_CAMERACLIP, 0x1011);
        assert_eq!(OFFSET_SNAPSHOT_FRAME_PS_FORCE_POWERS_ACTIVE, 916);
        assert_eq!(FP_SEE, 14);
        assert_eq!(core::mem::size_of::<Trace>(), 48);
        assert_eq!(core::mem::offset_of!(Trace, startsolid), 1);
        assert_eq!(core::mem::offset_of!(Trace, fraction), 4);
        assert_eq!(core::mem::offset_of!(Trace, endpos), 8);
        assert_eq!(core::mem::offset_of!(Trace, plane), 20);
        assert_eq!(core::mem::offset_of!(Trace, contents), 44);
        assert_eq!(OFFSET_MSG_OOB, 8);
        assert_eq!(OFFSET_MSG_DATA, 12);
        assert_eq!(OFFSET_MSG_CURSIZE, 20);
        assert_eq!(OFFSET_MSG_READCOUNT, 24);
        assert_eq!(OFFSET_MSG_BIT, 28);
        assert_eq!(OFFSET_NETCHAN_REMOTE_ADDRESS, 234556);
        assert_eq!(OFFSET_NETCHAN_QPORT, 28);
        assert_eq!(OFFSET_NETCHAN_UNSENT_FRAGMENTS, 49200);
    }

    #[test]
    fn client_snapshot_layout_matches_binary() {
        // `cl->frames[PACKET_BACKUP]` (R-0XX binary check: SV_CalcPings at
        // 0x8057204 walks 32 slots with a 0xc58 = 3160 stride and loads
        // messageSent +0xc4c / messageAcked +0xc50 per slot).
        assert_eq!(PACKET_BACKUP, 32);
        assert_eq!(PACKET_MASK, 31);
        assert_eq!(SIZEOF_CLIENT_SNAPSHOT_T, 3160);
        assert_eq!(OFFSET_CLIENT_SNAPSHOT_MESSAGE_SENT, 3148);
        assert_eq!(OFFSET_CLIENT_SNAPSHOT_MESSAGE_ACKED, 3152);
        assert_eq!(
            OFFSET_CLIENT_SNAPSHOT_MESSAGE_ACKED,
            OFFSET_CLIENT_SNAPSHOT_MESSAGE_SENT + 4
        );
        // the frames array ends exactly where cl->ping begins
        assert_eq!(
            OFFSET_CLIENT_PING - OFFSET_CLIENT_FRAMES,
            PACKET_BACKUP * SIZEOF_CLIENT_SNAPSHOT_T
        );
        // absolute addresses of frames[0].messageSent/messageAcked
        assert_eq!(
            OFFSET_CLIENT_FRAMES + OFFSET_CLIENT_SNAPSHOT_MESSAGE_SENT,
            136560
        );
        assert_eq!(
            OFFSET_CLIENT_FRAMES + OFFSET_CLIENT_SNAPSHOT_MESSAGE_ACKED,
            136564
        );
    }

    #[test]
    fn gentity_world_entity_offsets_match_layout_oracle() {
        // Per-instance world-entity clone pass (D-006 extension). i386 layout
        // oracle over the SDK headers, 2026-10-18; `sizeof(gentity_t) 1516`,
        // `r 560`, `client 864` are the same anchors as the pins above.
        assert_eq!(OFFSET_GENTITY_S_NUMBER, 0);
        assert_eq!(OFFSET_GENTITY_S_POS, 16);
        assert_eq!(OFFSET_GENTITY_S_APOS, 52);
        assert_eq!(OFFSET_GENTITY_S_TIME, 88);
        assert_eq!(OFFSET_GENTITY_S_TIME2, 92);
        assert_eq!(OFFSET_GENTITY_S_MODELINDEX, 224);
        assert_eq!(OFFSET_GENTITY_S_MODELINDEX2, 228);
        assert_eq!(OFFSET_GENTITY_S_SOLID, 268);
        assert_eq!(OFFSET_GENTITY_TARGETNAME, 796);
        assert_eq!(OFFSET_GENTITY_CLASSNAME, 800);
        assert_eq!(OFFSET_GENTITY_INUSE, 880);
        assert_eq!(OFFSET_GENTITY_SPAWNFLAGS, 888);
        assert_eq!(OFFSET_GENTITY_NEVER_FREE, 956);
        assert_eq!(OFFSET_GENTITY_FLAGS, 960);
        assert_eq!(OFFSET_GENTITY_FREETIME, 972);
        assert_eq!(OFFSET_GENTITY_CLIPMASK, 996);
        assert_eq!(OFFSET_GENTITY_MOVER_STATE, 1012);
        assert_eq!(OFFSET_GENTITY_PARENT, 1036);
        assert_eq!(OFFSET_GENTITY_NEXT_TRAIN, 1040);
        assert_eq!(OFFSET_GENTITY_PREV_TRAIN, 1044);
        assert_eq!(OFFSET_GENTITY_POS1, 1048);
        assert_eq!(OFFSET_GENTITY_POS2, 1060);
        assert_eq!(OFFSET_GENTITY_TARGET, 1096);
        assert_eq!(OFFSET_GENTITY_TARGET2, 1100);
        assert_eq!(OFFSET_GENTITY_TEAM, 1120);
        assert_eq!(OFFSET_GENTITY_NEXTTHINK, 1188);
        assert_eq!(OFFSET_GENTITY_THINK, 1192);
        assert_eq!(OFFSET_GENTITY_REACHED, 1196);
        assert_eq!(OFFSET_GENTITY_BLOCKED, 1200);
        assert_eq!(OFFSET_GENTITY_TOUCH, 1204);
        assert_eq!(OFFSET_GENTITY_USE, 1208);
        assert_eq!(OFFSET_GENTITY_DIE, 1216);
        assert_eq!(OFFSET_GENTITY_TAKEDAMAGE, 1236);
        assert_eq!(OFFSET_GENTITY_COUNT, 1360);
        assert_eq!(OFFSET_GENTITY_CHAIN, 1372);
        assert_eq!(OFFSET_GENTITY_TEAMCHAIN, 1388);
        assert_eq!(OFFSET_GENTITY_TEAMMASTER, 1392);
        assert_eq!(OFFSET_GENTITY_WAIT, 1408);
        assert_eq!(OFFSET_GENTITY_DELAY, 1416);
        assert_eq!(OFFSET_GENTITY_TARGET_ENT, 1132);
        assert_eq!(OFFSET_GENTITY_GENERIC_VALUE1, 1420);
        assert_eq!(OFFSET_GENTITY_M_P_VEHICLE, 536);
        assert_eq!(OFFSET_GENTITY_GHOUL2, 540);
        assert_eq!(OFFSET_GENTITY_ENEMY, 1376);
        assert_eq!(OFFSET_GENTITY_LAST_ENEMY, 1380);
        assert_eq!(OFFSET_GENTITY_ACTIVATOR, 1384);
    }

    #[test]
    fn temp_event_sound_constants_match_bg_public() {
        // `entity_event_t` (bg_public.h) and the `EF_PLAYER_EVENT` flag: the
        // numbers were re-counted 2026-10-18 and cross-checked against the
        // oracle-counted 2026-09-15 pins below.
        assert_eq!(ET_EVENTS, 18);
        assert_eq!(EV_GHOUL2_MARK, 13);
        assert_eq!(EV_GLOBAL_DUEL, 14);
        assert_eq!(EV_VEH_FIRE, 24);
        assert_eq!(EV_SABER_HIT, 30);
        assert_eq!(EV_SABER_BLOCK, 31);
        assert_eq!(EV_SABER_CLASHFLARE, 32);
        assert_eq!(EV_DISRUPTOR_SNIPER_SHOT, 36);
        assert_eq!(EV_DISRUPTOR_HIT, 38);
        // `G_PreDefSound` (`w_force.c:44`): the force-jump/protect/absorb event.
        assert_eq!(EV_PREDEFSOUND, 40);
        assert_eq!(EV_LOCALTIMER, 43);
        // Respawning/teleporting players (`sound/player/telein.wav`).
        assert_eq!(EV_PLAYER_TELEPORT_IN, 64);
        assert_eq!(EV_PLAYER_TELEPORT_OUT, 65);
        // `G_PlayEffect`/`G_PlayEffectID` (`g_utils.c:1250-1284`): the
        // owner-less positional effect family.
        assert_eq!(EV_PLAY_EFFECT, 68);
        assert_eq!(EV_PLAY_EFFECT_ID, 69);
        assert_eq!(EV_PLAY_PORTAL_EFFECT_ID, 70);
        assert_eq!(EV_MUTE_SOUND, 74);
        assert_eq!(EV_GENERAL_SOUND, 76);
        assert_eq!(EV_GLOBAL_SOUND, 77);
        assert_eq!(EV_GLOBAL_TEAM_SOUND, 78);
        assert_eq!(EV_ENTITY_SOUND, 79);
        assert_eq!(EV_GLASS_SHATTER, 81);
        assert_eq!(EV_DEBRIS, 82);
        assert_eq!(EV_CONC_ALT_IMPACT, 84);
        assert_eq!(EV_MISSILE_MISS, 86);
        assert_eq!(EV_OBITUARY, 93);
        assert_eq!(EV_FORCE_DRAINED, 96);
        assert_eq!(EV_SCOREPLUM, 98);
        assert_eq!(EV_SHIELD_HIT, 110);
        assert_eq!(EV_SIEGESPEC, 191);
        assert_eq!(EF_PLAYER_EVENT, 0x20);
    }
}
