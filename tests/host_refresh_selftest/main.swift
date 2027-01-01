import AppKit
import Foundation

if CommandLine.arguments.dropFirst() == ["--host-version"] {
    print(hostAppVersion())
    exit(0)
}

// Run as a private control fixture when invoked by the isolated AppKit test below.
if CommandLine.arguments.dropFirst().first == "control",
   let marker = ProcessInfo.processInfo.environment["WBOT_CONTACT_TEST_MARKER"] {
    let args = CommandLine.arguments
    switch args[2] {
    case "contacts-list":
        let handling = FileManager.default.fileExists(atPath: marker) ? "handoff" : "auto_reply"
        print(#"{"account_id":"test","contacts":[{"contact_id":"c_1","display_name":"示例甲","category":"personal","handling":"\#(handling)"}]}"#)
    case "session-handoff":
        let req = try JSONSerialization.jsonObject(with: Data(args.last!.utf8)) as? [String:String]
        guard req == ["session_id":"c_1","account_id":"test","to":"bot"] else { exit(2) }
        try FileManager.default.removeItem(atPath: marker)
        print(#"{"ok":true,"data":{"session_id":"c_1","handoff":false}}"#)
    default: exit(2)
    }
    exit(0)
}

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let context = StatusPanelController(worker: SocketWorker())
let other = StatusPanelController(worker: SocketWorker())
let overview = OverviewPageController(context: context)
let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 700), styleMask: [.titled], backing: .buffered, defer: false)
window.isReleasedWhenClosed = false
window.contentViewController = overview
_ = overview.view
func views(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap { views($0) } }
func text(_ root: NSView, _ value: String) -> Bool { views(root).compactMap { $0 as? NSTextField }.contains { $0.stringValue == value } }
func button(_ root: NSView, _ value: String) -> Bool { views(root).compactMap { $0 as? NSButton }.contains { $0.title == value } }
// 指标改成「标题 + 数值」两个 label（对齐效果图），按 identifier 取数值断言。
func metric(_ root: NSView, _ id: String) -> String? {
    views(root).compactMap { $0 as? NSTextField }.first { $0.identifier?.rawValue == id }?.stringValue
}
var failures = 0
func check(_ name: String, _ result: Bool) { print("\(result ? "PASS" : "FAIL"): \(name)"); if !result { failures += 1 } }
var input = StatusInput(
    permissions: PermissionsInput(screenRecordingAuthorized: true, accessibilityTrusted: true),
    desktopService: DesktopServiceInput(socketExists: true, status: "running"),
    bot: BotInput(launchdLoaded: false, healthState: "paused", healthUpdatedAt: 100, now: 100),
    sessions: ["验收会话": SessionHealthInput(state: "watching"), "待人工会话": SessionHealthInput(state: "handoff", handoff: true)],
    wechat: WechatInput(isRunning: true), layout: LayoutInput(layoutExists: true), disk: DiskInput(freeBytes: 10_000_000_000)
)
func publish(_ source: StatusPanelController) {
    NotificationCenter.default.post(name: Notification.Name("WeChatHostStatusDidRefresh"), object: source, userInfo: ["input": input, "items": [StatusItem(key: "bot", level: .green, reason: "fixture-live-health")]])
}
publish(context)
check("overview_refreshes_metrics_from_host_snapshot", metric(overview.view, "overview.metric.listening") == "1" && metric(overview.view, "overview.metric.handoff") == "1")
check("overview_refreshes_pause_action", button(overview.view, "恢复自动回复"))
check("overview_replaces_old_diagnostics", text(overview.view, "fixture-live-health"))
input.bot.healthState = "watching"
input.sessions = ["新会话": SessionHealthInput(state: "watching"), "第二会话": SessionHealthInput(state: "watching")]
publish(context)
check("overview_updates_again_without_reopening", metric(overview.view, "overview.metric.listening") == "2" && metric(overview.view, "overview.metric.handoff") == "0" && button(overview.view, "暂停自动回复"))
input.bot.healthState = "paused"
publish(other)
check("overview_ignores_another_host_context", button(overview.view, "暂停自动回复"))
let sessions = SessionsPageController(context: context)
window.contentViewController = sessions
_ = sessions.view
let query = views(sessions.view).compactMap { $0 as? NSTextField }.first { $0.identifier?.rawValue == "sessions.turnID" }
query?.stringValue = "unsaved-query"
input.sessions = ["实时待人工": SessionHealthInput(state: "handoff", handoff: true)]
publish(context)
check("sessions_refresh_from_host_snapshot", text(sessions.view, "实时待人工") && button(sessions.view, "恢复自动回复"))
check("sessions_keep_query_text_during_refresh", query?.stringValue == "unsaved-query")
let owned = StatusPanelController.sessionHealth(["state": "watching", "handoff": true])
input.sessions = ["测试甲": owned]
publish(context)
check("manual_while_watching", owned.handoff == true && button(sessions.view, L10n.t(.actionResumeAutoReply)))
let released = StatusPanelController.sessionHealth(["state": "handoff", "handoff": false])
input.sessions = ["测试甲": released]
publish(context)
check("release_wins_over_old_snapshot", released.handoff == false && released.state != "handoff" && !button(sessions.view, L10n.t(.actionResumeAutoReply)))
check("legacy_manual_snapshot", StatusPanelController.sessionHealth(["state":"handoff"]).handoff == true)
var requests = 0
let contactClient = SessionDataClient(executor: { _, args, _ in
    requests += 1
    let body = try? JSONSerialization.jsonObject(with: Data(args.last!.utf8)) as? [String:String]
    check("resume_uses_stable_identity", args[1] == "session-handoff" && body == ["session_id":"c_1", "to":"bot", "account_id":"account_A"])
    let result = requests == 1 ? #"{"ok":true,"data":{"session_id":"c_1","handoff":false}}"#
               : requests == 2 ? #"{"ok":true,"data":{"session_id":"c_2","handoff":false}}"#
               : #"{"ok":true,"data":{"session_id":"c_1","handoff":true}}"#
    return ControlRun(status: 0, output: Data(result.utf8), timedOut: false)
})
func resumeTest(_ id: String, _ account: String) -> Bool {
    do { try contactClient.resumeContact(id: id, accountID: account); return true }
    catch { return false }
}
check("no_missing_identity", !resumeTest("", "account_A") && !resumeTest("c_1", "") && requests == 0)
check("confirmed_auto_reply", resumeTest("c_1", "account_A"))
check("reject_wrong_session", !resumeTest("c_1", "account_A"))
check("reject_unreleased_handoff", !resumeTest("c_1", "account_A"))
check("log_display_strips_ansi_but_keeps_chinese", plainLogDisplayText("\u{001B}[2m时间\u{001B}[0m \u{001B}[32mINFO\u{001B}[0m 已暂停") == "时间 INFO 已暂停")
check("log_display_preserves_plain_content", plainLogDisplayText("[INFO] 状态 [paused]") == "[INFO] 状态 [paused]")

func waitUntil(_ predicate: () -> Bool) -> Bool {
    let deadline = Date().addingTimeInterval(5)
    while !predicate() && Date() < deadline {
        RunLoop.current.run(until: Date().addingTimeInterval(0.04))
    }
    return predicate()
}
let marker = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
try Data().write(to: marker)
setenv("WBOT_CONTACT_TEST_MARKER", marker.path, 1)
setenv("WECHAT_MCP_BIN", CommandLine.arguments[0], 1)
let contacts = ContactsPageController(context: context)
window.contentViewController = contacts
_ = contacts.view
contacts.loadContactsData()
func rowSwitch() -> NSButton? {
    guard let table = views(contacts.view).compactMap({ $0 as? NSTableView }).first,
          table.numberOfRows > 0,
          let col = table.tableColumn(withIdentifier: NSUserInterfaceItemIdentifier("HandlingCol")),
          let cell = contacts.tableView(table, viewFor: col, row: 0) else { return nil }
    return views(cell).compactMap { $0 as? WorkspaceSwitch }.first
}
check("manual_contact_render", waitUntil {
    rowSwitch()?.state == .off && text(contacts.view, L10n.t(.modeManual)) && button(contacts.view, L10n.t(.actionResumeAutoReply))
})
rowSwitch()?.performClick(nil)
check("contact_switch_resumes_exact_session", waitUntil {
    rowSwitch()?.state == .on && !FileManager.default.fileExists(atPath: marker.path)
        && button(contacts.view, L10n.t(.contactsActionSetIgnore))
})
try Data().write(to: marker)
input.sessions = ["示例甲": owned]
publish(context)
check("contact_reflects_handoff_without_reopening", waitUntil {
    rowSwitch()?.state == .off && button(contacts.view, L10n.t(.actionResumeAutoReply))
})
try? FileManager.default.removeItem(at: marker)
print("RESULT: \(failures) failures")
exit(failures == 0 ? 0 : 1)
