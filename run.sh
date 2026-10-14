#!/usr/bin/env bash
set -e
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$DIR"

# Launch FunSync Player inside the Nix environment with all OpenGL, MPV, and Wayland/X11 libraries
exec nix-shell --run "./target/release/funsync-player-rs"
