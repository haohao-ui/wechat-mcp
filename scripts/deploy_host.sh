#!/usr/bin/env bash
# Deploy to the dedicated WeChat Mac.
# Usage: scripts/deploy_host.sh <ssh-host> [--app] [--worker] [--mcp] [--yes]
#   No part flags = all parts. Without --yes nothing runs: every step is only printed (dry-run).
#   --app     build Wbot.app on the target, sign with WeChat CS Local Signing, install LaunchAgent, retire old app
#   --worker  build wechat_bot_worker and wechat_click on the target and sign with WeChat CS Local Signing
#   --mcp     cross-build wechat-mcp here (x86_64, macOS 12), copy it, and sign with WeChat CS Local Signing
# Every replaced file is backed up as <name>.before-<timestamp>. Processes are never killed:
# helpers start per connection and pick up the new binaries on the next connect; the app restarts via launchctl.
set -euo pipefail
cd "$(dirname "$0")/.."

usage() { echo "Usage: $0 <ssh-host> [--app] [--worker] [--mcp] [--yes]" >&2; exit 2; }
[ $# -ge 1 ] || usage
HOST=$1; shift
APP=0; WORKER=0; MCP=0; YES=0
for arg in "$@"; do
  case "$arg" in
    --app) APP=1 ;; --worker) WORKER=1 ;; --mcp) MCP=1 ;; --yes) YES=1 ;;
    *) usage ;;
  esac
done
if [ $((APP+WORKER+MCP)) -eq 0 ]; then APP=1; WORKER=1; MCP=1; fi
case "$HOST" in -*|*" "*) usage ;; esac
# Validate before even the first SSH call. Dry runs remain available on any branch.
if [ "$YES" -eq 1 ]; then
  if [ "$(git branch --show-current)" != main ]; then
    echo "拒绝部署：请从 main 工作树运行。可用 git worktree list 查看路径。" >&2
    exit 1
  fi
  changes=$(git status --porcelain --untracked-files=normal)
  if [ -n "$changes" ]; then
    echo "拒绝部署：main 有未提交文件，请先核对并提交。" >&2
    exit 1
  fi
  if git show-ref --verify --quiet refs/remotes/origin/main && ! git merge-base --is-ancestor origin/main HEAD; then
    echo "拒绝部署：本地 main 尚未包含已获取的 origin/main。" >&2
    exit 1
  fi
fi
TS=$(date +%s)
GIT_REV=$(git rev-parse --short HEAD 2>/dev/null || echo "unknown")
# One release per repository, including invocations from linked worktrees.
if [ "$YES" -eq 1 ]; then
  deploy_lock="$(git rev-parse --git-common-dir)/wbot-host-deploy.lock"
  if ! mkdir "$deploy_lock" 2>/dev/null; then
    echo "拒绝部署：已有部署任务，或上次异常退出留下锁 ${deploy_lock}。请先核实部署进程。" >&2
    exit 1
  fi
  trap 'rmdir "$deploy_lock"' EXIT
fi
verify_source() {
  [ "$YES" -eq 1 ] || return 0
  if [ "$(git rev-parse --short HEAD)" != "$GIT_REV" ] || [ "$(git branch --show-current)" != main ] || [ -n "$(git status --porcelain)" ]; then
    echo "拒绝部署：构建期间 main 或文件已变化。" >&2
    exit 1
  fi
}
VERSION_DATE=$(date +%Y%m%d%H%M%S)
APP_VERSION="${GIT_REV}-${VERSION_DATE}"
CERT_NAME="WeChat CS Local Signing"
# Remote helper: unlocks the dedicated signing keychain (created by scripts/setup_signing.sh) and signs by the
# certificate's SHA-1, so every build carries the same designated requirement and TCC grants survive upgrades.
SIGN_FN='SIGN_KC="$HOME/.wechat-rpa/signing/wechat-cs-signing.keychain-db"; SIGN_PASS="$HOME/.wechat-rpa/signing/keychain.pass"; sign_file() { security unlock-keychain -p "$(cat "$SIGN_PASS")" "$SIGN_KC"; local id; id=$(security find-identity -p codesigning "$SIGN_KC" | grep "\"$CERT_NAME\"" | grep -oE "[0-9A-F]{40}" | head -1); [ -n "$id" ] || { echo "ERROR: signing identity $CERT_NAME missing; run scripts/setup_signing.sh" >&2; exit 1; }; codesign --force --sign "$id" --keychain "$SIGN_KC" "$@"; };'
# Manual deploys replace files that a signed update installed. Archive the old
# update baseline so the core startup guard does not compare the new files
# against the previous release layout; the next in-app update re-baselines.
RESET_BASELINE_FN='reset_update_baseline() { local state archive f; state="$HOME/Library/Application Support/WeChatRPABot/state"; [ -d "$state" ] || state="$HOME/.wechat-rpa/state"; if [ -d "$state" ]; then archive="$state/manual-deploy-$TS"; for f in current_release.json current_deploy_layout.json install-journal.json update-journal.json update-progress.json highest_accepted_sequence core.maintenance core.maintenance.json; do if [ -e "$state/$f" ]; then mkdir -p "$archive"; mv "$state/$f" "$archive/$f"; fi; done; fi; };'

# remote <description> <script>: the script runs in the remote login shell (remote $HOME, remote $UID).
remote() {
  echo "--- $1"
  if [ $YES -eq 1 ]; then ssh -o BatchMode=yes -o LogLevel=ERROR "$HOST" "bash -s" <<<"set -euo pipefail; TS=$TS; APP_VERSION='$APP_VERSION'; CERT_NAME='$CERT_NAME'; $SIGN_FN $RESET_BASELINE_FN $2"
  else printf '[dry-run] ssh %s <<EOF\n%s\nEOF\n' "$HOST" "$2"; fi
}
# local_step <description> <command...>
local_step() {
  echo "--- $1"
  if [ $YES -eq 1 ]; then "${@:2}"; else echo "[dry-run] ${*:2}"; fi
}

echo "=== deploy to $HOST ($([ $YES -eq 1 ] && echo live || echo dry-run)) app=$APP worker=$WORKER mcp=$MCP version=$APP_VERSION ==="

# 校验目标机上的固定代码签名证书。找不到签名证书时报错停止，不能退回临时签名。
remote "verify code signing certificate '$CERT_NAME'" "
  [ -f \"\$SIGN_KC\" ] && [ -f \"\$SIGN_PASS\" ] || {
    echo \"ERROR: signing keychain missing. Run scripts/setup_signing.sh first.\" >&2
    exit 1
  }
  security unlock-keychain -p \"\$(cat \"\$SIGN_PASS\")\" \"\$SIGN_KC\"
  security find-identity -p codesigning \"\$SIGN_KC\" | grep -q \"$CERT_NAME\" || {
    echo \"ERROR: Code signing identity '$CERT_NAME' not found. Run scripts/setup_signing.sh first.\" >&2
    exit 1
  }
"

if [ $APP -eq 1 ] || [ $WORKER -eq 1 ]; then
  # A fresh source tree on the target; the calibrated layout maps in ~/.wechat-rpa/layout are never touched.
  SRC_TAR=$(mktemp -t wechat-src)
  local_step "pack native sources" git archive --format=tar.gz -o "$SRC_TAR" "$GIT_REV" -- native/bootstrap native/overlay native/common native/eyes native/action native/bot native/click native/interaction native/copilot native/wechat_bubbles.swift native/wechat_ocr.swift native/macos skills
  echo "--- upload sources"
  if [ $YES -eq 1 ]; then
    ssh -o BatchMode=yes -o LogLevel=ERROR "$HOST" 'rm -rf "$HOME/.wechat-rpa/src.new" && mkdir -p "$HOME/.wechat-rpa/src.new" && tar xzf - -C "$HOME/.wechat-rpa/src.new"' < "$SRC_TAR"
    rm -f "$SRC_TAR"
  else echo "[dry-run] ssh $HOST 'tar xzf - -C ~/.wechat-rpa/src.new' < $SRC_TAR"; rm -f "$SRC_TAR"; fi
  remote "swap source tree" '
    cd "$HOME/.wechat-rpa"
    [ -d src ] && mv src "src.before-$TS"
    mv src.new src'
fi

if [ $WORKER -eq 1 ]; then
  remote "build and install wechat_bot_worker + wechat_click" '
    cd "$HOME/.wechat-rpa/src"
    swiftc -O -target x86_64-apple-macos12 -parse-as-library -D BOT_WORKER native/wechat_bubbles.swift native/common/*.swift native/eyes/*.swift native/action/*.swift native/bot/*.swift -o /tmp/wechat_bot_worker.$TS
    swiftc -O -target x86_64-apple-macos12 native/click/*.swift native/common/*.swift native/action/*.swift -o /tmp/wechat_click.$TS
    swiftc -O -target x86_64-apple-macos12 native/interaction/*.swift native/common/Geometry.swift native/action/*.swift -o /tmp/desktop_helper.$TS
    swiftc -O -target x86_64-apple-macos12 native/overlay/main.swift -o /tmp/wechat_overlay.$TS
    /tmp/wechat_overlay.$TS --self-test
    swiftc -O -target x86_64-apple-macos12 native/wechat_ocr.swift -o /tmp/wechat_ocr.$TS
    swiftc -O -target x86_64-apple-macos12 -parse-as-library native/macos/*.swift -o /tmp/wechat_runtime.$TS
    /tmp/wechat_runtime.$TS --self-test
    swiftc -O -target x86_64-apple-macos12 native/copilot/main.swift -o /tmp/wechat_copilot.$TS
    for name in wechat_bot_worker wechat_click desktop_helper wechat_overlay wechat_ocr wechat_runtime wechat_copilot; do
      dst="$HOME/.wechat-rpa/bin/$name"
      mkdir -p "$HOME/.wechat-rpa/bin"
      [ -f "$dst" ] && cp -p "$dst" "$dst.before-$TS"
      install -m 0755 "/tmp/$name.$TS" "$dst"; rm -f "/tmp/$name.$TS"
    done
    sign_file "$HOME/.wechat-rpa/bin/wechat_bot_worker"
    sign_file "$HOME/.wechat-rpa/bin/wechat_click"
    sign_file "$HOME/.wechat-rpa/bin/desktop_helper"
    sign_file "$HOME/.wechat-rpa/bin/wechat_overlay"
    sign_file "$HOME/.wechat-rpa/bin/wechat_ocr"
    sign_file "$HOME/.wechat-rpa/bin/wechat_runtime"
    sign_file "$HOME/.wechat-rpa/bin/wechat_copilot"
    reset_update_baseline
    echo "worker and click installed and signed with $CERT_NAME; a running worker keeps its old binary until its connection ends"'
fi

if [ $WORKER -eq 1 ] && [ $APP -eq 0 ]; then
  # The copilot panel and worker stay on their old binaries until the host (and
  # its core child) restarts; restart through launchd so the new signed bodies load.
  remote "restart the host to load the new worker and copilot" '
    if launchctl print "gui/$UID/local.wechat-mcp.host" >/dev/null 2>&1; then
      launchctl kickstart -k "gui/$UID/local.wechat-mcp.host"
      for i in $(seq 1 40); do
        pid=$(pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" | head -1 || true)
        if [ -n "$pid" ] && sleep 2 && pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" >/dev/null; then
          echo "host restarted: pid $pid"; exit 0
        fi
        sleep 1
      done
      echo "host did not come back after restart; check ~/.wechat-rpa/logs/host.log" >&2; exit 1
    else
      echo "host LaunchAgent not loaded; skipping restart"
    fi'
fi

if [ $MCP -eq 1 ]; then
  verify_source
  # Never use a shared Cargo output from another branch, even when its mtime is newer.
  TARGET_DIR="$HOME/Library/Caches/Wbot/host-release"
  local_step "cross-build wechat-mcp for x86_64 macOS 12" env WBOT_RELEASE_COMMIT="$GIT_REV" CARGO_TARGET_DIR="$TARGET_DIR" MACOSX_DEPLOYMENT_TARGET=12.0 cargo build --release --locked --target x86_64-apple-darwin --bin wechat-mcp --bin wechat-updater
  verify_source
  MCP_BIN="$TARGET_DIR/x86_64-apple-darwin/release/wechat-mcp"
  UPDATER_BIN="$TARGET_DIR/x86_64-apple-darwin/release/wechat-updater"
  if [ $YES -eq 1 ] && { [ ! -x "$MCP_BIN" ] || [ ! -x "$UPDATER_BIN" ]; }; then
    echo "ERROR: cross-built binaries missing: $MCP_BIN / $UPDATER_BIN" >&2
    exit 1
  fi
  remote "back up wechat-mcp" '
    dst="$HOME/.wechat-rpa/bin/wechat-mcp"; [ -f "$dst" ] && cp -p "$dst" "$dst.before-$TS"; true'
  echo "--- upload wechat-mcp ($MCP_BIN)"
  if [ $YES -eq 1 ]; then
    ssh -o BatchMode=yes -o LogLevel=ERROR "$HOST" "stage=\$HOME/.wechat-rpa/bin/stage-$TS;"' mkdir -m 700 -p "$stage" && cat > "$stage/wechat-mcp" && chmod 0755 "$stage/wechat-mcp"' < "$MCP_BIN"
  else echo "[dry-run] ssh $HOST 'cat > ~/.wechat-rpa/bin/wechat-mcp' < $MCP_BIN"; fi
  remote "sign and validate wechat-mcp before switching" '
    sign_file "$HOME/.wechat-rpa/bin/stage-$TS/wechat-mcp"
    built=$("$HOME/.wechat-rpa/bin/stage-$TS/wechat-mcp" --build-revision)
    if [ "$built" != "${APP_VERSION%%-*}" ]; then
      echo "拒绝部署：核心提交与本次发布不一致。" >&2
      exit 1
    fi
    cfg="$HOME/.WeChatRPABot/config.json"
    if [ -f "$cfg" ]; then
      "$HOME/.wechat-rpa/bin/stage-$TS/wechat-mcp" control config-check --config "$cfg" >/dev/null || {
        echo "配置不兼容，已保留正在使用的核心。" >&2
        exit 1
      }
    fi
    mv "$HOME/.wechat-rpa/bin/stage-$TS/wechat-mcp" "$HOME/.wechat-rpa/bin/wechat-mcp"
    rmdir "$HOME/.wechat-rpa/bin/stage-$TS"'
  # 应用更新页的回滚依赖 wechat-updater；它一直在 bin 目录里但以前没被部署，
  # 结果机器上留着旧版（没有 rollback-status），回滚卡片只能显示「暂不可用」。
  remote "back up wechat-updater" '
    dst="$HOME/.wechat-rpa/bin/wechat-updater"; [ -f "$dst" ] && cp -p "$dst" "$dst.before-$TS"; true'
  echo "--- upload wechat-updater ($UPDATER_BIN)"
  if [ $YES -eq 1 ]; then
    ssh -o BatchMode=yes -o LogLevel=ERROR "$HOST" 'mkdir -p "$HOME/.wechat-rpa/bin" && cat > "$HOME/.wechat-rpa/bin/wechat-updater.new" && chmod 0755 "$HOME/.wechat-rpa/bin/wechat-updater.new" && mv "$HOME/.wechat-rpa/bin/wechat-updater.new" "$HOME/.wechat-rpa/bin/wechat-updater"' < "$UPDATER_BIN"
  else echo "[dry-run] ssh $HOST 'cat > ~/.wechat-rpa/bin/wechat-updater' < $UPDATER_BIN"; fi
  remote "sign wechat-updater" '
    sign_file "$HOME/.wechat-rpa/bin/wechat-updater"'
  remote "reset stale update baseline before core restart" 'reset_update_baseline'
  # 正在运行的 serve-core 仍是旧二进制：优雅停止，由宿主 CoreSupervisor 用新二进制拉起。
  remote "restart serve-core on the new binary" '
    old=$(pgrep -f "wechat-rpa/bin/wechat-mcp serve-core" || true)
    if [ -z "$old" ]; then echo "serve-core not running; host will start it when enabled"; exit 0; fi
    kill -TERM $old
    for i in $(seq 1 60); do
      new=$(pgrep -f "wechat-rpa/bin/wechat-mcp serve-core" || true)
      if [ -n "$new" ] && [ "$new" != "$old" ]; then echo "serve-core restarted: $old -> $new"; exit 0; fi
      sleep 1
    done
    echo "serve-core did not come back within 60s; check the host app" >&2; exit 1'
fi

if [ $APP -eq 1 ]; then
  verify_source
  remote "build, sign and install Wbot.app" '
    cd "$HOME/.wechat-rpa/src"
    swiftc -O -target x86_64-apple-macos12 native/bootstrap/*.swift native/eyes/Screens.swift -o /tmp/wechat-cs-host.$TS
    APP="$HOME/Applications/Wbot.app"
    mkdir -p "$HOME/.wechat-rpa/backups"; [ -d "$APP" ] && cp -R "$APP" "$HOME/.wechat-rpa/backups/Wbot.app.before-$TS.bak"
    mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
    install -m 0755 "/tmp/wechat-cs-host.$TS" "$APP/Contents/MacOS/wechat-cs-host"; rm -f "/tmp/wechat-cs-host.$TS"
    cp native/bootstrap/Info.plist "$APP/Contents/Info.plist"
    plutil -replace CFBundleVersion -string "$APP_VERSION" "$APP/Contents/Info.plist" 2>/dev/null || sed -i "" "s|<key>CFBundleVersion</key><string>.*</string>|<key>CFBundleVersion</key><string>$APP_VERSION</string>|" "$APP/Contents/Info.plist"
    cp native/bootstrap/brain-default-role.json "$APP/Contents/Resources/brain-default-role.json"
    cp -R native/bootstrap/ProviderLogos native/bootstrap/AgentDefaults "$APP/Contents/Resources/"
    cp native/bootstrap/gateway.test.json "$APP/Contents/Resources/gateway.test.json"
    cp native/bootstrap/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
    sign_file "$HOME/Applications/Wbot.app"'
  remote "retire WeChat RPA Test.app (quit it, keep a copy in ~/Applications/.old)" '
    OLD="$HOME/Applications/WeChat RPA Test.app"
    if [ -d "$OLD" ]; then
      osascript -e "tell application id \"local.wechat-mcp.desktop-probe\" to quit" || true
      for i in $(seq 1 20); do pgrep -f "WeChat RPA Test.app/Contents/MacOS" >/dev/null || break; sleep 0.5; done
      if pgrep -f "WeChat RPA Test.app/Contents/MacOS" >/dev/null; then echo "WeChat RPA Test is still running; quit it by hand and re-run" >&2; exit 1; fi
      mkdir -p "$HOME/Applications/.old"; mv "$OLD" "$HOME/Applications/.old/WeChat RPA Test.app.$TS"
    fi'
  remote "install and start the LaunchAgent" '
    PLIST="$HOME/Library/LaunchAgents/local.wechat-mcp.host.plist"
    mkdir -p "$HOME/Library/LaunchAgents" "$HOME/.wechat-rpa/logs"; chmod 0700 "$HOME/.wechat-rpa/logs"
    [ -f "$PLIST" ] && cp -p "$PLIST" "$PLIST.before-$TS"
    sed "s|__HOME__|$HOME|g" "$HOME/.wechat-rpa/src/native/bootstrap/local.wechat-mcp.host.plist" > "$PLIST"; chmod 0600 "$PLIST"
    plutil -lint "$PLIST"
    # 先让宿主正常退出（applicationWillTerminate 会停掉核心与桌面服务），再卸载，避免留下孤儿核心
    if pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" >/dev/null; then
      osascript -e "tell application id \"local.wechat-mcp.host\" to quit" || true
      for i in $(seq 1 120); do pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" >/dev/null || break; sleep 1; done
    fi
    launchctl bootout "gui/$UID/local.wechat-mcp.host" 2>/dev/null || true
    if pgrep -f "wechat-rpa/bin/wechat-mcp serve-core" >/dev/null; then
      echo "serve-core still running after host quit; stopping it" >&2
      orphan=$(pgrep -f "wechat-rpa/bin/wechat-mcp serve-core" || true)
      [ -n "$orphan" ] && kill -TERM $orphan
      for i in $(seq 1 60); do pgrep -f "wechat-rpa/bin/wechat-mcp serve-core" >/dev/null || break; sleep 1; done
    fi
    reset_update_baseline
    launchctl bootstrap "gui/$UID" "$PLIST"
    echo "now grant Screen Recording and Accessibility to 微信客服助手 in System Settings, then press 刷新检查"'
  # 启动后自检：宿主如果立刻死掉（例如在没有 GUI 会话的上下文里启动，AppKit 会在
  # NSApplication.shared 处 SIGABRT 134），必须当场看到日志和崩溃报告，而不是事后猜。
  remote "verify the host stays up after bootstrap" '
    for i in $(seq 1 30); do
      pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" >/dev/null && break
      sleep 2
    done
    if ! pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" >/dev/null; then
      echo "ERROR: host is not running after bootstrap" >&2
      echo "--- host.log (tail)" >&2; tail -20 "$HOME/.wechat-rpa/logs/host.log" >&2 2>/dev/null || true
      echo "--- host.stderr.log (tail)" >&2; tail -40 "$HOME/.wechat-rpa/logs/host.stderr.log" >&2 2>/dev/null || true
      crash=$(ls -t "$HOME/Library/Logs/DiagnosticReports"/wechat-cs-host*.ips 2>/dev/null | head -1)
      [ -n "$crash" ] && { echo "--- newest crash report: $crash" >&2; head -40 "$crash" >&2; }
      echo "--- launchd" >&2; launchctl print "gui/$UID/local.wechat-mcp.host" 2>&1 | head -20 >&2
      exit 1
    fi
    sleep 5
    if ! pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" >/dev/null; then
      echo "ERROR: host exited within 5s of appearing (likely a startup crash)" >&2
      tail -40 "$HOME/.wechat-rpa/logs/host.stderr.log" >&2 2>/dev/null || true
      exit 1
    fi
    echo "host running: pid $(pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" | tr "\n" " ")"
    sleep 5
    pgrep -f "Wbot.app/Contents/MacOS/wechat-cs-host" >/dev/null || { echo "ERROR: host died after 10s" >&2; exit 1; }
    ls -l "$HOME/.wechat-rpa/core.sock" 2>/dev/null || echo "(core.sock not created yet; check 核心服务 in the app)"'
fi

# 记录版本号到 ~/.wechat-rpa/VERSION
remote "record version $APP_VERSION" "
  mkdir -p \"\$HOME/.wechat-rpa\"
  echo \"$APP_VERSION\" > \"\$HOME/.wechat-rpa/VERSION\"
  chmod 0644 \"\$HOME/.wechat-rpa/VERSION\"
"

if [ "$YES" -eq 1 ]; then
  echo "=== done ==="
else
  echo "=== dry-run finished; add --yes to run ==="
fi
