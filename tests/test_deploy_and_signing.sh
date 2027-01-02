#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

echo "=== Running Task 5 deploy & signing tests ==="

# 1. 检查 setup_signing.sh 是否存在且语法正确
if [ ! -f "scripts/setup_signing.sh" ]; then
  echo "FAIL: scripts/setup_signing.sh does not exist" >&2
  exit 1
fi
bash -n scripts/setup_signing.sh

# 2. setup_signing.sh 参数校验
set +e
./scripts/setup_signing.sh >/dev/null 2>&1
CODE=$?
set -e
if [ $CODE -ne 2 ]; then
  echo "FAIL: scripts/setup_signing.sh without arguments should exit 2, got $CODE" >&2
  exit 1
fi

# 3. 检查 setup_signing.sh 内容是否包含关键配置
grep -q 'WeChat CS Local Signing' scripts/setup_signing.sh || {
  echo "FAIL: scripts/setup_signing.sh must use certificate name 'WeChat CS Local Signing'" >&2
  exit 1
}
grep -q 'codeSigning' scripts/setup_signing.sh || {
  echo "FAIL: scripts/setup_signing.sh must configure codeSigning key usage" >&2
  exit 1
}
grep -q 'security find-identity' scripts/setup_signing.sh || {
  echo "FAIL: scripts/setup_signing.sh must check if certificate already exists (idempotency)" >&2
  exit 1
}
grep -q 'security import' scripts/setup_signing.sh || {
  echo "FAIL: scripts/setup_signing.sh must import certificate to keychain" >&2
  exit 1
}

# 4. deploy_host.sh dry-run 检查
bash -n scripts/deploy_host.sh

# 检查 --bot 已被删除
set +e
./scripts/deploy_host.sh test-host --bot >/dev/null 2>&1
BOT_CODE=$?
set -e
if [ $BOT_CODE -ne 2 ]; then
  echo "FAIL: deploy_host.sh with --bot should be rejected with exit 2, got $BOT_CODE" >&2
  exit 1
fi

# 检查 dry-run 输出
DRY_RUN_OUTPUT=$(./scripts/deploy_host.sh fake-host)

# 必须不含 --sign - (不能退回临时签名)
if echo "$DRY_RUN_OUTPUT" | grep -q -- '--sign -'; then
  echo "FAIL: deploy_host.sh must NOT use ad-hoc signing '--sign -'" >&2
  exit 1
fi

# 必须包含对 WeChat CS Local Signing 的检查
if ! echo "$DRY_RUN_OUTPUT" | grep -q 'WeChat CS Local Signing'; then
  echo "FAIL: deploy_host.sh dry-run must reference 'WeChat CS Local Signing'" >&2
  exit 1
fi

# 必须在部署时写入 ~/.wechat-rpa/VERSION
if ! echo "$DRY_RUN_OUTPUT" | grep -q 'VERSION'; then
  echo "FAIL: deploy_host.sh dry-run must write to VERSION file" >&2
  exit 1
fi

# 必须对每个二进制产物进行代码签名
if ! echo "$DRY_RUN_OUTPUT" | grep -q 'sign_file.*wechat_bot_worker'; then
  echo "FAIL: deploy_host.sh must sign wechat_bot_worker" >&2
  exit 1
fi

if ! echo "$DRY_RUN_OUTPUT" | grep -q 'sign_file.*wechat_click'; then
  echo "FAIL: deploy_host.sh must sign wechat_click" >&2
  exit 1
fi

if ! echo "$DRY_RUN_OUTPUT" | grep -q 'sign_file.*wechat-mcp'; then
  echo "FAIL: deploy_host.sh must sign wechat-mcp" >&2
  exit 1
fi

if ! grep -Fq 'sign_file "$HOME/Applications/Wbot.app"' <<<"$DRY_RUN_OUTPUT"; then
  echo "FAIL: deploy_host.sh must sign Wbot.app" >&2
  exit 1
fi

check_line=$(grep -n 'control config-check' <<<"$DRY_RUN_OUTPUT" | head -1 | cut -d: -f1)
switch_line=$(grep -n 'mv .*stage-.*wechat-mcp' <<<"$DRY_RUN_OUTPUT" | head -1 | cut -d: -f1)
test "$check_line" -lt "$switch_line"
echo "=== Task 5 deploy & signing tests passed! ==="

# Isolated repo and fake SSH: an invalid source must fail before contacting the Mac.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/scripts" "$tmp/bin"
cp scripts/{release_gate,deploy_host}.sh "$tmp/scripts/"
printf '%s\n' '#!/bin/sh' 'touch "$CONTACT_MARKER"; exit 99' > "$tmp/bin/ssh"
chmod +x "$tmp/bin/ssh"
export CONTACT_MARKER="$tmp/contacted"
export PATH="$tmp/bin:$PATH"
cd "$tmp"
git init -q -b main
git add scripts
git -c user.name=Test -c user.email=test@example.com commit -qm initial
expect_blocked() {
  if ./scripts/deploy_host.sh fake-host --app --yes >.git/check.log 2>&1; then exit 1; fi
  grep -q '拒绝部署' .git/check.log
  test ! -f "$CONTACT_MARKER"
  rm .git/check.log
}
git init -q --bare .git/origin.git
git remote add origin "$PWD/.git/origin.git"
git push -q origin main
git switch -qc old

expect_blocked
git switch -q main
touch untracked
expect_blocked
rm untracked
mkdir .git/wbot-host-deploy.lock
expect_blocked
rmdir .git/wbot-host-deploy.lock
grep -Fq 'CARGO_TARGET_DIR="$TARGET_DIR"' scripts/deploy_host.sh
grep -Fq -- '--build-revision' scripts/deploy_host.sh
check_rev=$(grep -n -- '--build-revision' <<<"$DRY_RUN_OUTPUT" | head -1 | cut -d: -f1)
test "$check_rev" -lt "$switch_line"
# No build toolchain in the fixture. A clean main must reach the functional gate before SSH.
printf '%s\n' '#!/bin/sh' 'echo functional_gate; exit 9' > "$tmp/bin/cargo"
chmod +x "$tmp/bin/cargo"
./scripts/deploy_host.sh fake-host --app --yes >.git/check.log 2>&1 && exit 1
grep -q functional_gate .git/check.log
test ! -f "$CONTACT_MARKER"
echo "Deploy source checks passed"
