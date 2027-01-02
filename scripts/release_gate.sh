#!/usr/bin/env bash
# Shared checks for Wbot, manual deploys and the universal command-line release.
release_error() { echo "拒绝部署或发布：$*" >&2; exit 1; }

release_source() {
  local expected=$1 branch remote dirty
  branch=$(git branch --show-current) || release_error "无法读取分支"
  [[ $branch == main ]] || release_error "请从 main 工作树运行"
  [[ $(git rev-parse HEAD) == "$expected" ]] || release_error "构建期间 HEAD 已变化"
  dirty=$(git status --porcelain --untracked-files=all --ignore-submodules=none) || release_error "无法读取工作树"
  [[ -z $dirty ]] || release_error "工作树存在未提交或未跟踪文件"
  remote=$(git ls-remote --exit-code origin refs/heads/main) || release_error "无法在线核对 origin/main"
  [[ $remote == "$expected"$'\t'refs/heads/main ]] || release_error "HEAD 必须与远端 main 完全一致，请先同步并推送"
}

release_lock() {
  local common
  common=$(git rev-parse --git-common-dir) || release_error "缺少 Git 仓库"
  WBOT_LOCK="$(cd "$common" && pwd)/wbot-host-deploy.lock"
  mkdir "$WBOT_LOCK" 2>/dev/null || release_error "已有发布或部署任务，检查 $WBOT_LOCK"
}

release_version() {
  local version=$1 sequence=$2 baseline=$3 highest=$4
  local semver='^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$'
  [[ $version =~ $semver && $baseline =~ $semver ]] || release_error "正式版本必须是三段数字"
  [[ $sequence =~ ^[1-9][0-9]{0,14}$ && $highest =~ ^[0-9]{1,15}$ ]] || release_error "构建号无效"
  (( sequence > highest )) || release_error "构建号必须高于 $highest"
  local a b c x y z
  IFS=. read -r a b c <<< "$version"
  IFS=. read -r x y z <<< "$baseline"
  (( a>x || (a==x && b>y) || (a==x && b==y && c>z) )) || release_error "版本必须高于 $baseline"
}

release_tests() {
  local report required
  report=$(mktemp)
  cargo test --locked --lib -- --format pretty | tee "$report"
  for required in duplicate_names_are_not_identity recent_times_are_chat_events_not_memory_edits modes_share_only_confirmed_scoped_habits teach_once_and_rollback_does_not_resurrect worker_lock_detects_live_and_stale_helpers; do
    grep -Fq "::$required ... ok" "$report" || release_error "核心回归测试未执行或未通过: $required"
  done
  rm -f "$report"
  cargo test --locked --test swift_host --test swift_window_docking --test copilot_acceptance
  bash tests/test_copilot_ui.sh
  bash tests/wbot-learning-ui.sh
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  set -euo pipefail
  case "${1:-}" in
    check) release_source "${2:?expected commit}" ;;
    test) release_tests ;;
    *) release_error "需要 check 或 test" ;;
  esac
fi
