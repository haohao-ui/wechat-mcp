# Wbot 应用更新

应用更新页只展示当前版本、更新时间、可用版本和真实更新进度；下载、安装、重启由 `wechat-updater` 完成。

## 发布与来源

- 发布包使用 `scripts/build_release_package.sh` 生成，应用目录为 `Apps/Wbot.app`，并包含完整的 `bin/` 组件。
- 更新源与信任公钥由配置提供（`updater.source`、`updater.trusted_keys`）。未配置时页面提示暂未配置更新服务，不会伪装可用。
- 仅接受签名的 stable 三段式版本清单；候选必须通过发布者签名、架构/系统兼容性、缓存回执、包内摘要和本机重签校验。

## 安装事务

`wechat-updater install --config <path> --candidate <uuid>`：

1. 重新验证缓存候选、清单签名与组件摘要，在 `staging/` 中解包并完成本机重签。
2. 暂存新的 `Wbot.app` 与 `bin/`，写入维护标记并停止 core，取得维护锁。
3. 将当前 `~/Applications/Wbot.app` 与 `~/.wechat-rpa/bin` 原子交换为暂存版本，校验全部安装文件摘要与应用代码签名。
4. 将旧 app/bin 移动到 `~/.wechat-rpa/backups/Wbot.app.before-<ts>.bak` 与 `bin.before-<ts>.bak`，写入 `current_deploy_layout.json`、`current_release.json` 与 `VERSION`。
5. 恢复 core 启动开关、移除维护标记，并通过 LaunchAgent 重启 host/core。

任一步失败会交换回旧 app/bin，写入 `rolled_back` 状态；清理失败则保留 `install-journal.json` 并要求 `wechat-updater recover --config <path>` 幂等恢复。启动校验读取安装布局与组件摘要，发现不一致时拒绝 core 启动。

## 进度

- `wechat-updater progress --config <path>` 返回当前阶段与真实百分比（下载 0–60%，准备/安装/校验/提交 60–99%，重启 100%）。
- 更新页每 0.5 秒轮询进度；无百分比阶段显示不确定动画，不伪造进度。
- 阶段代码：`downloading`、`prepared`、`preparing`、`installing`、`verifying`、`committing`、`restarting`、`completed`、`rolling_back`、`recovery_required`、`failed`。

## 测试

- 更新器单元测试覆盖进度文件、缓存签名、清单校验与事务前置条件。
- `swift_update_ui` 覆盖极简页面、单按钮状态机、真实进度绑定、双击保护、失败恢复与人类可读错误。
- 实机验收使用测试机本地签名 feed 完成一次语义版本升级并验证重启、版本/更新时间；后台回滚仍可通过 `wechat-updater rollback` 使用。
