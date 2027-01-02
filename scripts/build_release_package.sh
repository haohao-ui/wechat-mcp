#!/usr/bin/env bash
# 构建并生成统一完整应用发布包及清单/签名封套
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=${1:?需要显式版本号、输出目录和构建号}
SEQUENCE=${3:?需要显式构建号}
OUTPUT="${2:-dist/releases/$VERSION-$SEQUENCE}"
CHANNEL="${4:-test}"
GENERATE_TEST_SIGN="${5:-false}"

# 1. 严格参数校验（防止 shell 注入或格式损坏）
if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9.]+)?$ ]]; then
  echo "ERROR: invalid VERSION format: '$VERSION'" >&2
  exit 2
fi

if ! [[ "$SEQUENCE" =~ ^[1-9][0-9]*$ ]]; then
  echo "ERROR: invalid SEQUENCE: '$SEQUENCE' (must be positive integer)" >&2
  exit 2
fi

case "$CHANNEL" in
  stable|beta|nightly|test) ;;
  *)
    echo "ERROR: invalid CHANNEL: '$CHANNEL' (must be stable, beta, nightly, or test)" >&2
    exit 2
    ;;
esac

# 允许在 arm64 机器上为 Intel 专用机交叉构建发布包：TARGET_ARCH=x86_64
ARCH="${TARGET_ARCH:-$(uname -m)}"
case "$ARCH" in
  arm64|aarch64) CANON_ARCH="arm64"; RUST_TARGET="aarch64-apple-darwin" ;;
  x86_64|amd64) CANON_ARCH="x86_64"; RUST_TARGET="x86_64-apple-darwin" ;;
  *) echo "ERROR: unsupported architecture: $ARCH" >&2; exit 2 ;;
esac

# shellcheck source=scripts/release_gate.sh
source scripts/release_gate.sh
if [[ $CHANNEL == stable ]]; then
  release_version "$VERSION" "$SEQUENCE" 0.2.3 2004
  [[ $GENERATE_TEST_SIGN == false ]] || release_error "稳定版不能使用测试签名"
fi
REV=$(git rev-parse HEAD)
release_source "$REV"
release_lock
tmp=
stage=
cleanup() {
  if [[ -n $tmp ]]; then rm -rf "$tmp"; fi
  if [[ -n $stage ]]; then rm -rf "$stage"; fi
  rmdir "$WBOT_LOCK"
}
trap cleanup EXIT
[[ $OUTPUT == /* ]] || OUTPUT="$PWD/$OUTPUT"
[[ ! -e $OUTPUT && ! -L $OUTPUT ]] || release_error "不覆盖已有产物 $OUTPUT"
tmp=$(mktemp -d)
tmp=$(cd "$tmp" && pwd)
mkdir "$tmp/src"
git archive "$REV" | tar xf - -C "$tmp/src"
export MACOSX_DEPLOYMENT_TARGET=12.0 WBOT_RELEASE_COMMIT="$REV"
export CARGO_TARGET_DIR="$tmp/cargo"
BUILD_DIR="$CARGO_TARGET_DIR/$RUST_TARGET/release"
OUT_DIR="$tmp/package"
root=$PWD
cd "$tmp/src"
release_tests
cd "$root"
release_source "$REV"
cd "$tmp/src"
cargo build --release --locked --target "$RUST_TARGET" --bin wechat-mcp --bin wechat-updater
if [[ $GENERATE_TEST_SIGN == true || $GENERATE_TEST_SIGN == 1 ]]; then
  cargo build --release --locked --bin wechat-test-signer
elif [[ -n ${WBOT_SIGNING_KEY:-} ]]; then
  cargo build --release --locked --bin wechat-release-signer
fi
if [[ -n ${WBOT_INTEL_HOST:-} ]]; then
  [[ $CANON_ARCH == x86_64 && $WBOT_INTEL_HOST =~ ^[a-zA-Z0-9_][a-zA-Z0-9_.@-]*$ ]] || release_error "非法构建主机"
  # A unique remote build directory. Only Swift outputs return to the local staging area.
  mkdir "$tmp/remote"
  cp "$BUILD_DIR/wechat-mcp" "$tmp/remote/"
  cp scripts/release_native.sh "$tmp/remote/"
  COPYFILE_DISABLE=1 tar czf - native -C "$tmp/remote" wechat-mcp release_native.sh |
    ssh -o BatchMode=yes -o StrictHostKeyChecking=yes "$WBOT_INTEL_HOST" 'set -eu
      d=$(mktemp -d); trap "rm -rf \"$d\"" EXIT
      cd "$d"; tar xzf -
      test "$(uname -m)" = x86_64
      ./wechat-mcp --build-revision > revision
      bash release_native.sh x86_64 swift >&2
      swift/wechat_copilot --self-test >&2
      COPYFILE_DISABLE=1 tar czf - revision swift' > "$tmp/native.tar.gz"
  tar xzf "$tmp/native.tar.gz" -C "$tmp/remote"
  [[ $(cat "$tmp/remote/revision") == "$REV" ]] || release_error "专机核心版本不符"
  for name in wechat_ocr wechat_click desktop_helper wechat_window wechat_bubbles wechat_runtime wechat_overlay wechat_copilot wechat_bot_worker wechat-cs-host; do
    cp "$tmp/remote/swift/$name" "$BUILD_DIR/$name"
  done
else
  bash scripts/release_native.sh "$CANON_ARCH" "$BUILD_DIR"
  [[ $("$BUILD_DIR/wechat-mcp" --build-revision) == "$REV" ]] || release_error "核心版本不符"
  "$BUILD_DIR/wechat_copilot" --self-test
fi
mkdir -p "$OUT_DIR/bin" "$OUT_DIR/Apps/Wbot.app/Contents/MacOS" "$OUT_DIR/Apps/Wbot.app/Contents/Resources" "$OUT_DIR/resources"

# 复制二进制组件
BINARIES=(
  wechat-mcp
  wechat-updater
  wechat_ocr
  wechat_click
  desktop_helper
  wechat_window
  wechat_bubbles
  wechat_runtime
  wechat_overlay
  wechat_bot_worker
  wechat_copilot
)

for b in "${BINARIES[@]}"; do
  cp "$BUILD_DIR/$b" "$OUT_DIR/bin/"
  chmod 0755 "$OUT_DIR/bin/$b"
done

# 组装 微信客服助手.app
cp "$BUILD_DIR/wechat-cs-host" "$OUT_DIR/Apps/Wbot.app/Contents/MacOS/wechat-cs-host"
chmod 0755 "$OUT_DIR/Apps/Wbot.app/Contents/MacOS/wechat-cs-host"

cp native/bootstrap/brain-default-role.json "$OUT_DIR/Apps/Wbot.app/Contents/Resources/brain-default-role.json"
cp -R native/bootstrap/ProviderLogos native/bootstrap/AgentDefaults "$OUT_DIR/Apps/Wbot.app/Contents/Resources/"

cp native/bootstrap/Info.plist "$OUT_DIR/Apps/Wbot.app/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Add :WbotSourceRevision string $REV" "$OUT_DIR/Apps/Wbot.app/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$OUT_DIR/Apps/Wbot.app/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $SEQUENCE" "$OUT_DIR/Apps/Wbot.app/Contents/Info.plist"
chmod 0644 "$OUT_DIR/Apps/Wbot.app/Contents/Info.plist"

if [ -f native/bootstrap/gateway.test.json ]; then
  cp native/bootstrap/gateway.test.json "$OUT_DIR/Apps/Wbot.app/Contents/Resources/gateway.test.json"
  chmod 0644 "$OUT_DIR/Apps/Wbot.app/Contents/Resources/gateway.test.json"
fi

if [ -f native/bootstrap/AppIcon.icns ]; then
  cp native/bootstrap/AppIcon.icns "$OUT_DIR/Apps/Wbot.app/Contents/Resources/AppIcon.icns"
  chmod 0644 "$OUT_DIR/Apps/Wbot.app/Contents/Resources/AppIcon.icns"
fi

# 拷贝样例资源
if [ -f gateway.example.json ]; then
  cp gateway.example.json "$OUT_DIR/resources/"
  chmod 0644 "$OUT_DIR/resources/gateway.example.json"
fi

echo "==> 归档打包 tar.gz..."
TAR_NAME="wechat-mcp-${VERSION}-macos-${CANON_ARCH}.tar.gz"
TAR_PATH="$OUT_DIR/$TAR_NAME"
COPYFILE_DISABLE=1 tar -czf "$TAR_PATH" -C "$OUT_DIR" bin Apps resources

TAR_SIZE=$(stat -f %z "$TAR_PATH" 2>/dev/null || stat -c %s "$TAR_PATH")
TAR_SHA=$(shasum -a 256 "$TAR_PATH" | awk '{print $1}')

NOW=$(date +%s)
EXPIRES=$((NOW + 31536000))

echo "==> 逐文件扫描并生成组件摘要清单..."
COMPONENTS_JSON=""
TOTAL_UNPACKED_BYTES=0
TOTAL_FILE_COUNT=0

# 仅枚举 payload 目标子目录中的所有文件（包含 JSON 资源，排除元数据文件靠其位于 payload 外部而非扩展名过滤）
PAYLOAD_DIRS=()
for d in bin Apps resources; do
  if [ -d "$OUT_DIR/$d" ]; then
    PAYLOAD_DIRS+=("$OUT_DIR/$d")
  fi
done

while IFS= read -r f; do
  rel_path="${f#$OUT_DIR/}"

  f_size=$(stat -f %z "$f" 2>/dev/null || stat -c %s "$f")
  f_sha=$(shasum -a 256 "$f" | awk '{print $1}')
  
  if [ -x "$f" ]; then
    kind="executable"
    mode_dec=493 # 0755
  else
    kind="regular_file"
    mode_dec=420 # 0644
  fi

  TOTAL_UNPACKED_BYTES=$((TOTAL_UNPACKED_BYTES + f_size))
  TOTAL_FILE_COUNT=$((TOTAL_FILE_COUNT + 1))

  comp_entry=$(cat <<EOF
    {
      "path": "$rel_path",
      "kind": "$kind",
      "file_mode": $mode_dec,
      "sha256": "$f_sha",
      "size_bytes": $f_size
    }
EOF
)
  if [ -z "$COMPONENTS_JSON" ]; then
    COMPONENTS_JSON="$comp_entry"
  else
    COMPONENTS_JSON="$COMPONENTS_JSON,
$comp_entry"
  fi
done < <(find "${PAYLOAD_DIRS[@]}" -type f | sort)

# 上限设为展开大小的 1.5 倍与条目数的 2 倍以作为受控解包边界，且不超过硬上限
MAX_UNPACKED=$((TOTAL_UNPACKED_BYTES * 3 / 2))
MAX_COUNT=$((TOTAL_FILE_COUNT * 2))

cat > "$OUT_DIR/manifest.json" <<EOF
{
  "manifest_schema": 1,
  "release_id": "$VERSION",
  "sequence": $SEQUENCE,
  "channel": "$CHANNEL",
  "published_at": $NOW,
  "expires_at": $EXPIRES,
  "target": {
    "os": "macos",
    "arch": "$CANON_ARCH",
    "min_os_version": "12.0",
    "max_os_version": null
  },
  "artifact": {
    "filename": "$TAR_NAME",
    "sha256": "$TAR_SHA",
    "size_bytes": $TAR_SIZE,
    "max_unpacked_bytes": $MAX_UNPACKED,
    "max_file_count": $MAX_COUNT
  },
  "components": [
$COMPONENTS_JSON
  ],
  "compatibility": {
    "config_schema_min": 1,
    "config_schema_max": 2,
    "profile_schema_min": 1,
    "profile_schema_max": 2,
    "history_schema_min": 1,
    "history_schema_max": 7,
    "min_updater_version": 1,
    "in_place_rollback_supported": true
  },
  "release_notes": "Wbot $VERSION ($SEQUENCE) main@$REV"
}
EOF

if [ "$GENERATE_TEST_SIGN" = "true" ] || [ "$GENERATE_TEST_SIGN" = "1" ]; then
  echo "==> 使用隔离测试密钥生成真实可核验的测试签名封套..."
  "$CARGO_TARGET_DIR/release/wechat-test-signer" \
    --manifest "$OUT_DIR/manifest.json" \
    --out "$OUT_DIR/envelope.json" \
    --key-id "test-root-v1" \
    --generate-key-to "$OUT_DIR/test_pubkey.hex"
else
  echo "==> 生成未签名封套 (未配置信任根或测试密钥)..."
  cat > "$OUT_DIR/envelope.unsigned.json" <<EOF
{
  "envelope_schema": 1,
  "key_id": "unsigned",
  "signature_algorithm": "ed25519",
  "signature": "",
  "manifest": $(cat "$OUT_DIR/manifest.json")
}
EOF
fi

echo "$REV" > "$OUT_DIR/source-commit.txt"
if [[ -n ${WBOT_SIGNING_KEY:-} ]]; then
  [[ $GENERATE_TEST_SIGN == false ]] || release_error "不能同时使用两个签名源"
  (cd "$root" && release_source "$REV")
  "$CARGO_TARGET_DIR/release/wechat-release-signer" --manifest "$OUT_DIR/manifest.json" \
    --key-file "$WBOT_SIGNING_KEY" --key-id "${WBOT_KEY_ID:?需指定已信任的签名标识}" --out "$OUT_DIR/envelope.json"
  rm "$OUT_DIR/envelope.unsigned.json"
fi
ruby scripts/verify_release.rb "$OUT_DIR" "$REV" "$VERSION" "$SEQUENCE" "$CHANNEL" "$CANON_ARCH"
cd "$root"
release_source "$REV"
mkdir -p "$(dirname "$OUTPUT")"
stage=$(mktemp -d "$(dirname "$OUTPUT")/.wbot-stage.XXXXXX")
cp -R "$OUT_DIR" "$stage/artifacts"
[[ ! -e $OUTPUT && ! -L $OUTPUT ]] || release_error "输出已存在"
mv "$stage/artifacts" "$OUTPUT"
echo "完成 $OUTPUT ($REV) SHA256 $TAR_SHA"
