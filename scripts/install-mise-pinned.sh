#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# SPDX-FileCopyrightText: 2026 Jonathan D.A. Jewell (hyperpolymath) <j.d.a.jewell@open.ac.uk>
#
# install-mise-pinned.sh — install tools at exactly the version, URL and
# sha256 that mise.lock records, without mise itself.
#
# CI jobs that need one or two of the repository's tools (the drift gate needs
# just and yq) read the pin from mise.lock instead of restating it, so a
# `just toolchain-refresh` moves them too and no workflow can quietly disagree
# with the lockfile. Nothing is installed unless its archive matches the
# recorded checksum: a missing entry, a missing checksum, a failed download or
# a mismatch exits non-zero and installs nothing for that tool.
#
# Usage: install-mise-pinned.sh DEST-DIR TOOL...
#   DEST-DIR  where the binaries are written (created if absent); put it on PATH
#   TOOL      a [[tools.TOOL]] entry of mise.lock with a direct binary or a
#             .tar.gz / .tar.xz release holding a binary named TOOL
# Env: MISE_LOCK (default: mise.lock beside this script's parent directory),
#      MISE_PLATFORM (default linux-x64; the only platform this was tested on).
# Exit: 0 every tool installed and verified; 1 a tool failed; 2 usage.
set -euo pipefail

[ "$#" -ge 2 ] || { echo "usage: install-mise-pinned.sh DEST-DIR TOOL..." >&2; exit 2; }
DEST="$1"; shift
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCK="${MISE_LOCK:-$HERE/../mise.lock}"
PLATFORM="${MISE_PLATFORM:-linux-x64}"
[ -f "$LOCK" ] || { echo "install-mise-pinned: no lockfile at $LOCK" >&2; exit 2; }
for t in curl sha256sum tar awk; do
    command -v "$t" >/dev/null 2>&1 || { echo "install-mise-pinned: $t is required" >&2; exit 2; }
done
mkdir -p "$DEST"

# field TOOL KEY — KEY's value in the [tools.TOOL."platforms.PLATFORM"] table.
field() {
    awk -v hdr="[tools.$1.\"platforms.$PLATFORM\"]" -v key="$2" '
        $0 == hdr { inside = 1; next }
        /^\[/ { inside = 0 }
        inside && $1 == key && $2 == "=" { v = $3; gsub(/"/, "", v); print v; exit }
    ' "$LOCK"
}
version() {
    awk -v hdr="[[tools.$1]]" '
        $0 == hdr { inside = 1; next }
        /^\[/ { inside = 0 }
        inside && $1 == "version" { v = $3; gsub(/"/, "", v); print v; exit }
    ' "$LOCK"
}

rc=0
for tool in "$@"; do
    url="$(field "$tool" url)"; sum="$(field "$tool" checksum)"; ver="$(version "$tool")"
    if [ -z "$url" ] || [[ ! "$sum" =~ ^sha256:[0-9a-f]{64}$ ]]; then
        echo "install-mise-pinned: FAIL $tool: mise.lock has no $PLATFORM url and sha256 checksum" >&2
        rc=1; continue
    fi
    work="$(mktemp -d)"
    if ! curl --proto '=https' --proto-redir '=https' --fail --silent --show-error --location \
            --connect-timeout 20 --max-time 300 --retry 3 -o "$work/dl" "$url"; then
        echo "install-mise-pinned: FAIL $tool: download of $url failed" >&2
        rm -rf "$work"; rc=1; continue
    fi
    if ! echo "${sum#sha256:}  $work/dl" | sha256sum --check --strict --status; then
        echo "install-mise-pinned: FAIL $tool: $url does not match mise.lock's $sum" >&2
        rm -rf "$work"; rc=1; continue
    fi
    case "$url" in
        *.tar.gz | *.tgz) tar -xzf "$work/dl" -C "$work" ;;
        *.tar.xz) tar -xJf "$work/dl" -C "$work" ;;
        *) mv "$work/dl" "$work/$tool" ;;
    esac
    bin="$(find "$work" -type f -name "$tool" | head -n 1)"
    if [ -z "$bin" ]; then
        echo "install-mise-pinned: FAIL $tool: the verified archive holds no file named $tool" >&2
        rm -rf "$work"; rc=1; continue
    fi
    install -m 0755 "$bin" "$DEST/$tool"
    rm -rf "$work"
    echo "install-mise-pinned: $tool $ver verified against mise.lock and installed to $DEST/$tool"
done
exit "$rc"
