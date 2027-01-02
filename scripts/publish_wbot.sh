#!/usr/bin/env bash
# Intel Mac local feed. No version reset or trust-store changes.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/release_gate.sh
source scripts/release_gate.sh
[[ $# == 4 && ($4 == --check || $4 == --publish) ]] || release_error "用法: $0 SSH_HOST VERSION SEQUENCE --check|--publish"
host=$1
version=$2
sequence=$3
[[ $host =~ ^[a-zA-Z0-9_][a-zA-Z0-9_.@-]*$ ]] || release_error "主机无效"
release_version "$version" "$sequence" 0.2.3 2004
rev=$(git rev-parse HEAD)
release_source "$rev"
remote=(ssh -o BatchMode=yes -o StrictHostKeyChecking=yes "$host")
host_step() {
  "${remote[@]}" ruby - "$1" "$rev" "$version" "$sequence" < scripts/release_host.rb
}
host_step check
[[ $4 == --publish ]] || exit 0
[[ ${WBOT_SIGNING_KEY:-} == /* && -f $WBOT_SIGNING_KEY && -n ${WBOT_KEY_ID:-} ]] || release_error "需指定已授权的离线签名密钥及标识"
out="dist/releases/$version-$sequence"
TARGET_ARCH=x86_64 WBOT_INTEL_HOST="$host" bash scripts/build_release_package.sh "$version" "$out" "$sequence" stable false
release_lock
trap 'rmdir "$WBOT_LOCK"' EXIT
release_source "$rev"
ruby scripts/verify_release.rb "$out" "$rev" "$version" "$sequence" stable x86_64
# Bind the remote check to this exact envelope. Never accept a key bundled with the candidate.
digest=$(shasum -a 256 "$out/envelope.json" | cut -d' ' -f1)
stage=".wechat-rpa/pending-$rev-$sequence"
COPYFILE_DISABLE=1 tar czf - -C "$out" envelope.json "wechat-mcp-$version-macos-x86_64.tar.gz" |
  "${remote[@]}" "set -eu; umask 077; mkdir '$stage'; tar xzf - -C '$stage'"
release_source "$rev"
"${remote[@]}" ruby - publish "$rev" "$version" "$sequence" "$digest" < scripts/release_host.rb | tee "$out/acceptance.log"
