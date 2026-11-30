#!/usr/bin/env python3
"""A6: end-to-end check of a team request from a TFFA spectator.

Scenario (D-006, the follow-spectate join):

- `Alpha` creates match 1 (open) and is playing there.
- `Bravo` creates match 2 with the password `hunter2`.
- `Charlie` (spectator in main) follows `Alpha`, `Delta` follows `Bravo`.
- `Charlie` sends `team red`: must travel into match 1 and play there. A
  second `team blue` right after is refused by the base 5-second team-switch
  debounce.
- `Delta` sends `team red`: match 2 is protected, so the `SetTeam` password
  gate must answer with the `tffa_password <password>` invitation (and Delta
  must not be put on a team). `tffa_password wrongpw` is called out as wrong,
  a second `team red` is refused as wrong, then `tffa_password hunter2` is
  accepted and a later `team red` joins match 2.
- `Foxtrot` follows `Alpha`, free-roams in match 1 (`team spectator`), then
  follows `Echo` in main: following binds him to TFFA 1, and following a main
  player moves him back to TFFA 0.
- `Foxtrot` creates a match, `Echo` follows and spectates it, then `Foxtrot`
  goes spectator: the match has no player in game, is deleted, and both return
  to TFFA 0 (`Golf` stays in main and observes their base names).

Observables:
- The per-viewer `CS_PLAYERS` strings: before the move a player in another match
  is demoted to `(TFFA N)`/`t=3`; after the move the watched player is base
  (`n=<name>`, `t=1|2`) from the follower's view, and the moved spectator is no
  longer prefixed from the watched match's players' view.
- Delta stays a spectator in match 2 after the refusal, then joins its red team
  after registering the password.
- The invitation and acceptance prints reach Delta.
- Foxtrot's free roam keeps Alpha base; following Echo makes Alpha the
  `(TFFA 1) Alpha` outsider; after the empty match closes, Golf sees Foxtrot
  and Echo base again in TFFA 0.

Usage (inside the i386 runtime container, see a6_tffa_spectate_join.sh):
    python3 /rt/a6_tffa_spectate_join.py

Exit code 0 = PASS. The server console log lands in `artifacts/`.
"""
from __future__ import annotations

import argparse
import os
import random
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import a2_netstatus_groundtruth as a2  # noqa: E402
import jka_proto as jp  # noqa: E402

PASSWORD = "hunter2"

# `CS_PLAYERS = CS_ICONS + MAX_ICONS = 1131` (`bg_public.h` chain; the proxy's
# `sdk::CS_PLAYERS` is pinned to the same value).
CS_PLAYERS = 1131


class TffaServer(a2.ServerRun):
    """The A2 server launcher with a TFFA command line.

    `a2.ServerRun` always sets `g_gametype 0` before the extra arguments. Both
    `sv_maxclients` and `g_gametype` are `CVAR_LATCH`, and a `+set` on top of an
    earlier `+set` for the same cvar is finalised as `0` by the engine's startup
    sequence (measured: `+set g_gametype 0 +set g_gametype 6` starts as 0, while
    `+set g_gametype 6` alone starts as 6). This launcher therefore passes the
    team gametype only once.
    """

    def __init__(self, engine, port, sv_fps, gamedata, log_path, **kwargs):
        self.log_path = log_path
        self.log_file = open(log_path, "wb")
        cmd = [
            "stdbuf",
            "-oL",
            "-eL",
            engine,
            "+set",
            "dedicated",
            "1",
            "+set",
            "net_port",
            str(port),
            "+set",
            "fs_cdpath",
            gamedata,
            "+set",
            "sv_pure",
            "0",
            "+set",
            "sv_maxclients",
            "8",
            "+set",
            "sv_fps",
            str(sv_fps),
            "+set",
            "g_gametype",
            "6",
            "+set",
            "bot_enable",
            "0",
            "+set",
            "bot_minplayers",
            "0",
            "+set",
            "timelimit",
            "0",
            "+set",
            "fraglimit",
            "0",
            "+set",
            "proxy_sv_enable",
            "1",
            "+set",
            "proxy_parallel_tffas_enable",
            "1",
            "+set",
            "net_forcenonlocal",
            "1",
            "+map",
            "mp/ctf1",
        ]
        self.proc = subprocess.Popen(
            cmd,
            stdout=self.log_file,
            stderr=subprocess.STDOUT,
            cwd=os.path.dirname(engine),
        )


class TestClient(a2.ClientModel):
    """An A2 client that records every server command it receives."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.captured = []
        self.captured_at = []

    def handle_server_command(self, s):
        self.captured.append(s)
        self.captured_at.append(time.monotonic())


def print_texts(client):
    """The argument the client's cgame would pass to `CG_Printf`."""
    texts = []
    for command in client.captured:
        if not command.startswith("print "):
            continue
        args = tokenize(command)
        if len(args) >= 2:
            texts.append(args[1])
    return texts


def tokenize(line):
    """The parts of `Cmd_TokenizeString` a `print` line needs."""
    args = []
    i, n = 0, len(line)
    while i < n:
        while i < n and line[i] <= " ":
            i += 1
        if i >= n:
            break
        if line[i] == '"':
            i += 1
            start = i
            while i < n and line[i] != '"':
                i += 1
            args.append(line[start:i])
            i += 1
        else:
            start = i
            while i < n and line[i] > " ":
                i += 1
            args.append(line[start:i])
    return args


def info_pairs(info):
    """Split one `key\\value` info string into a dict."""
    if info is None:
        return {}
    parts = info.split("\\")
    return {parts[i]: parts[i + 1] for i in range(0, len(parts) - 1, 2)}


def player_info(client, name, before=None):
    """Latest `CS_PLAYERS` info string for the slot whose `n` is `name`."""
    found = None
    for command, at in zip(client.captured, client.captured_at):
        if before is not None and at >= before:
            break
        if not command.startswith("cs "):
            continue
        args = tokenize(command)
        if len(args) < 3:
            continue
        try:
            index = int(args[1])
        except ValueError:
            continue
        if not (CS_PLAYERS <= index < CS_PLAYERS + 32):
            continue
        value = args[2]
        if info_pairs(value).get("n") != name:
            continue
        found = value
    return found


def player_field(info, key):
    return info_pairs(info).get(key)


def run(*, port, engine, gamedata, artifacts, duration):
    log_path = os.path.join(artifacts, "a6_tffa_spectate_join_server.log")
    server = TffaServer(engine, port, 20, gamedata, log_path)
    try:
        if not server.wait_ready(port):
            raise RuntimeError(f"server did not become ready (see {log_path})")

        rng = random.Random(13)
        clients = {}
        for index, name in enumerate(
            ("Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf")
        ):
            # Distinct loopback sources keep the out-of-band per-address rate
            # bucket from dropping the later handshakes (they are one bucket
            # when all six use 127.0.0.1).
            link = a2.Link(
                ("127.0.0.1", port),
                rng=rng,
                source_ip=f"127.0.0.{index + 1}",
            )
            client = TestClient(
                name, link, tn=0, fps=60, maxpackets=30, snaps=20, lan=False
            )
            client.start_connect(time.monotonic() * 1000.0)
            clients[name] = client
        alpha, bravo, charlie, delta, echo, foxtrot, golf = (
            clients["Alpha"],
            clients["Bravo"],
            clients["Charlie"],
            clients["Delta"],
            clients["Echo"],
            clients["Foxtrot"],
            clients["Golf"],
        )

        steps = [
            (3.0, "create1", lambda now: alpha.send_command("tffa_create", now)),
            (
                3.2,
                "create2",
                lambda now: bravo.send_command(f"tffa_create {PASSWORD}", now),
            ),
            (5.0, "follow1", lambda now: charlie.send_command("follow Alpha", now)),
            (5.2, "follow2", lambda now: delta.send_command("follow Bravo", now)),
            (
                5.4,
                "foxtrot-follow",
                lambda now: foxtrot.send_command("follow Alpha", now),
            ),
            (
                7.0,
                "foxtrot-free",
                lambda now: foxtrot.send_command("team spectator", now),
            ),
            (8.5, "charlie-join", lambda now: charlie.send_command("team red", now)),
            (9.5, "charlie-retry", lambda now: charlie.send_command("team blue", now)),
            (9.0, "delta-join", lambda now: delta.send_command("team red", now)),
            (
                10.0,
                "foxtrot-follow-main",
                lambda now: foxtrot.send_command("follow Echo", now),
            ),
            (
                12.0,
                "delta-password-wrong",
                lambda now: delta.send_command("tffa_password wrongpw", now),
            ),
            (
                14.1,
                "delta-join-wrong",
                lambda now: delta.send_command("team red", now),
            ),
            (
                16.5,
                "delta-password",
                lambda now: delta.send_command(f"tffa_password {PASSWORD}", now),
            ),
            (
                14.3,
                "foxtrot-create",
                lambda now: foxtrot.send_command("tffa_create", now),
            ),
            (
                15.3,
                "echo-follow-foxtrot",
                lambda now: echo.send_command("follow Foxtrot", now),
            ),
            (19.2, "delta-join-2", lambda now: delta.send_command("team red", now)),
            (
                19.5,
                "foxtrot-leave",
                lambda now: foxtrot.send_command("team spectator", now),
            ),
        ]

        period = 1000.0 / 60.0
        next_frame = {id(c): time.monotonic() * 1000.0 for c in clients.values()}
        start = time.monotonic()
        done = set()
        fired_at = {}
        while time.monotonic() - start < duration:
            now = time.monotonic() * 1000.0
            elapsed = time.monotonic() - start
            for at, key, action in steps:
                if key not in done and elapsed > at:
                    action(now)
                    fired_at[key] = time.monotonic()
                    done.add(key)
            due = [c for c in clients.values() if next_frame[id(c)] <= now]
            if not due:
                time.sleep(0.001)
                continue
            for client in due:
                next_frame[id(client)] += period
                if next_frame[id(client)] < now - 100:
                    next_frame[id(client)] = now + period
                client.frame(now)

        ok = True

        def check(condition, message):
            nonlocal ok
            print(("PASS: " if condition else "FAIL: ") + message)
            ok = ok and condition

        for client in clients.values():
            print(f"--- {client.name}: state={client.state} connected={client.connected}")

        # Follow is what makes the watched instance the client's effective one:
        # Charlie sees Alpha base (own team), not as a prefixed outsider.
        charlie_alpha = player_info(
            charlie, "Alpha", before=fired_at.get("charlie-join")
        )
        check(
            charlie_alpha is not None
            and player_field(charlie_alpha, "n") == "Alpha"
            and player_field(charlie_alpha, "t") == "1",
            f"Charlie follows Alpha and sees him base: {charlie_alpha!r}",
        )

        # Requirement: following Alpha puts Foxtrot in TFFA 1 at once, so after
        # he stops following and free-roams he is still in TFFA 1 and Alpha is
        # still base (an outsider would be `(TFFA 1) Alpha` with t=3).
        foxtrot_free_alpha = player_info(
            foxtrot, "Alpha", before=fired_at.get("foxtrot-follow-main")
        )
        check(
            foxtrot_free_alpha is not None
            and player_field(foxtrot_free_alpha, "n") == "Alpha"
            and player_field(foxtrot_free_alpha, "t") == "1",
            f"Foxtrot free-roams in TFFA 1 after following Alpha: "
            f"{foxtrot_free_alpha!r}",
        )
        # Requirement: following a player of TFFA 0 afterwards moves Foxtrot
        # back: Alpha is now the prefixed outsider.
        foxtrot_outside_alpha = player_info(
            foxtrot, "(TFFA 1) Alpha", before=fired_at.get("delta-join-2")
        )
        check(
            foxtrot_outside_alpha is not None
            and player_field(foxtrot_outside_alpha, "t") == "3",
            f"Foxtrot is back in TFFA 0 after following Echo: "
            f"{foxtrot_outside_alpha!r}",
        )

        # Delta travelled to match 2 but was refused the team (password) and
        # stayed a spectator there until registering the password. Its own view
        # carries the base name and the spectator team.
        delta_before = player_info(
            delta, "Delta", before=fired_at.get("delta-password")
        )
        check(
            delta_before is not None
            and player_field(delta_before, "n") == "Delta"
            and player_field(delta_before, "t") == "3",
            f"Delta is a spectator in match 2 before the password: {delta_before!r}",
        )

        # The password invitation reached Delta through the SetTeam gate.
        texts = print_texts(delta)
        invite = [
            text
            for text in texts
            if "password protected" in text and "tffa_password <password>" in text
        ]
        check(
            bool(invite),
            f"Delta got the tffa_password <password> invitation: {invite!r}",
        )
        accepted = [text for text in texts if "Password accepted for match 2" in text]
        check(bool(accepted), f"Delta registered match 2's password: {accepted!r}")
        # A wrong `tffa_password` is called out immediately, and a later team
        # request with it is refused as wrong (not as a missing password).
        wrong_registration = [
            text for text in texts if text.startswith("Wrong password for match 2")
        ]
        check(
            bool(wrong_registration),
            f"Delta was told his tffa_password was wrong: {wrong_registration!r}",
        )
        wrong_join = [
            text for text in texts if text.startswith("Wrong password for this match")
        ]
        check(bool(wrong_join), f"Delta's wrong-password join was refused: {wrong_join!r}")

        # After the move Bravo sees Delta in his own match: no prefix, still a
        # spectator before the unlock and a playing team after it.
        bravo_delta_after = player_info(bravo, "Delta")
        check(
            bravo_delta_after is not None
            and player_field(bravo_delta_after, "n") == "Delta"
            and player_field(bravo_delta_after, "t") in ("1", "2"),
            f"Delta is in match 2 and playing, as seen from Bravo: "
            f"{bravo_delta_after!r}",
        )
        # Charlie's immediate second join was refused by the base 5-second
        # team-switch debounce, so he is still on match 1's red team. (The
        # stock refusal text comes from the server language table and is not
        # stable across gamedata, so assert the outcome, not its wording.)
        charlie_after_retry = player_info(
            alpha, "Charlie", before=fired_at.get("delta-password")
        )
        check(
            charlie_after_retry is not None
            and player_field(charlie_after_retry, "t") == "1",
            f"Charlie's second join did not switch teams: "
            f"{charlie_after_retry!r}",
        )
        alpha_charlie = player_info(alpha, "Charlie")
        check(
            alpha_charlie is not None
            and player_field(alpha_charlie, "n") == "Charlie"
            and player_field(alpha_charlie, "t") == "1",
            f"Charlie is in match 1 and playing, as seen from Alpha: "
            f"{alpha_charlie!r}",
        )

        # Requirement: Foxtrot created a match that Echo then spectated; when
        # Foxtrot left it there was no player in game, so it was deleted and
        # both returned to TFFA 0. Golf stayed in TFFA 0 the whole time, so the
        # two of them are base there (not `(TFFA N)` outsiders).
        golf_foxtrot = player_info(golf, "Foxtrot")
        check(
            golf_foxtrot is not None
            and player_field(golf_foxtrot, "n") == "Foxtrot"
            and player_field(golf_foxtrot, "t") == "3",
            f"Foxtrot is back in TFFA 0 after his empty match closed: "
            f"{golf_foxtrot!r}",
        )
        golf_echo = player_info(golf, "Echo")
        check(
            golf_echo is not None
            and player_field(golf_echo, "n") == "Echo"
            and player_field(golf_echo, "t") == "3",
            f"Echo returned to TFFA 0 with the closed match: {golf_echo!r}",
        )

        print("RESULT:", "PASS" if ok else "FAIL")
        return 0 if ok else 1
    finally:
        server.stop()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--engine", default="/srv/jka/linuxjampded", help="dedicated server binary"
    )
    parser.add_argument("--gamedata", default="/srv/jka/gamedata")
    parser.add_argument("--artifacts", default="/srv/jka/artifacts")
    parser.add_argument("--port", type=int, default=29130)
    parser.add_argument("--duration", type=float, default=24.0)
    args = parser.parse_args()
    sys.exit(
        run(
            port=args.port,
            engine=args.engine,
            gamedata=args.gamedata,
            artifacts=args.artifacts,
            duration=args.duration,
        )
    )


if __name__ == "__main__":
    main()
