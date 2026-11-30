#!/bin/sh
# A12: a TFFA demo stream carries its own match's timer and limits (D-027).
#
# Runs linuxjampded + the Rust proxy with demo recording on and two synthetic
# clients (the A2 protocol client): one creates match 1, the other plays main.
# In-instance rcon sets different timelimit/fraglimit pairs for the two
# matches, then `rcon quit` flushes both demos. The host-side verifier parses
# the gamestate and the `cs` commands and requires each stream to carry its own
# match's values.
#
# Usage:
#   tools/runtime/a12_demo_instance_time.sh
#
# Environment:
#   JAMP_PROXY_SO   host path to the proxy jampgamei386.so
#                   (default <repo>/rust/jampgamei386.so)
#   JAMP_GAMEDATA   host path to the read-only assets
#                   (default <repo>/original/GameData)
#   JAMP_IMAGE      runtime image (default jampgame-investigation:i386-bookworm)
set -eu

HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$HERE/../.." && pwd)
SO=${JAMP_PROXY_SO:-"$ROOT/rust/jampgamei386.so"}
GAMEDATA=${JAMP_GAMEDATA:-"$ROOT/original/GameData"}
IMAGE=${JAMP_IMAGE:-jampgame-investigation:i386-bookworm}

[ -f "$SO" ] || { echo "no proxy .so at $SO — build rust/ first" >&2; exit 1; }

mkdir -p "$ROOT/artifacts"

docker run --rm --name a12-demo-instance-time \
    -v "$SO":/srv/jka/base/jampgamei386.so:ro \
    -v "$GAMEDATA":/srv/jka/gamedata:ro \
    -v "$HERE":/rt:ro \
    -v "$ROOT/artifacts":/srv/jka/artifacts \
    -w /srv/jka \
    "$IMAGE" \
    python3 /rt/a12_demo_instance_time.py "$@"

python3 "$HERE/a12_demo_instance_time.py" --verify \
    "$ROOT/artifacts/a12demos"
