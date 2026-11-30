#!/usr/bin/env python3
"""A12: a TFFA demo stream carries its match's own timer and limits.

Runs linuxjampded + the Rust proxy with `proxy_sv_enableDemoRecord 1` and two
synthetic clients (the A2 protocol client): `Alpha` creates match 1 and joins
its red team, `Bravo` joins main's red team. In-instance `rcon timelimit` /
`rcon fraglimit` then set a different pair for each match; a final `rcon quit`
runs `GAME_SHUTDOWN`, which flushes and terminates both demo files.

The verifier parses the gamestate and the reliable `cs` commands of the two
files and requires each `tffa<N>` stream to carry its **own** match's values
(main `13/31`, created match `7/42`), not the map's `0/0` and not the other
match's, plus a non-zero `CS_LEVEL_START_TIME` and `CS_INTERMISSION 0`.

Usage:
    tools/runtime/a12_demo_instance_time.sh

Exit code 0 = PASS. The server log and demo files land in `artifacts/`.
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
import a6_tffa_spectate_join as a6  # noqa: E402

DEMO_SUBDIR = "a12demos"
CS_SERVERINFO = 0
CS_LEVEL_START_TIME = 21
CS_INTERMISSION = 22


class DemoServer:
    """The A6 TFFA launcher plus the demo cvars and an rcon password."""

    def __init__(self, engine, port, gamedata, log_path, demo_dir):
        self.log_path = log_path
        self.log_file = open(log_path, "wb")
        cmd = [
            "stdbuf", "-oL", "-eL", engine,
            "+set", "dedicated", "1",
            "+set", "net_port", str(port),
            "+set", "fs_cdpath", gamedata,
            "+set", "sv_pure", "0",
            "+set", "sv_maxclients", "8",
            "+set", "sv_fps", "20",
            "+set", "g_gametype", "6",
            "+set", "bot_enable", "0",
            "+set", "bot_minplayers", "0",
            "+set", "timelimit", "0",
            "+set", "fraglimit", "0",
            "+set", "rconpassword", "test",
            "+set", "proxy_sv_enable", "1",
            "+set", "proxy_parallel_tffas_enable", "1",
            "+set", "proxy_sv_enableDemoRecord", "1",
            "+set", "proxy_sv_demoDir", demo_dir,
            "+set", "net_forcenonlocal", "1",
            "+map", "mp/ctf1",
        ]
        self.proc = subprocess.Popen(
            cmd, stdout=self.log_file, stderr=subprocess.STDOUT,
            cwd=os.path.dirname(engine),
        )

    def wait_ready(self, port, timeout=60.0):
        return a2.ServerRun.wait_ready(self, port, timeout)

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        self.log_file.close()


def run(*, port, engine, gamedata, artifacts, duration):
    demos = os.path.join(artifacts, DEMO_SUBDIR)
    os.makedirs(demos, exist_ok=True)
    for name in os.listdir(demos):
        if name.endswith(".dm_26"):
            os.unlink(os.path.join(demos, name))
    log_path = os.path.join(artifacts, "a12_demo_instance_time_server.log")
    demo_dir = demos
    if artifacts == "/srv/jka/artifacts":
        demo_dir = "/srv/jka/artifacts/" + DEMO_SUBDIR
    server = DemoServer(engine, port, gamedata, log_path, demo_dir)
    try:
        if not server.wait_ready(port):
            raise RuntimeError(f"server did not become ready (see {log_path})")
        rng = random.Random(7)
        clients = {}
        for name in ("Alpha", "Bravo"):
            link = a2.Link(("127.0.0.1", port), rng=rng)
            client = a6.TestClient(
                name, link, tn=0, fps=60, maxpackets=30, snaps=20, lan=False
            )
            client.start_connect(time.monotonic() * 1000.0)
            clients[name] = client
        alpha, bravo = clients["Alpha"], clients["Bravo"]

        def rcon(client, command):
            client.link.sock.send(
                b"\xff\xff\xff\xffrcon test " + command.encode("latin-1")
            )

        # Match 1 gets 7/42, main gets 13/31. The streams start at the team
        # joins, before the limits change, so the new values must arrive as
        # per-tick `cs` commands.
        steps = [
            (3.0, "create", lambda now: alpha.send_command("tffa_create", now)),
            (4.0, "alpha-red", lambda now: alpha.send_command("team red", now)),
            (4.5, "bravo-red", lambda now: bravo.send_command("team red", now)),
            (8.0, "alpha-time", lambda now: rcon(alpha, "timelimit 7")),
            (8.5, "alpha-frag", lambda now: rcon(alpha, "fraglimit 42")),
            (9.0, "bravo-time", lambda now: rcon(bravo, "timelimit 13")),
            (9.5, "bravo-frag", lambda now: rcon(bravo, "fraglimit 31")),
            (12.0, "quit", lambda now: rcon(bravo, "quit")),
        ]
        period = 1000.0 / 60.0
        next_frame = {id(c): time.monotonic() * 1000.0 for c in clients.values()}
        start = time.monotonic()
        done = set()
        while time.monotonic() - start < duration:
            now = time.monotonic() * 1000.0
            elapsed = time.monotonic() - start
            for at, key, action in steps:
                if key not in done and elapsed > at:
                    action(now)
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
        print("files:", sorted(os.listdir(demos)))
        return 0
    finally:
        server.stop()


def info_pairs(info):
    parts = info.split("\\")
    if parts and parts[0] == "":
        parts = parts[1:]
    return {parts[i]: parts[i + 1] for i in range(0, len(parts) - 1, 2)}


def demo_frames(path):
    here = os.path.dirname(os.path.abspath(__file__))
    root = os.path.dirname(os.path.dirname(here))
    tools = os.path.dirname(here)
    if tools not in sys.path:
        sys.path.insert(0, tools)
    import demo_inspect as di

    engine = os.path.join(root, "original", "jalinuxded_1.011", "linuxjampded")
    server = di.Binary(engine)
    fields = {
        name: server.netfields(addr, count)
        for name, (addr, count) in di.SERVER_TABLES.items()
    }
    di.reset_huffman()
    frames = di.Frames(path)
    first = di.parse_first_frame(frames.frames[0][2], fields)
    commands = []
    di.reset_huffman()
    for _off, _seq, payload in frames.frames:
        di.consume_message(payload, fields, keep=False, commands=commands)
    return di, first, commands


def verify(demos_dir):
    ok = True

    def check(condition, message):
        nonlocal ok
        print(("PASS: " if condition else "FAIL: ") + message)
        ok = ok and condition

    files = sorted(
        os.path.join(demos_dir, name)
        for name in os.listdir(demos_dir)
        if name.endswith(".dm_26")
    )
    by_stream = {}
    for path in files:
        for tag in ("tffa1", "tffa2"):
            if "_{}_".format(tag) in os.path.basename(path):
                by_stream[tag] = path
    check(set(by_stream) == {"tffa1", "tffa2"}, f"two streams recorded: {sorted(by_stream)}")
    if set(by_stream) != {"tffa1", "tffa2"}:
        return 1

    expected = {"tffa1": (13, 31), "tffa2": (7, 42)}
    for tag, path in by_stream.items():
        di, first, commands = demo_frames(path)
        time_limit, frag_limit = expected[tag]
        values = []
        for _seq, text in commands:
            if not text.startswith("cs {} ".format(CS_SERVERINFO)):
                continue
            args = a6.tokenize(text)
            if len(args) >= 3:
                values.append(info_pairs(args[2]))
        check(
            bool(values)
            and values[-1].get("timelimit") == str(time_limit)
            and values[-1].get("fraglimit") == str(frag_limit),
            f"{tag}: stream carries its match limits {time_limit}/{frag_limit} "
            f"(last CS_SERVERINFO: {values[-1] if values else None})",
        )
        other = 7 if tag == "tffa1" else 13
        check(
            all(v.get("timelimit") != str(other) for v in values),
            f"{tag}: stream never adopts the other match's timelimit",
        )
        start = first["configstrings"].get(CS_LEVEL_START_TIME)
        check(
            start is not None and start.isdigit() and int(start) > 0,
            f"{tag}: gamestate CS_LEVEL_START_TIME is the match clock ({start!r})",
        )
        check(
            first["configstrings"].get(CS_INTERMISSION) == "0",
            f"{tag}: gamestate CS_INTERMISSION is 0 while playing",
        )
        check(
            "timelimit" in first["configstrings"].get(CS_SERVERINFO, ""),
            f"{tag}: gamestate carries a CS_SERVERINFO",
        )

    print("RESULT:", "PASS" if ok else "FAIL")
    return 0 if ok else 1


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--verify", default=None, help="verify demos in this directory")
    ap.add_argument("--engine", default="/srv/jka/linuxjampded")
    ap.add_argument("--gamedata", default="/srv/jka/gamedata")
    ap.add_argument("--artifacts", default="/srv/jka/artifacts")
    ap.add_argument("--port", type=int, default=29140)
    ap.add_argument("--duration", type=float, default=14.0)
    args = ap.parse_args()
    if args.verify is not None:
        return verify(args.verify)
    return run(
        port=args.port,
        engine=args.engine,
        gamedata=args.gamedata,
        artifacts=args.artifacts,
        duration=args.duration,
    )


if __name__ == "__main__":
    sys.exit(main())
