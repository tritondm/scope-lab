#!/usr/bin/env bash
# Baut scope-lab und installiert es für den aktuellen Benutzer nach ~/.local,
# damit es im App-Launcher (Super + Space) erscheint.
set -euo pipefail
cd "$(dirname "$0")"
prefix="${PREFIX:-$HOME/.local}"

cargo build --release
install -Dm755 target/release/scope-lab "$prefix/bin/scope-lab"
install -Dm644 share/scope-lab.desktop "$prefix/share/applications/scope-lab.desktop"
install -Dm644 share/scope-lab.svg "$prefix/share/icons/hicolor/scalable/apps/scope-lab.svg"
update-desktop-database "$prefix/share/applications" 2>/dev/null || true
echo "Installiert nach $prefix. Starten: scope-lab (oder im Launcher: Scope Lab)"
