# D-034 — A spectate-only TFFA join, with a registered match password

Date: 2026-11-30. Status: accepted (user directive), landed. Amends D-006.1
(command surface) and D-006.15 (passwords). Automated tests plus the live
two-client path (a player follows a match's player, is refused a team, registers
the password, then joins) in the runtime harness
(`tools/runtime/a6_tffa_spectate_join.py`), which needs real clients and cannot
run inside `cargo test`.

## Requirement

Players should enter a parallel TFFA match by **watching it**: follow one of its
players with the game's own `follow`/`follownext`, then type `/team red|blue`
(or `team free`). The explicit `tffa_join <id> [password]` and `tffa_list`
commands are removed. A protected match is still playable: the player registers
its password once with `tffa_password <password>`, and the next team join in
that match uses the registered password.

## Commands

- `tffa_create [password]` is unchanged: it opens a match, joins the creator to
  its smaller side and authorises them (`TffaMatch::password`,
  `TffaState::pass_ok`, D-006.15).
- `tffa_join` and `tffa_list` are gone. No command names a match id any more.
  The only instance move left is the one `/team red|blue` already made when a
  spectator followed a player of another match: `join_spectated_instance`
  travels to the watched instance as a spectator and lets the engine's `team`
  path run there.
- `tffa_password <password>` stores the password for the requesting client.
  It may be given while following a player of the target match (before the
  move), or while already spectating it. With no argument it prints its usage;
  a password longer than `MAX_TFFA_PASSWORD` (32 bytes) is refused without
  replacing the previous one. Passwords are case-sensitive and one client
  command argument (quoting allows spaces).
- Going back to the main game is the same move: follow a player there and join
  a team. There is no separate `tffa_leave`/`tffa_join 0` path.

## Follow binds the instance

Following is not only a view: the per-frame pass (`adopt_followed_instances`)
assigns the spectator to the followed player's instance as soon as the follow
starts. So a spectator watching a player of TFFA 1 is a member of TFFA 1, and
`/team red|blue` plays there; if they stop following and free-roam, they stay in
TFFA 1 because `client_match`/`home` now name it. Following a player of TFFA 0
moves the same membership back to TFFA 0. A promoted game keeps its own identity
(`main_origin`) when its player is followed in the main runtime slot.

The adoption uses the same `assign_client_instance` move as a team request
(per-match score and end-game-stats reset, `forget_return_rosters`), then
rebroadcasts that client's `CS_PLAYERS` slot. A followed created match that is
inactive, in its end/intermission window or already at
`proxy_parallel_tffas_maxGroupSize` is not adopted: it can still be watched
through `effective_match`, but the spectator is not made a member (this keeps
the playing-roster cap meaningful). Already being a member is a no-op, so the
per-frame pass does not reset scores every frame.

A created match with no **playing** client is closed by the existing per-frame
sweep (`empty_created_matches` → `close_instance`). That includes a match whose
only remaining members are spectators/followers: they are returned to TFFA 0,
runtime and identity, and the slot is freed. TFFA 0 (main) is never reported for
closure.

## Storage and enforcement

`TffaState::pass_given[[u8; MAX_TFFA_PASSWORD]; MAX_CLIENTS]` and
`pass_given_len[client]` hold each client's registered password. It belongs to
the **client**, not to a match, so one registration covers the match they are
following before they travel to it. `TffaState::pass_ok` is unchanged: it still
records the match identity a creator (or a client that registered a matching
password while inside the match) is authorised for.

The enforcement point is still the `SetTeam` wrapper (D-006.15): it refuses a
RED/BLUE join (explicit or `PickTeam`/`team free`) unless the match of the
client's current identity is open, `pass_ok` names that identity, or the
registered `pass_given` equals that match's password. Spectating is never
gated, and a refused team request leaves the client where it was. The refusal
distinguishes the two cases: with no registration it says to use
`tffa_password <password>`, then `/team red|blue`; with a registered password
that does not match it says **Wrong password for this match** and asks for the
correct one, instead of pretending none was given.

When `tffa_password` is given while the client is already in a protected match
whose password it matches, the command also sets `pass_ok` for that identity,
so the following `/team red|blue` works and the reply says the password was
accepted. A non-matching registration in that match is reported as **Wrong
password for match N** immediately (unless the client is already authorised,
e.g. the match creator, whose existing access is not revoked); outside a
protected match the reply only confirms the registration, and the join itself
reports a wrong or missing password through the gate.

## Lifecycle

- A disconnect or a fresh client in the slot clears the registration with the
  rest of that client's overlay state (`forget_client_everywhere`).
- A `map_restart` carries it with the matches (`tffa_after_reset`); a full map
  change and disabling `proxy_parallel_tffas_enable` drop it with the overlay
  (`reset_round_state` / the disable reset).
- Closing a match clears `pass_ok` for its identity, but the client's registered
  password is kept: it is a credential of the player, not an authorisation to
  one id. A reused slot with the same password therefore stays open to a player
  who knew it, and a different password simply does not match.

## No password in the log

`tffa_password` joins `tffa_create` in `tffa::redact_client_command`: the
password token is replaced by `***` before the raw client command reaches the
verbose diagnostics log (`proxy_sv_debugLog 2`). Tokenisation still follows the
engine's `Cmd_TokenizeString`, so a quoted password with spaces is redacted as a
whole and a `//` comment stays untouched. Failed team joins are not logged as
suspicious any more: the only password command stores a credential and never
reports a guess.

## Verification

`cargo test` (601 tests at the time of writing), `clippy --all-targets -D
warnings`, `fmt --check` and the i686 release build. The new/changed unit tests
are `tffa_password_is_stored_per_client_and_never_truncated`, the extended
`a_protected_match_refuses_play_until_its_password_is_given` (creator
authorisation, registered password, wrong/empty registration and the promoted
main case), `the_password_gate_reports_missing_versus_wrong` (the refusal text),
`client_command_logging_redacts_password_arguments` (both password
commands), the extended map-restart password test (registration carried and
dropped with the overlay), and the follow-membership tests
`following_binds_the_spectator_to_the_watched_instance` and
`an_empty_instance_returns_its_following_spectators_to_main`. The deleted
`tffa_join`/`tffa_list` tests go with the commands; `counted_match_size` keeps
the connected-only census regression. The updated
`tools/runtime/a6_tffa_spectate_join.sh` also passes against the i386 runtime
image: the open match join, the protected refusal/registration/join (including
the wrong-password refusal), the stock debounce outcome, free-roam membership
after following (TFFA 1), the move back to TFFA 0 after following a main
player, and an empty created match returning its follower and spectator to
TFFA 0 were observed with real synthetic clients.
