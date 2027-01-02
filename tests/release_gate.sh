#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
deny() {
  if "$@" >"$tmp/output" 2>&1; then
    echo "unexpected success: $*" >&2
    exit 1
  fi
}
git init -q --bare "$tmp/server.git"
git init -q -b main "$tmp/work"
cd "$tmp/work"
git config user.name ReleaseTest
git config user.email test@example.invalid
git remote add origin "$tmp/server.git"
mkdir scripts
cp "$root"/scripts/{build_release_package,release_gate}.sh scripts/
git add scripts
git commit -qm baseline
git push -q origin main
base=$(git rev-parse HEAD)
check() { bash scripts/release_gate.sh check "$1"; }
check "$base"
git switch -q -c old
deny check "$base"
git switch -q main
touch dirty
deny check "$base"
git add dirty
deny check "$base"
git commit -qm ahead
head=$(git rev-parse HEAD)
deny check "$head"
git push -q origin main
check "$head"
deny check "$base"
git clone -q -b main "$tmp/server.git" "$tmp/other"
git -C "$tmp/other" -c user.name=test -c user.email=test@example.invalid commit --allow-empty -qm moved
git -C "$tmp/other" push -q origin main
deny check "$head"
git remote set-url origin "$tmp/missing"
deny check "$head"
version() { bash -c 'source scripts/release_gate.sh; release_version "$@"' bash "$@"; }
version 0.2.10 2010 0.2.9 2009
deny version 0.2.2 2011 0.2.10 2010
deny version 0.2.10 2011 0.2.10 2010
deny version 0.2.11 2010 0.2.10 2010
deny version 0.2.11 2008 0.2.10 2010
deny version 0.2.11-test 2011 0.2.10 2010
deny version 0.2.011 2011 0.2.10 2010
deny version 1.0.0 0001 0.2.10 2010
deny bash scripts/build_release_package.sh 0.2.4 "$tmp/new" 2005 stable true
grep -q '测试签名' "$tmp/output"
ruby "$root/tests/release_policy.rb"
echo 'Release gate tests passed'
