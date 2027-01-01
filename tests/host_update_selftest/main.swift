// tests/host_update_selftest/main.swift
// Focused tests for the simplified update page and the real install client contract.
import Foundation
import AppKit

func waitUntil(_ seconds: Double = 8, _ condition: () -> Bool) {
    let deadline = ProcessInfo.processInfo.systemUptime + seconds
    while !condition() && ProcessInfo.processInfo.systemUptime < deadline {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
    }
}

func runTests() -> Int32 {
    var passed = 0
    var failed = 0
    func check(_ name: String, _ condition: Bool, _ msg: String = "") {
        if condition { passed += 1; print("PASS: \(name)") }
        else { failed += 1; print("FAIL: \(name) - \(msg)") }
    }

    // Isolated updater/control paths so UpdateClient's executable checks are deterministic.
    let temp = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("update-selftest-\(UUID().uuidString)")
    try? FileManager.default.createDirectory(at: temp, withIntermediateDirectories: true)
    for name in ["wechat-mcp", "wechat-updater"] {
        let url = temp.appendingPathComponent(name)
        try? "#!/bin/sh\nexit 0\n".write(to: url, atomically: true, encoding: .utf8)
        try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    }
    setenv("WECHAT_MCP_BIN", temp.appendingPathComponent("wechat-mcp").path, 1)
    defer { try? FileManager.default.removeItem(at: temp) }

    let digest = String(repeating: "a", count: 64)
    let statusJSON = """
    {"current_release":{"release_id":"0.1.0","sequence":1,"installed_at":1700000000,"status":"installed","source":"signed_package","core_version":"0.1.0","architecture":"arm64","components_consistent":true},"transaction":{"status":"idle","recovery_required":false},"guard":{"highest_accepted_sequence":1,"maintenance_active":false}}
    """
    let checkJSON = """
    {"status":"available","candidate":{"release_id":"0.2.0","sequence":2,"published_at":"2026-12-31T12:00:00Z","compatible":true,"requires_local_signing":true},"verification":{"publisher_verified":true},"manifest_sha256":"\(digest)"}
    """
    let capabilityJSON = "{\"status\":\"idle\",\"maintenance_active\":false,\"capabilities\":{\"schema\":1,\"download\":true,\"install\":true}}"
    let receiptJSON = "{\"status\":\"downloaded\",\"candidate_id\":\"11111111-1111-4111-8111-111111111111\",\"release_id\":\"0.2.0\",\"sequence\":2,\"manifest_sha256\":\"\(digest)\"}"
    let installJSON = "{\"status\":\"committed\",\"release_id\":\"0.2.0\",\"sequence\":2,\"installed_at\":1700000100,\"transaction_id\":\"22222222-2222-4222-8222-222222222222\",\"restarted\":true}"
    let progressJSON = "{\"phase\":\"downloading\",\"percent\":35,\"release_id\":\"0.2.0\"}"

    let lock = NSLock()
    var installCalls = 0
    var failInstall = false
    var installDelay: TimeInterval = 0.35
    let responder: UpdateClient.CommandExecutor = { _, args, _ in
        let first = args.first ?? ""
        if first == "control" {
            let body = args.contains("update-check") ? checkJSON : statusJSON
            return ControlRun(status: 0, output: Data(body.utf8), timedOut: false)
        }
        if first == "status" { return ControlRun(status: 0, output: Data(capabilityJSON.utf8), timedOut: false) }
        if first == "progress" { return ControlRun(status: 0, output: Data(progressJSON.utf8), timedOut: false) }
        if first == "download" { return ControlRun(status: 0, output: Data(receiptJSON.utf8), timedOut: false) }
        if first == "install" {
            lock.lock(); installCalls += 1; let fail = failInstall; let delay = installDelay; lock.unlock()
            if delay > 0 { Thread.sleep(forTimeInterval: delay) }
            if fail { return ControlRun(status: 1, output: Data("install_failed".utf8), timedOut: false) }
            return ControlRun(status: 0, output: Data(installJSON.utf8), timedOut: false)
        }
        return ControlRun(status: 1, output: Data(), timedOut: false)
    }
    let client = UpdateClient(configPath: "/fixture/config.json", executor: responder)

    // 1. Data model and real client contract.
    do {
        guard let payload = try? UpdatePageLogic.parseStatusPayload(jsonString: statusJSON) else {
            check("status_json_parse", false)
            return 1
        }
        check("status_installed_timestamp", payload.currentRelease.installedAt == 1700000000)
        check("status_installed_trusted", payload.currentRelease.isTrustedInstalledRelease)
        let verified = UpdateCheckResult(status: .available, reason: nil,
            candidate: UpdateCandidateDetail(releaseId: "0.2.0", sequence: 2),
            verification: UpdateVerificationInfo(publisherVerified: true), manifestSha256: digest)
        check("can_install_requires_verified_available", UpdatePageLogic.canInstall(checkResult: verified, transaction: .idle))
        check("can_install_rejects_recovery", !UpdatePageLogic.canInstall(checkResult: verified, transaction: .recoveryRequired))
        check("client_download_capability", (try? client.supportsDownload()) == true)
        check("client_install_capability", (try? client.supportsInstall()) == true)
        check("client_progress_decode", client.fetchProgress()?.percent == 35 && client.fetchProgress()?.phase == "downloading")
        do {
            let checked = try client.checkUpdate()
            let receipt = try client.downloadUpdate(expected: checked)
            let installed = try client.installUpdate(expected: checked, receipt: receipt)
            check("client_install_receipt", installed.status == "committed" && installed.releaseId == "0.2.0" && installed.restarted == true)
        } catch { check("client_install_flow", false, "\(error)") }
    }

    // 2. Simplified page: only version, update time and real progress; one guarded action.
    do {
        lock.lock(); installCalls = 0; failInstall = false; installDelay = 0.35; lock.unlock()
        let page = UpdatePageController(context: StatusPanelController(worker: SocketWorker()), client: client)
        page.confirmUpdate = { _ in true }
        _ = page.view
        func views(_ root: NSView) -> [NSView] { [root] + root.subviews.flatMap { views($0) } }
        func texts(_ root: NSView) -> [String] { views(root).compactMap { ($0 as? NSTextField)?.stringValue } }
        func buttons(_ root: NSView) -> [NSButton] { views(root).compactMap { $0 as? NSButton } }
        let button = views(page.view).compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "update.primaryAction" }!
        waitUntil { texts(page.view).contains { $0.contains("Wbot 0.1.0") } }
        check("page_current_version", texts(page.view).contains { $0.contains("Wbot 0.1.0") })
        check("page_update_time", texts(page.view).contains { $0.hasPrefix("更新时间：") })
        check("page_no_technical_details", !texts(page.view).contains { t in
            ["技术详情", "防降级高水位", "发布包版本", "刷新状态", "延期更新", "安装并重启"].contains(t)
        })
        check("page_single_action", buttons(page.view).filter { !$0.isHidden }.count == 1)
        check("page_initial_check", button.title == "检查更新" && button.isEnabled)

        button.performClick(nil)
        waitUntil { button.title == "更新到 0.2.0" }
        check("page_check_offers_update", button.title == "更新到 0.2.0" && button.isEnabled)
        check("page_candidate_version", texts(page.view).contains("0.2.0"))
        check("page_candidate_time", texts(page.view).filter { $0.hasPrefix("更新时间：") }.count >= 2)
        check("page_progress_hidden_before_update", views(page.view).compactMap { $0 as? NSProgressIndicator }.allSatisfy { $0.isHiddenOrHasHiddenAncestor })

        button.performClick(nil)
        waitUntil { button.title.hasPrefix("正在更新到") }
        check("page_busy_disables_action", button.title.hasPrefix("正在更新到") && !button.isEnabled)
        button.performClick(nil)
        waitUntil(8) { texts(page.view).contains("更新完成") }
        lock.lock(); let calls = installCalls; lock.unlock()
        check("page_double_click_ignored", calls == 1, "install calls=\(calls)")
        check("page_progress_real_percent", views(page.view).compactMap { $0 as? NSProgressIndicator }.contains { abs($0.doubleValue - 35) < 0.01 || $0.doubleValue == 100 })
        check("page_completed_feedback", texts(page.view).contains("更新完成"))
        check("page_action_reenabled", button.isEnabled && button.title == "检查更新")

        // Failure path restores the previous version notice and re-enables the action.
        lock.lock(); installCalls = 0; failInstall = true; installDelay = 0.05; lock.unlock()
        button.performClick(nil)
        waitUntil { button.title == "更新到 0.2.0" }
        button.performClick(nil)
        waitUntil { texts(page.view).contains("更新失败，原版本已保留。请稍后重试。") }
        check("page_failure_is_human_readable", texts(page.view).contains("更新失败，原版本已保留。请稍后重试。"))
        check("page_failure_reenabled", button.isEnabled)
    }

    print("=== Update UI Selftests Completed: \(passed) PASS, \(failed) FAIL ===")
    return failed == 0 ? 0 : 1
}

exit(runTests())
