#!/usr/bin/env bash
set -euo pipefail
ARCH=$1
BUILD_DIR=$2
[[ $ARCH == x86_64 || $ARCH == arm64 ]]
mkdir -p "$BUILD_DIR"
# 编译全套 Swift 辅助组件与宿主外壳二进制
swiftc -O -target "${ARCH}-apple-macos12" native/wechat_ocr.swift -o "$BUILD_DIR/wechat_ocr"
swiftc -O -target "${ARCH}-apple-macos12" native/click/*.swift native/common/*.swift native/action/*.swift -o "$BUILD_DIR/wechat_click"
swiftc -O -target "${ARCH}-apple-macos12" native/interaction/*.swift native/common/Geometry.swift native/action/*.swift -o "$BUILD_DIR/desktop_helper"
swiftc -O -target "${ARCH}-apple-macos12" native/wechat_window.swift -o "$BUILD_DIR/wechat_window"
swiftc -O -target "${ARCH}-apple-macos12" -parse-as-library native/wechat_bubbles.swift native/common/*.swift native/eyes/*.swift -o "$BUILD_DIR/wechat_bubbles"
swiftc -O -target "${ARCH}-apple-macos12" -parse-as-library native/macos/*.swift -o "$BUILD_DIR/wechat_runtime"
swiftc -O -target "${ARCH}-apple-macos12" native/overlay/main.swift -o "$BUILD_DIR/wechat_overlay"
swiftc -O -target "${ARCH}-apple-macos12" native/copilot/main.swift -o "$BUILD_DIR/wechat_copilot"
swiftc -O -target "${ARCH}-apple-macos12" -parse-as-library -D BOT_WORKER native/wechat_bubbles.swift native/common/*.swift native/eyes/*.swift native/action/*.swift native/bot/*.swift -o "$BUILD_DIR/wechat_bot_worker"
swiftc -O -target "${ARCH}-apple-macos12" native/bootstrap/*.swift native/eyes/Screens.swift -o "$BUILD_DIR/wechat-cs-host"
