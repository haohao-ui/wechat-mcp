#!/bin/bash
# Offline checks for native session targeting, without launching the desktop worker.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp="$(mktemp -d "${TMPDIR:-/tmp}/wbot-session-check.XXXXXXXX")"
trap 'rm -f "$tmp/Worker.swift" "$tmp/check"; rmdir "$tmp"' EXIT
sed '/^@main/,$d' native/bot/Worker.swift > "$tmp/Worker.swift"
sources=()
for file in native/bot/*.swift; do
    if [[ "$file" != native/bot/Worker.swift ]]; then sources+=("$file"); fi
done
swiftc -target "$(uname -m)-apple-macos12" -parse-as-library -D BOT_WORKER \
    native/wechat_bubbles.swift native/common/*.swift native/eyes/*.swift native/action/*.swift \
    "${sources[@]}" "$tmp/Worker.swift" tests/session_row_precision.swift -o "$tmp/check"
"$tmp/check"
