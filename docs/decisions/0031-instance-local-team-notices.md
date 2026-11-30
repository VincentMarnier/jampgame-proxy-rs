# 0031 — Team-change notices stay inside their instance

Date: 2026-11-29

## Context

With parallel TFFA matches, a player who joins a match that is not yours still
makes a **big** centre print appear on your screen. The stock game announces
every team change to the whole server:

```c
void BroadcastTeamChange( gclient_t *client, int oldTeam ) {
    ...
    trap_SendServerCommand( -1, va("cp \"%s" S_COLOR_WHITE " %s\n\"",
        client->pers.netname, G_GetStringEdString("MP_SVGAME", "JOINEDTHEREDTEAM")) );
    ...
}
```

(`original/jedi-academy-sdk/codemp/game/g_cmds.c:579-627`; the English strings
are `joined the red team.`, `joined the blue team.`, `joined the spectators.`
and `joined the battle.` in `strings/english/mp_svgame.str`.) The `-1` makes it
a server-wide `cp`, so players in another match are told about a join that does
not concern them.

The notice is reached from three places:

- `SetTeam` (`g_cmds.c:914`), which is how `tffa_create` and the spectated
  `/team` join (formerly `tffa_join`, D-034) move a client between teams and
  matches;
- `G_InitSessionData` on a first-time connect (`g_session.c:199,221`);
- `ClientConnect` itself for every connect of a team player
  (`g_client.c:2347-2350`, also the `map_restart` reconnect burst).

The name in the message is the raw `pers.netname` and the sentence comes from a
localized string, so the notice cannot be identified reliably from its text
alone (the name may be duplicated and colour-coded, and the sentence depends on
the server's language). The proxy therefore attributes it from the call it was
emitted in.

## Decision

1. A **team-notice subject** scope is opened around exactly the synchronous
   calls that can emit the notice:
   - the pristine `SetTeam` body in the `SetTeam` wrapper
     (`teamlock::set_team`);
   - the pristine `SetTeam` trampoline helper (`tffa::set_client_team`, used by
     `tffa_create`, the spectated `/team` join (formerly `tffa_join`, D-034),
     the match-close and shuffle paths);
   - the whole `GAME_CLIENT_CONNECT` forward (first-time connect, bot connect
     and the `map_restart` reconnect burst).
2. In the `G_SEND_SERVER_COMMAND` trap, a broadcast (`clientNum < 0`) `cp`
   emitted while the scope is open **and** opening with the subject's raw
   `pers.netname` followed by the stock colour reset (`^7 `) is **not**
   forwarded as a broadcast. The proxy sends the same text to every connected
   viewer whose `effective_match` equals the subject's `client_match`, then
   swallows the broadcast. A spectator following a player adopts that player's
   match, so the notice follows the watched game.
   The name check keeps the gate to the stock team-change line: another centre
   print fired inside the same call (a spawn point's `target_print`, say) keeps
   its full reach. The first-time notice from `G_InitSessionData` is nameless
   (`ClientUserinfoChanged` runs later), so an empty netname matches the `^7 `
   opening and is filtered too.
3. Nothing else is filtered: an addressed `cp`, the connect `print`
   (`… connected`), chat, obituaries and the proxy's own announcements keep
   their previous reach. Outside the instancing mode (`instances_enabled()`)
   the trap leaves the broadcast untouched, so a stock server behaves exactly
   as before.
4. No cvar: instance isolation is the point of the feature, and team chat is
   already split per match without a switch.

Consequences:

- A player joining match 2 no longer makes a centre print appear in match 1.
- The members of the joining player's match still get the stock notice (their
  own teammate joining), and the old match still gets the stock
  `joined the spectators.` when a player leaves it to travel — that line is a
  truthful in-instance event.
- On `map_restart`, each reconnecting player's carried team is re-announced to
  that player's own match only.
- A first-time connect is anchored to main (`on_client_connect` resets the
  assignment), so players already in a match do not get the connect-time
  `joined the red team.` of a newcomer who never enters their match.

## Evidence and limits

- The notice's shape (a `cp` opening with `cp "` and the subject's
  `pers.netname` + `^7 `) and its three call sites are source facts from the
  SDK, which is authoritative for the game module (AGENTS.md). The string table
  was read from the shipped `original/GameData/base/assets0.pk3`
  (`strings/english/mp_svgame.str`).
- The subject comes from the proxy's scope, not from the message text: the
  filter does not depend on the server's language or on resolving a name to a
  client. The name prefix is only a shape guard, so a notice for a player whose
  name legitimately repeats another's cannot be misattributed, and a
  non-notice `cp` is never narrowed.
- Not runtime-verified against `linuxjampded` + `jampgamei386.so` in this
  change: the evidence is the source path plus unit tests for the scope and the
  per-match visibility rule. A live two-match session (one player joining a
  created match, another watching main) is the experiment that would confirm
  the wire behaviour end to end.
- The shipped binary's `BroadcastTeamChange` is assumed to match the SDK body;
  the string references and the call sites are present in the module, but this
  change does not disassemble the function. If a future binary analysis shows a
  different notice command (for example the duel `VERSUS` branch that is
  commented out in the SDK), the gate only needs `is_center_print` widened.
