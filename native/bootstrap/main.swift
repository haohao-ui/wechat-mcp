import AppKit
import ApplicationServices
import CoreGraphics
import PDFKit

// Index text locally. No file paths, network access or UI for this invocation.
if CommandLine.arguments.dropFirst() == ["--library-pdf"] {
    let bytes = FileHandle.standardInput.readDataToEndOfFile()
    guard bytes.count <= 16 * 1024 * 1024, let document = PDFDocument(data: bytes),
          !document.isLocked, document.pageCount <= 1000 else { exit(2) }
    var pages = [String]()
    var size = 0
    for i in 0..<document.pageCount {
        let text = document.page(at: i)?.string ?? ""
        size += text.utf8.count
        if size > 8 * 1024 * 1024 { exit(2) }
        pages.append(text)
    }
    guard let encoded = try? JSONEncoder().encode(pages) else { exit(2) }
    FileHandle.standardOutput.write(encoded)
    exit(0)
}

func encodedProbe(_ probe: Probe) throws -> Data {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    return try encoder.encode(probe)
}

if CommandLine.arguments.dropFirst() == ["--version"] {
    print(hostAppVersion())
    exit(0)
}

if CommandLine.arguments.dropFirst() == ["--json"] {
    do {
        print(String(decoding: try encodedProbe(readDesktopProbe()), as: UTF8.self))
        exit(0)
    } catch {
        fputs("desktop_probe_encode_failed\n", stderr)
        exit(1)
    }
}

if CommandLine.arguments.dropFirst() == ["--transport-self-test"] {
    do {
        let count = try SocketWorker().testTransport()
        print("{\"transport_self_test\":\"passed\",\"desktop_accessed\":false,\"tool_count\":\(count)}")
        exit(0)
    } catch {
        fputs("desktop_transport_self_test_failed: \(error.localizedDescription)\n", stderr)
        exit(1)
    }
}

final class HostAppDelegate: NSObject, NSApplicationDelegate {
    private var window: NSWindow?
    private let updateQueue = DispatchQueue(label: "local.wbot.release", qos: .utility)
    private var updateTimer: DispatchSourceTimer?

    private func startReleaseChecks() {
        let timer = DispatchSource.makeTimerSource(queue: updateQueue)
        timer.schedule(deadline:.now()+10, repeating:6*3600, leeway:.seconds(5))
        timer.setEventHandler {
            do {
                let client = UpdateClient()
                let check = try client.checkUpdate()
                guard check.status == .available, check.verification?.publisherVerified == true,
                      let candidate = check.candidate, candidate.compatible,
                      let hash = check.manifestSha256 else {
                    HostLogger.shared.log("Wbot update check " + (check.reason ?? check.status.rawValue))
                    return
                }
                let status = try client.fetchStatus()
                guard !status.guardInfo.maintenanceActive, !status.transaction.recoveryRequired,
                      [.idle,.committed].contains(status.transaction.status),
                      candidate.sequence > (status.currentRelease.sequence ?? 0) else { return }
                if status.downloadCache?.candidates.contains(where: { $0.manifestSha256 == hash }) != true {
                    _ = try client.downloadUpdate(expected:check)
                }
                DispatchQueue.main.async { NSApp.dockTile.badgeLabel = "↑" }
                HostLogger.shared.log("Wbot signed release cached")
            } catch {
                HostLogger.shared.log("Wbot update check or download failed")
            }
        }
        updateTimer = timer
        timer.resume()
    }
    private let worker = SocketWorker()
    private let coreSupervisor = CoreSupervisor()
    private var panelController: StatusPanelController?
    private var menuBarController: HostMenuBarController?
    private var windowDock: HostWindowDockController?
    private var terminationSignal: DispatchSourceSignal?

    func applicationDidFinishLaunching(_ notification: Notification) {
        HostLogger.shared.log("Wbot启动，版本: \(hostAppVersion())")
        // launchd 停止/重启宿主时发 SIGTERM。AppKit 默认直接退出、不走 applicationWillTerminate，
        // 核心与桌面服务子进程会成为无人管理的孤儿（2026-11-08 实机）。改为走正常退出流程。
        signal(SIGTERM, SIG_IGN)
        let termSource = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        termSource.setEventHandler {
            HostLogger.shared.log("收到 SIGTERM，正常退出并停止核心")
            NSApplication.shared.terminate(nil)
        }
        termSource.resume()
        terminationSignal = termSource
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: HostWindowLayout.defaultContentSize),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        // 设计稿是浅色工作台：固定浅色外观，避免跟随系统深色导致与效果图不一致。
        NSApplication.shared.appearance = NSAppearance(named: .aqua)
        window.title = L10n.t(.appName)
        window.isReleasedWhenClosed = false
        window.minSize = HostWindowLayout.minimumFrameSize
        window.titlebarSeparatorStyle = .none
        window.backgroundColor = Theme.Colors.pageBackground

        let controller = StatusPanelController(worker: worker, coreSupervisor: coreSupervisor)
        self.panelController = controller
        // 旧面板不再显示，但它的 viewDidLoad 负责读取配置并启动 5 秒定时器
        // （定时器里 CoreSupervisor.checkAndReconcile 负责启动核心、崩溃后重启）：必须加载。
        _ = controller.view  // 触发 viewDidLoad（loadViewIfNeeded 需要 macOS 14，设备目标是 12）

        let shell = makeShell(context: controller)
        window.contentViewController = shell

        let menu = NSMenu()
        let appMenu = NSMenu()
        appMenu.addItem(withTitle: L10n.t(.quitApp), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        let item = NSMenuItem()
        item.submenu = appMenu
        menu.addItem(item)
        NSApplication.shared.mainMenu = menu

        controller.onFirstWatch = { [weak window] in
            guard let win = window, win.isVisible, !win.isMiniaturized,
                  win.attachedSheet == nil, win.contentView?.inLiveResize != true else { return }
            win.miniaturize(nil)
        }
        self.window = window
        let dock = HostWindowDockController(window: window)
        self.windowDock = dock
        if !dock.snapNow() {
            window.center()
        }
        startReleaseChecks()
        window.makeKeyAndOrderFront(nil)
        NSApplication.shared.activate(ignoringOtherApps: true)
        dock.start()
        installMenuBar()

        // 尝试启动 worker 服务（若权限具备）
        let probe = readDesktopProbe()
        if probe.screen_recording_authorized && probe.accessibility_trusted {
            try? worker.start()
        }

        NotificationCenter.default.addObserver(self, selector: #selector(languageDidChange(_:)),
                                               name: L10n.didChangeNotification, object: nil)
    }

    private func installMenuBar() {
        let menuBar = HostMenuBarController()
        menuBar.isWindowVisible = { [weak self] in self?.isMainWindowShown ?? false }
        menuBar.isBotPaused = { [weak self] in self?.panelController?.isBotPaused ?? false }
        menuBar.isDockEnabled = { [weak self] in self?.windowDock?.isEnabled ?? false }
        menuBar.currentExecutionMode = { [weak self] in self?.panelController?.executionMode ?? "autonomous" }
        menuBar.onSelectExecutionMode = { [weak self] mode in self?.panelController?.setExecutionMode(mode) }
        menuBar.onToggleWindow = { [weak self] in self?.toggleMainWindowVisibility() }
        menuBar.onRefresh = { [weak self] in self?.panelController?.refresh() }
        menuBar.onTogglePause = { [weak self] in self?.panelController?.pauseResumeBot() }
        menuBar.onRestartDesktopService = { [weak self] in self?.panelController?.restartDesktopService() }
        menuBar.onToggleDock = { [weak self] in
            guard let dock = self?.windowDock else { return }
            dock.isEnabled = !dock.isEnabled
        }
        menuBar.onQuit = {
            NSApplication.shared.terminate(nil)
        }
        self.menuBarController = menuBar
    }

    private var isMainWindowShown: Bool {
        guard let window = window else { return false }
        return window.isVisible && !window.isMiniaturized
    }

    private func showMainWindow() {
        panelController?.onFirstWatch = nil
        guard let window = window else { return }
        if window.isMiniaturized {
            window.deminiaturize(nil)
        }
        window.makeKeyAndOrderFront(nil)
        NSApplication.shared.activate(ignoringOtherApps: true)
        _ = windowDock?.snapNow()
    }

    private func toggleMainWindowVisibility() {
        if isMainWindowShown {
            window?.orderOut(nil)
        } else {
            showMainWindow()
        }
    }

    /// 侧栏与页面集中在这里创建：切换语言后按当前语言重建一次，导航标题与页面文案一起更新。
    private func makeShell(context controller: StatusPanelController) -> ShellViewController {
        let shell = ShellViewController()
        let settingsPage = SettingsPageController(context: controller)
        settingsPage.onNavigateToUpdate = { [weak shell] in
            shell?.selectPage(id: "update")
        }

        shell.register(page: OverviewPageController(context: controller), id: "overview", title: L10n.t(.navOverview))
        shell.register(page: SessionsPageController(context: controller), id: "sessions", title: L10n.t(.navSessions))
        shell.register(page: ContactsPageController(context: controller), id: "contacts", title: L10n.t(.navContacts))
        let agents = BrainPageController(context: controller)
        agents.agentPanel.navigate = { [weak shell] id in shell?.selectPage(id: id) }
        shell.register(page: agents, id: "brain", title: L10n.t(.termPersona))
        shell.register(page: AgentLibraryPage(scope: .skills), id: "skills", title: L10n.t(.agentSkills))
        shell.register(page: ConnectorPageController(), id: "connectors", title: L10n.t(.agentLinks))
        shell.register(page: ModelPageController(context: controller), id: "model", title: L10n.t(.navModel))
        shell.register(page: McpPageController(context: controller), id: "mcp", title: L10n.t(.navMcp))
        shell.register(page: settingsPage, id: "settings", title: L10n.t(.navSettings))
        shell.register(page: LogsPageController(context: controller), id: "logs", title: L10n.t(.navLogs))
        shell.register(page: UpdatePageController(context: controller), id: "update", title: L10n.t(.navUpdate))
        return shell
    }

    @objc private func languageDidChange(_ notification: Notification) {
        guard let controller = panelController, let window = window else { return }
        let selected = (window.contentViewController as? ShellViewController)?.selectedPageID ?? "overview"
        window.title = L10n.t(.appName)
        NSApplication.shared.mainMenu?.items.first?.submenu?.items.first?.title = L10n.t(.quitApp)
        let replacement = makeShell(context: controller)
        replacement.selectPage(id: selected)
        window.contentViewController = replacement
    }

    // Closing the window must not stop the desktop service: a clean exit is not restarted by the LaunchAgent.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        panelController?.onFirstWatch = nil
        if !isMainWindowShown { showMainWindow() }
        return true
    }
    func applicationWillTerminate(_ notification: Notification) {
        HostLogger.shared.log("Wbot退出")
        windowDock?.stop()
        worker.stop()
        coreSupervisor.stopProcess()
    }
}

let delegate = HostAppDelegate()
let application = NSApplication.shared
application.setActivationPolicy(.regular)
application.delegate = delegate
application.run()
