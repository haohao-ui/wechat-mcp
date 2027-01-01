#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=target/copilot-ui
mkdir -p "$out"
swiftc -target "$(uname -m)-apple-macos12" -D COPILOT_UI_TEST native/copilot/main.swift -o "$out/verify"
WBOT_LOGIN_KEY="ui-test-$(uuidgen)" "$out/verify" "$out"
