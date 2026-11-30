Jampgame Proxy Rust Rewrite
Project goal

Rewrite jampgame_proxy from C/C++ to Rust while preserving its existing behavior and binary compatibility where required.

After compatibility is established, the Rust implementation may introduce improvements and new features.

Repository structure
original/jedi-academy-sdk/ — Raven Jedi Academy MP SDK 1.01 (game/cgame/ui + shared headers). Build source for `jampgamei386.so`. Authoritative for game-module ABI. Reference material only.
original/jedi-academy/ — base Jedi Academy source (engine + game) used to build `linuxjampded`. Authoritative for engine behavior: `codemp/server/` (game-server), `codemp/qcommon/vm.cpp` + `codemp/unix/unix_main.c` (`Sys_LoadDll` loader), `codemp/server/sv_game.cpp` (`VM_Create("jampgame")`), `codemp/qcommon/common.cpp` (`version` cvar construction). NOT authoritative for game-module ABI where `codemp/game/` diverges from the SDK (same divergences as below). Reference material only.
original/jalinuxded_1.011/ — shipped 2003 binaries (`linuxjampded`, `jampgamei386.so`). Binary/runtime reference. Reference material only.
rust/ — Rust implementation (the primary codebase).

Note: the original C++ proxy source (`original/jampgame-proxy/`) was removed after the migration (2026-09-10). Historical docs citing its paths refer to the upstream repo — recover it with `git clone https://github.com/VincentMarnier/jampgame_proxy <dir>` (pinned source commit `687997412ea6e5ead93f5c7b25db552590a2eeb1`; the submodule's git history is also retained locally in `.git/modules/original/jampgame-proxy`). Do not rebuild conclusions from the Rust code alone where a doc cites the original source.
docs/ — reverse-engineering results, specifications, architecture documentation, and decisions.
tests/ — compatibility, differential, integration, and regression tests.
tools/ — scripts and tools used to analyze the original implementation and validate the Rust implementation.
.opencode/ — OpenCode-specific agents, skills, commands, and tools.

`website` branch — project website (static Next.js export, deployed to GitHub Pages at <https://vincentmarnier.github.io/jampgame-proxy-rs/>). Web-only: the proxy source of truth stays on `main`; do not merge `main` into it nor copy `rust/`/`original/`/`tools/` there; verify site facts against `origin/main`.

Documentation

README.md is for humans: what the proxy is, its features and cvars, and how to use and build it. Keep agent instructions, evidence trails and `docs/` pointers out of it; those belong here or in docs/.

docs/ holds the reverse-engineering evidence, the architecture notes and the decisions taken during the port. Decisions behind features described in README.md:

- docs/decisions/0001-bootstrap-core.md — bootstrap core, the i386 4-byte stack alignment finding and the `-mstackrealign` / SSE-off workaround.
- docs/decisions/0002-scope.md — port scope; records the cvars deliberately dropped from the original C++ proxy (`proxy_sv_pingFix`, `proxy_sv_sabersFps`, `proxy_sv_disableKillCmd`) and the original anti-wallhack implementation (the cvar is re-added by D-023).
- docs/decisions/0022-fov-cap.md — per-viewer FOV cap (`proxy_sv_maxFov*`) and the shared hide/restore path.
- docs/decisions/0023-anti-wallhack.md — anti-wallhack (`proxy_sv_antiWallHack*`) built on the FOV cap's hide path and sample points (line-of-sight traces).
- docs/decisions/0005-team-size-rules.md — per-team-size game rules (`proxy_sv_teamSizeRules`) and their interaction with `proxy_sv_lockTeamsAfterXSecs`.
- docs/decisions/0006-parallel-tffa.md — parallel self-organized TFFA matches (`proxy_parallel_tffas_*`, GT_TEAM; the pre-rename `proxy_tffa_*` spellings remain as aliases, D-026).
- docs/decisions/0025-parallel-duels.md — parallel duels on GT_DUEL (`proxy_parallel_duels_enable`): the shared instancing core, ladder formation/bump/queue, per-round resolution, carried `map_restart`, per-viewer duel HUD/board and stock-duel suppression; records the `SetTeamQuick` binary finding and the restart classifier.
- docs/decisions/0026-tffa-cvar-rename.md — the `proxy_tffa_*` → `proxy_parallel_tffas_*` cvar rename, the legacy spellings kept as registered aliases, and the canonical-unless-default resolution rule.
- docs/decisions/0027-server-demos.md — server-side demo recording (`.dm_26`), the shadow-state recorder, publication over the proxy's HTTP listener, retention and the accepted guards.
- docs/decisions/0028-ping-equalize.md — ping equalisation (`proxy_sv_pingEqualize`): a server-side delay added to low-ping players' inbound usercmds, target = min(cap, slowest ping), 500 ms/deadband tracking, the 1 ms/command ramp, the `ps.ping` display and `eff` netStatus column, and the prediction-window cap rationale.
- docs/decisions/0029-demo-listing-metadata.md — `/demos` metadata decoded from closed demo files, the HTTP cache and its limits.
- docs/decisions/0030-team-shuffle.md — the `callvote shuffle <players per team>` vote (`proxy_sv_teamShuffle`, `proxy_sv_teamShuffleMinTeamSize`), the 30 s `/ready` window, the pristine-`SetTeam` spectator reset and the balanced equal-team placement rule.
- docs/decisions/0031-instance-local-team-notices.md — team-change centre prints stay inside the joining player's instance.
- docs/decisions/0032-per-instance-limits.md — per-instance TFFA limits (`fraglimit`/`timelimit`), votes and restarts: each match owns its limits (seeded from the server), in-instance `rcon` and `callvote` change only that match, a match-only `map_restart` resets its tallies, respawns its players and rebuilds its doors/items, and each viewer's stock client is pointed at that match's clock and limits (`CS_LEVEL_START_TIME` + a per-viewer `CS_SERVERINFO`).
- docs/decisions/0033-match-intermission.md — a match that reaches its limit enters its own intermission: the stock board, READY markers and ready/exit rule scoped to that match, then a local restart of only that match (other matches keep playing).
- docs/decisions/README.md — index of the decision records.

Source authority (game vs engine)

For game-module ABI (trap ordinals, `vmMain`/`dllEntry` signatures, `level`/`g_entities`, `g_*` structs), `original/jedi-academy-sdk/` is authoritative (the former proxy `src/sdk/` was verified byte-identical to the pristine SDK for these types before the proxy source was removed). `original/jedi-academy/codemp/` must not be used for game ABI where it diverges from the SDK (known divergences: commented-out `BOTLIB_AI_*CHAT*` block, missing `G_G2_COLLISIONDETECTCACHE`, missing `BOTLIB_EA_*` syscall wrappers, `g_entities` as pointer instead of array, older saber structs).
For engine behavior, `original/jedi-academy/codemp/` is the base source used to build `linuxjampded`: `codemp/server/` (game-server), `codemp/qcommon/vm.cpp:471-518` (`VM_Create` → `Sys_LoadDll` dynamic path used by PC/dedicated builds via `jk2mp.vcproj`/`WinDed.vcproj`), `codemp/unix/unix_main.c:323-434` (`Sys_LoadDll` implementation whose format strings match the shipped binary), `codemp/qcommon/common.cpp:1511-1512` (`version` cvar construction). `codemp/qcommon/vm_console.cpp` is the Xbox static-namespace path (`x_exe.vcproj:495`), not the PC/dedicated loader. The SDK contains no engine implementation and is not an engine reference. The shipped binary wins where source and binary diverge (e.g. `AutoVersion.h` drift, post-1.01 game-side changes).
Critical rules
Original source is immutable

Never modify anything under original/.

The original implementation is a reference and source of evidence.

Do not "fix" the original implementation unless explicitly requested.

Evidence over assumptions

When analyzing the original implementation, distinguish between:

observed facts
source-code evidence
binary-analysis evidence
runtime observations
hypotheses
verified conclusions

Never present an inference as a fact.

When uncertainty exists, document it in docs/ and propose an experiment that could resolve it.

ABI preservation

ABI compatibility is critical.

Never change any of the following without explicitly documenting and verifying the consequences:

exported symbol names
calling conventions
function signatures
integer widths
pointer representation
structure layout
structure alignment
enum representation
symbol visibility
global data layout
ownership assumptions at FFI boundaries

Prefer #[repr(C)] for C-compatible structures.

Keep unsafe code isolated and documented.

Rust implementation

The Rust implementation should preserve observable behavior during the compatibility phase.

Do not make behavior changes merely because the Rust version can be made more idiomatic.

Prefer small, reviewable changes.

Run formatting, compilation, linting, and relevant tests after modifications.

Testing

Tests are authoritative.

Never remove or weaken a test merely to make an implementation pass.

When possible, compare the Rust implementation against the original implementation.

Prefer reproducible tests over manual verification.

Reverse engineering

Use the least expensive tool that can answer the question.

Prefer:

source-code search
nm
readelf
objdump / llvm-objdump
Ghidra (if available in `tools/`)
GDB/runtime instrumentation

Do not use Ghidra when simple symbol or disassembly information is sufficient.

Generated information

Generated reverse-engineering output should be reproducible.

Do not manually edit generated analysis artifacts.

Record conclusions and interpretations in docs/.

Changes

Before making a significant change:

Understand the existing behavior.
Identify relevant source and binary evidence.
Identify ABI implications.
Define or update tests.
Implement the smallest appropriate change.
Run the relevant verification.
Document important discoveries.
AI behavior

When uncertain, investigate rather than guess.

If evidence conflicts, report the conflict.

Do not silently invent missing information.

Do not claim that behavior is verified unless there is evidence supporting the claim.