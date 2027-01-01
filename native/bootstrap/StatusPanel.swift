// StatusPanel.swift: AppKit status panel, action triggers, and config form interface.
import Foundation
import AppKit

let hostStatusDidRefreshNotification = Notification.Name("WeChatHostStatusDidRefresh")

/// 一次异步状态采集的结果（后台采集，主线程应用并广播）。
public struct StatusRefreshPayload {
    public let items: [StatusItem]
    public let input: StatusInput

    public init(items: [StatusItem], input: StatusInput) {
        self.items = items
        self.input = input
    }
}

/// 状态面板异步操作的失败类型；供总览页恢复按钮并显示本地化反馈。
public enum StatusOperationFailure: Error, LocalizedError, Equatable {
    case busy
    case stale
    case unavailable
    case failed(String)

    public var errorDescription: String? {
        switch self {
        case .busy, .stale: return L10n.t(.actionBusy)
        case .unavailable: return L10n.t(.actionOperationFailed)
        case .failed(let message): return message
        }
    }
}

/// 显示当前运行 App 的构建信息；安装记录由更新读模型单独提供。
public func hostAppVersion() -> String {
    guard let info = Bundle.main.infoDictionary,
          let short = info["CFBundleShortVersionString"] as? String,
          !short.isEmpty else { return L10n.t(.uiStatusPanel049) }
    if let build = info["CFBundleVersion"] as? String,
       !build.isEmpty, build != "1" {
        return "\(short) (\(build))"
    }
    return short
}

public final class StatusPanelController: NSViewController {
    private let worker: SocketWorker
    private let coreSupervisor: CoreSupervisor
    private var timer: Timer?

    // UI Elements - Status
    private let statusStack = NSStackView()
    private var statusItemViews: [String: (dot: NSTextField, title: NSTextField, detail: NSTextField)] = [:]

    // UI Elements - Actions
    private let pauseResumeButton = NSButton()
    private let actionMessageLabel = NSTextField(labelWithString: "")

    // UI Elements - Config Form
    private let accountLabel = NSTextField(labelWithString: "-")
    private let backendLabel = NSTextField(labelWithString: "-")
    private let modelLabel = NSTextField(labelWithString: "-")
    private let keyStatusLabel = NSTextField(labelWithString: "-")

    private let allowlistField = NSTextField()
    private let ignorelistField = NSTextField()
    private let maxAttachmentField = NSTextField()
    private let maxRepliesField = NSTextField()
    private let cooldownField = NSTextField()
    private let quietSecField = NSTextField()
    private let maxSecField = NSTextField()
    private let contextMsgField = NSTextField()
    private let manageWindowCheck = NSButton(checkboxWithTitle: L10n.t(.manageWindow), target: nil, action: nil)
    private let brainModePopup = NSPopUpButton()
    private let brainTimeoutField = NSTextField()
    private let brainTimeoutActionPopup = NSPopUpButton()
    private let resumeHandoffButton = NSButton(title: L10n.t(.actionResumeAutoReply), target: nil, action: nil)
    /// Sessions the core marked as handed to a person (health.json sessions[*].state == "handoff").
    private var handoffSessionNames: [String] = []

    private let configErrorLabel = NSTextField(wrappingLabelWithString: "")
    private let configSaveButton = NSButton()

    private var currentConfigURL: URL?
    private var rawConfigDict: [String: Any] = [:]
    private var latestItems: [StatusItem] = []
    private var latestInput: StatusInput?
    var onFirstWatch: (() -> Void)?
    private var latestBotState: String?

    // 共享操作锁：刷新 / 暂停恢复 / 模式切换同一时间只允许一个操作，避免旧状态互相覆盖。
    private let operationLock = NSLock()
    private var operationSerial: UInt64 = 0
    private var activeOperationName: String?
    private var refreshGeneration: UInt64 = 0
    private var pauseGeneration: UInt64 = 0
    /// 测试隔离：替换状态目录与运行模式，不影响真实用户配置。
    var stateDirectoryOverride: URL?
    var executionModeOverride: String?
    private(set) var refreshInvocationCount = 0
    private(set) var autoReplyToggleInvocationCount = 0

    public var currentRawConfig: [String: Any] { rawConfigDict }
    /// 模型页（issue #2 AC10）保存时用来判断是否需要二次确认「重启后生效」。
    public var isBotRunning: Bool {
        if case .running = coreSupervisor.currentStatus { return true }
        return coreSupervisor.pythonLoadedChecker()
    }
    public var logDirectoryURL: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".wechat-rpa/logs", isDirectory: true)
    }

    init(worker: SocketWorker, coreSupervisor: CoreSupervisor = CoreSupervisor()) {
        self.worker = worker
        self.coreSupervisor = coreSupervisor
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        self.view = NSView(frame: NSRect(x: 0, y: 0, width: 720, height: 760))
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        setupUI()
        loadInitialConfig()
        refresh()

        // 5秒定时刷新
        timer = Timer.scheduledTimer(withTimeInterval: 5.0, repeats: true) { [weak self] _ in
            self?.refresh()
        }
    }

    deinit {
        timer?.invalidate()
    }

    private func setupUI() {
        let scrollView = NSScrollView(frame: view.bounds)
        scrollView.autoresizingMask = [.width, .height]
        scrollView.hasVerticalScroller = true
        scrollView.drawsBackground = false

        let mainStack = NSStackView()
        mainStack.orientation = .vertical
        mainStack.alignment = .leading
        mainStack.spacing = 16
        mainStack.translatesAutoresizingMaskIntoConstraints = false

        // 1. Title & Header
        let currentVersion = hostAppVersion()
        let headerBox = createSectionBox(title: L10n.t(.uiStatusPanel050, String(describing: currentVersion)))
        setupStatusSection(inside: headerBox)
        mainStack.addArrangedSubview(headerBox)

        // 2. One-click Actions
        let actionBox = createSectionBox(title: L10n.t(.legacyActions))
        setupActionSection(inside: actionBox)
        mainStack.addArrangedSubview(actionBox)

        // 3. Configuration Form
        let configBox = createSectionBox(title: L10n.t(.legacyConfig))
        setupConfigSection(inside: configBox)
        mainStack.addArrangedSubview(configBox)

        // The scroll document must be flipped (content starts at the top) and sized by its stack.
        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(mainStack)
        scrollView.documentView = document
        view.addSubview(scrollView)

        NSLayoutConstraint.activate([
            document.leadingAnchor.constraint(equalTo: scrollView.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scrollView.contentView.trailingAnchor),
            document.topAnchor.constraint(equalTo: scrollView.contentView.topAnchor),
            mainStack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 20),
            mainStack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -20),
            mainStack.topAnchor.constraint(equalTo: document.topAnchor, constant: 16),
            mainStack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -16),
            headerBox.widthAnchor.constraint(equalTo: mainStack.widthAnchor),
            actionBox.widthAnchor.constraint(equalTo: mainStack.widthAnchor),
            configBox.widthAnchor.constraint(equalTo: mainStack.widthAnchor)
        ])
    }

    private func createSectionBox(title: String) -> NSBox {
        let box = NSBox()
        box.title = title
        box.titleFont = NSFont.systemFont(ofSize: 14, weight: .bold)
        box.boxType = .primary
        box.translatesAutoresizingMaskIntoConstraints = false
        return box
    }

    /// Pins `content` inside the box with margins, so the box takes its height from the content.
    private func embed(_ content: NSView, in box: NSBox) {
        guard let holder = box.contentView else { return }
        content.translatesAutoresizingMaskIntoConstraints = false
        holder.addSubview(content)
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: holder.leadingAnchor, constant: 12),
            content.trailingAnchor.constraint(equalTo: holder.trailingAnchor, constant: -12),
            content.topAnchor.constraint(equalTo: holder.topAnchor, constant: 10),
            content.bottomAnchor.constraint(equalTo: holder.bottomAnchor, constant: -10)
        ])
    }

    @objc private func requestScreen() {
        // macOS shows the system prompt only once per app; afterwards open the settings pane directly.
        if !CGRequestScreenCaptureAccess() {
            openPrivacyPane("Privacy_ScreenCapture")
        }
        refresh()
    }

    @objc private func requestAccessibility() {
        if !AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary) {
            openPrivacyPane("Privacy_Accessibility")
        }
        refresh()
    }

    private func openPrivacyPane(_ anchor: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(anchor)") {
            NSWorkspace.shared.open(url)
        }
    }

    private func setupStatusSection(inside box: NSBox) {
        statusStack.orientation = .vertical
        statusStack.alignment = .leading
        statusStack.spacing = 8
        statusStack.translatesAutoresizingMaskIntoConstraints = false

        let keys = ["permissions", "desktop_service", "bot", "brain", "sessions", "wechat", "layout", "disk"]
        let titles = [
            "permissions": L10n.t(.uiStatusPanel051),
            "desktop_service": L10n.t(.itemDesktopService),
            "bot": L10n.t(.uiStatusPanel052),
            "sessions": L10n.t(.uiStatusPanel053),
            "wechat": L10n.t(.uiStatusPanel054),
            "layout": L10n.t(.uiStatusPanel055),
            "disk": L10n.t(.uiStatusPanel056),
            "brain": L10n.t(.uiStatusPanel057)
        ]

        for k in keys {
            let row = NSStackView()
            row.orientation = .horizontal
            row.alignment = .firstBaseline
            row.spacing = 8

            let dot = NSTextField(labelWithString: "●")
            dot.font = NSFont.systemFont(ofSize: 14)
            dot.textColor = .systemGray

            let tLabel = NSTextField(labelWithString: titles[k] ?? k)
            tLabel.font = NSFont.systemFont(ofSize: 12, weight: .semibold)
            tLabel.setContentHuggingPriority(.required, for: .horizontal)

            let dLabel = NSTextField(wrappingLabelWithString: L10n.t(.uiStatusPanel058))
            dLabel.font = NSFont.systemFont(ofSize: 12)
            dLabel.textColor = .secondaryLabelColor
            dLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            tLabel.widthAnchor.constraint(equalToConstant: 80).isActive = true

            row.addArrangedSubview(dot)
            row.addArrangedSubview(tLabel)
            row.addArrangedSubview(dLabel)
            statusStack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: statusStack.widthAnchor).isActive = true

            statusItemViews[k] = (dot: dot, title: tLabel, detail: dLabel)
        }

        let buttons = NSStackView(views: [
            NSButton(title: L10n.t(.uiStatusPanel059), target: self, action: #selector(refreshClicked)),
            NSButton(title: "请求屏幕录制权限", target: self, action: #selector(requestScreen)),
            NSButton(title: "请求辅助功能权限", target: self, action: #selector(requestAccessibility))
        ])
        buttons.orientation = .horizontal
        buttons.spacing = 8
        statusStack.addArrangedSubview(buttons)

        embed(statusStack, in: box)
    }

    private func setupActionSection(inside box: NSBox) {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false

        let row1 = NSStackView(views: [
            NSButton(title: L10n.t(.actionRestartDesktopService), target: self, action: #selector(handleRestartDesktopService)),
            NSButton(title: L10n.t(.actionRestartBot), target: self, action: #selector(handleRestartBot)),
            pauseResumeButton,
            NSButton(title: L10n.t(.actionRepositionWechat), target: self, action: #selector(handleRestoreWechatWindow))
        ])
        row1.orientation = .horizontal
        row1.spacing = 8

        pauseResumeButton.title = L10n.t(.uiStatusPanel060)
        pauseResumeButton.target = self
        pauseResumeButton.action = #selector(handleTogglePause)

        let row2 = NSStackView(views: [
            NSButton(title: L10n.t(.openAttachments), target: self, action: #selector(handleOpenAttachments)),
            NSButton(title: L10n.t(.openLogs), target: self, action: #selector(handleOpenLogs)),
            NSButton(title: L10n.t(.copyDiagnostics), target: self, action: #selector(handleCopyDiagnostics)),
            resumeHandoffButton
        ])
        resumeHandoffButton.target = self
        resumeHandoffButton.action = #selector(handleResumeHandoff)
        resumeHandoffButton.isEnabled = false
        row2.orientation = .horizontal
        row2.spacing = 8

        actionMessageLabel.font = NSFont.systemFont(ofSize: 11)
        actionMessageLabel.textColor = .systemBlue

        stack.addArrangedSubview(row1)
        stack.addArrangedSubview(row2)
        stack.addArrangedSubview(actionMessageLabel)

        embed(stack, in: box)
    }

    private func setupConfigSection(inside box: NSBox) {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false

        // Read-only info row
        let roRow = NSStackView(views: [
            NSTextField(labelWithString: L10n.t(.uiStatusPanel061)), accountLabel,
            NSTextField(labelWithString: L10n.t(.uiStatusPanel062)), backendLabel, modelLabel,
            NSTextField(labelWithString: L10n.t(.uiStatusPanel063)), keyStatusLabel
        ])
        roRow.orientation = .horizontal
        roRow.spacing = 8
        stack.addArrangedSubview(roRow)

        // Editable form grid
        for field in [allowlistField, ignorelistField, maxAttachmentField, maxRepliesField,
                      cooldownField, quietSecField, maxSecField, contextMsgField, brainTimeoutField] {
            field.preserveSingleLineHeight()
        }
        let grid = NSGridView(views: [
            [NSTextField(labelWithString: L10n.t(.allowlist)), allowlistField],
            [NSTextField(labelWithString: L10n.t(.ignorelist)), ignorelistField],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel064)), maxAttachmentField],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel065)), maxRepliesField],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel066)), cooldownField],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel067)), quietSecField],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel068)), maxSecField],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel069)), contextMsgField],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel070)), brainModePopup],
            [NSTextField(labelWithString: L10n.t(.uiStatusPanel071)), brainTimeoutField],
            [NSTextField(labelWithString: L10n.t(.timeoutAction)), brainTimeoutActionPopup]
        ])
        grid.rowSpacing = 6
        grid.columnSpacing = 10
        stack.addArrangedSubview(grid)
        stack.addArrangedSubview(manageWindowCheck)
        brainModePopup.addItems(withTitles: [L10n.t(.uiBrain071), L10n.t(.uiStatusPanel072)])
        brainTimeoutActionPopup.addItems(withTitles: [L10n.t(.skipTurn), L10n.t(.uiStatusPanel073), L10n.t(.actionHandoff)])
        brainTimeoutField.placeholderString = L10n.t(.uiStatusPanel074)

        configErrorLabel.font = NSFont.systemFont(ofSize: 11)
        configErrorLabel.textColor = .systemRed

        configSaveButton.title = L10n.t(.actionSaveConfig)
        configSaveButton.target = self
        configSaveButton.action = #selector(handleSaveConfig)

        let footerRow = NSStackView(views: [configSaveButton, configErrorLabel])
        footerRow.orientation = .horizontal
        footerRow.spacing = 10
        stack.addArrangedSubview(footerRow)

        // Empty fields keep the bot's own defaults (scripts/wechat_bot/service.py load_config).
        let defaults: [(NSTextField, String)] = [
            (maxAttachmentField, "50"), (maxRepliesField, "20"), (cooldownField, "15"),
            (quietSecField, "10"), (maxSecField, "60"), (contextMsgField, "5")
        ]
        for (field, value) in defaults { field.placeholderString = L10n.t(.defaultPlaceholder, String(describing: value)) }
        ignorelistField.placeholderString = L10n.t(.ignorePlaceholder)
        setConfigFormEnabled(false)

        embed(stack, in: box)
    }

    @objc private func refreshClicked() {
        refresh()
    }

    private func acquireOperation(_ name: String) -> UInt64? {
        operationLock.lock()
        defer { operationLock.unlock() }
        guard activeOperationName == nil else { return nil }
        operationSerial &+= 1
        activeOperationName = name
        return operationSerial
    }

    private func releaseOperation(_ token: UInt64) {
        operationLock.lock()
        defer { operationLock.unlock() }
        if operationSerial == token { activeOperationName = nil }
    }

    func activeOperationNameForTest() -> String? {
        operationLock.lock()
        defer { operationLock.unlock() }
        return activeOperationName
    }

    /// 同步刷新入口：保留给定时器、菜单栏与既有调用方。
    public func refresh() {
        guard let token = acquireOperation("refresh") else { return }
        defer { releaseOperation(token) }
        refreshInvocationCount += 1
        let granted = readDesktopProbe()
        if granted.screen_recording_authorized && granted.accessibility_trusted {
            try? worker.start()
        }
        coreSupervisor.checkAndReconcile()
        let (input, handoffNames) = collectStatusSnapshot()
        let items = evaluate(input)
        applyCollectedStatus(items: items, input: input, handoffNames: handoffNames)
    }

    /// 异步刷新入口：后台采集并评估，主线程应用结果并广播，不阻塞主线程。
    public func refreshAsync(completion: ((Result<StatusRefreshPayload, StatusOperationFailure>) -> Void)? = nil) {
        guard let token = acquireOperation("refresh") else {
            completion?(.failure(.busy))
            return
        }
        refreshInvocationCount += 1
        refreshGeneration &+= 1
        let generation = refreshGeneration
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            let granted = readDesktopProbe()
            if granted.screen_recording_authorized && granted.accessibility_trusted {
                try? self.worker.start()
            }
            self.coreSupervisor.checkAndReconcile()
            let (input, handoffNames) = self.collectStatusSnapshot()
            let items = evaluate(input)
            DispatchQueue.main.async {
                self.releaseOperation(token)
                guard generation == self.refreshGeneration else {
                    completion?(.failure(.stale))
                    return
                }
                self.applyCollectedStatus(items: items, input: input, handoffNames: handoffNames)
                completion?(.success(StatusRefreshPayload(items: items, input: input)))
            }
        }
    }

    /// 把一次采集结果应用到宿主状态 UI，并广播给总览/会话等页面。必须在主线程调用。
    private func applyCollectedStatus(items: [StatusItem], input: StatusInput, handoffNames: [String]) {
        handoffSessionNames = handoffNames
        resumeHandoffButton.isEnabled = !handoffNames.isEmpty
        latestItems = items
        latestInput = input
        latestBotState = input.bot.healthState
        let copilotReady = executionMode == "copilot" && latestBotState == "paused"
        if (latestBotState == "watching" || copilotReady), case .running = coreSupervisor.currentStatus, let notify = onFirstWatch {
            onFirstWatch = nil
            notify()
        }

        for item in items {
            guard let viewGroup = statusItemViews[item.key] else { continue }
            switch item.level {
            case .green:
                viewGroup.dot.textColor = .systemGreen
                viewGroup.dot.stringValue = "●"
            case .yellow:
                viewGroup.dot.textColor = .systemOrange
                viewGroup.dot.stringValue = "▲"
            case .red:
                viewGroup.dot.textColor = .systemRed
                viewGroup.dot.stringValue = "✖"
            }

            var text = item.reason
            if let fix = item.fix, !fix.isEmpty {
                text += L10n.t(.uiStatusPanel075, String(describing: fix))
            }
            viewGroup.detail.stringValue = text
        }

        if input.bot.healthState == "paused" {
            pauseResumeButton.title = L10n.t(.uiStatusPanel076)
        } else {
            pauseResumeButton.title = L10n.t(.uiStatusPanel060)
        }
        NotificationCenter.default.post(name: hostStatusDidRefreshNotification, object: self,
                                        userInfo: ["items": items, "input": input])
    }

    static func sessionHealth(_ snapshot: [String: Any]) -> SessionHealthInput {
        let state = snapshot["state"] as? String ?? "unknown"
        let manual = snapshot["handoff"] as? Bool ?? (state == "handoff")
        // The marker may already have been cleared since the last capture.
        let stale = !manual && state == "handoff"
        return SessionHealthInput(state: stale ? "pending" : state,
                                  reason: stale ? nil : snapshot["reason"] as? String,
                                  code: stale ? nil : snapshot["code"] as? String,
                                  handoff: manual)
    }

    private func collectStatusInput() -> StatusInput {
        let (input, handoffNames) = collectStatusSnapshot()
        handoffSessionNames = handoffNames
        resumeHandoffButton.isEnabled = !handoffNames.isEmpty
        return input
    }

    /// 纯采集/评估快照（可在后台调用）：不直接修改 AppKit 控件，UI 更新由调用方回到主线程完成。
    private func collectStatusSnapshot() -> (input: StatusInput, handoffNames: [String]) {
        let probe = readDesktopProbe()

        // 1. Permissions
        // 核心在附件因文件夹权限失败时写这个标记，权限恢复后自动删除
        let folderMarker = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".wechat-rpa/folder-permission-needed.json")
        var folderBlocked: String? = nil
        if let data = try? Data(contentsOf: folderMarker),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            folderBlocked = (obj["detail"] as? String) ?? "unknown"
        }
        let perm = PermissionsInput(
            screenRecordingAuthorized: probe.screen_recording_authorized,
            accessibilityTrusted: probe.accessibility_trusted,
            folderPermissionBlocked: folderBlocked
        )

        // 2. Desktop Service
        var svcStatus = "stopped"
        var svcPid: Int32? = nil
        var stoppedReason: String? = nil
        switch worker.status {
        case .running(let pid):
            svcStatus = "running"
            svcPid = pid
        case .restarting(let at):
            svcStatus = "restarting"
            stoppedReason = L10n.t(.uiStatusPanel077, String(describing: Int(at.timeIntervalSince1970)))
        case .stopped(let reason):
            svcStatus = "stopped"
            stoppedReason = reason
        case .idle:
            svcStatus = "idle"
        }
        let sockPath = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".wechat-rpa/worker.sock").path
        let sockExists = FileManager.default.fileExists(atPath: sockPath)
        let desktopSvc = DesktopServiceInput(
            socketExists: sockExists,
            status: svcStatus,
            pid: svcPid,
            stoppedReason: stoppedReason
        )

        // 3. Bot & Health
        let stateDir = effectiveStateDir()

        let healthFile = stateDir.appendingPathComponent("health.json")
        var healthState: String? = nil
        var healthReason: String? = nil
        var healthUpdated: Double? = nil
        var sessionsInput: [String: SessionHealthInput] = [:]

        if FileManager.default.fileExists(atPath: healthFile.path),
           let hData = try? Data(contentsOf: healthFile),
           let hObj = try? JSONSerialization.jsonObject(with: hData, options: []) as? [String: Any] {
            healthState = hObj["state"] as? String
            healthReason = hObj["reason"] as? String
            healthUpdated = hObj["updated_at"] as? Double
            if let sessObj = hObj["sessions"] as? [String: [String: Any]] {
                for (name, sDict) in sessObj {
                    sessionsInput[name] = Self.sessionHealth(sDict)
                }
            }
        }

        // admin-pause.json 是本地手动暂停的权威状态：核心可能还没把 health.json 更新到 paused，
        // 或刚删除标记后 health 仍短暂为 paused(admin_pause)。这里按实际状态归一化，避免按钮/状态回跳。
        let pauseMarker = Self.pauseMarkerActive(at: stateDir)
        if pauseMarker {
            healthState = "paused"
            healthReason = "admin_pause"
        } else if healthState == "paused" && healthReason == "admin_pause" {
            healthState = "watching"
            healthReason = nil
        }

        var brainInput: BrainInput? = nil
        if let hData = try? Data(contentsOf: healthFile),
           let hObj = try? JSONSerialization.jsonObject(with: hData, options: []) as? [String: Any],
           let b = hObj["brain"] as? [String: Any] {
            brainInput = BrainInput(mode: b["mode"] as? String ?? "builtin",
                                    pending: b["pending"] as? Int,
                                    lastPollAt: b["last_poll_at"] as? Double,
                                    now: Date().timeIntervalSince1970)
        }
        let handoffNames = sessionsInput.filter { $0.value.handoff == true }.map { $0.key }.sorted()

        let coreEnabled = FileManager.default.fileExists(atPath: coreSupervisor.coreEnabledURL.path)
        let pyLoaded = coreSupervisor.pythonLoadedChecker()
        let coreSt = coreSupervisor.currentStatus
        var corePid: Int32? = nil
        var coreReason: String? = nil
        if case .running(let pid) = coreSt {
            corePid = pid
        } else if case .restarting(let at) = coreSt {
            coreReason = L10n.t(.uiStatusPanel077, String(describing: Int(at.timeIntervalSince1970)))
        }

        let botInput = BotInput(
            launchdLoaded: pyLoaded,
            healthState: healthState,
            healthReason: healthReason,
            healthUpdatedAt: healthUpdated,
            now: Date().timeIntervalSince1970,
            coreEnabled: coreEnabled,
            coreStatus: coreSt.rawStatusString,
            corePid: corePid,
            coreStoppedReason: coreReason
        )

        // 4. WeChat
        let isRunning = probe.wechat_process_count > 0
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: "com.tencent.xinWeChat")
        let wechatPID = apps.first?.processIdentifier
        var mainRect: RectPayload? = nil
        let windowTuples = probe.wechat_windows.map {
            (bounds: CGRect(x: $0.bounds.x, y: $0.bounds.y, width: $0.bounds.width, height: $0.bounds.height),
             onScreen: $0.on_screen)
        }
        if let chosen = selectMainWindowBounds(windowTuples) {
            mainRect = RectPayload(x: chosen.origin.x, y: chosen.origin.y,
                                   width: chosen.width, height: chosen.height)
        }


        let rawWinList = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        let rawCodables = rawWinList.map { dict -> [String: AnyCodable] in
            var res: [String: AnyCodable] = [:]
            for (k, v) in dict { res[k] = AnyCodable(v) }
            return res
        }

        let wechatInput = WechatInput(
            isRunning: isRunning,
            version: nil,
            pid: wechatPID,
            mainBounds: mainRect,
            rawWindows: rawCodables,
            focusedIdentifier: nil
        )

        // 5. Layout
        let layoutDir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".wechat-rpa/layout", isDirectory: true)
        let layoutFiles = (try? FileManager.default.contentsOfDirectory(atPath: layoutDir.path)) ?? []
        let layoutExists = !layoutFiles.filter { $0.hasPrefix("wechat-") && $0.hasSuffix(".json") }.isEmpty
        let layoutInput = LayoutInput(layoutExists: layoutExists)

        // 6. Disk
        var freeBytes: Int64 = 100 * 1024 * 1024 * 1024
        if let attrs = try? FileManager.default.attributesOfFileSystem(forPath: stateDir.path),
           let freeNum = attrs[.systemFreeSize] as? NSNumber {
            freeBytes = freeNum.int64Value
        }
        let diskInput = DiskInput(freeBytes: freeBytes, attachmentBytes: 0)

        let input = StatusInput(
            permissions: perm,
            desktopService: desktopSvc,
            bot: botInput,
            sessions: sessionsInput,
            wechat: wechatInput,
            layout: layoutInput,
            disk: diskInput,
            brain: brainInput
        )
        return (input, handoffNames)
    }

    private func getConfigURL() -> URL {
        return FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".WeChatRPABot/config.json")
    }

    private func effectiveStateDir() -> URL {
        if let override = stateDirectoryOverride { return override }
        let configPath = getConfigURL()
        if FileManager.default.fileExists(atPath: configPath.path),
           let cfgData = try? Data(contentsOf: configPath),
           let cfgObj = try? JSONSerialization.jsonObject(with: cfgData, options: []) as? [String: Any],
           let custom = cfgObj["state_dir"] as? String {
            return URL(fileURLWithPath: custom)
        }
        return FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/WeChatRPABot", isDirectory: true)
    }

    private func getStateDir() -> URL {
        if let override = stateDirectoryOverride { return override }
        if let custom = rawConfigDict["state_dir"] as? String {
            return URL(fileURLWithPath: custom)
        }
        return effectiveStateDir()
    }

    static func pauseMarkerActive(at stateDir: URL) -> Bool {
        FileManager.default.fileExists(atPath: stateDir.appendingPathComponent("admin-pause.json").path)
    }

    /// 从 health.json 与 admin-pause.json 计算“最新确认”的自动回复暂停状态。
    static func effectiveAutoReplyPaused(healthState: String?, healthReason: String?, pauseMarker: Bool) -> Bool {
        if pauseMarker { return true }
        if healthState == "paused" && healthReason != "admin_pause" { return true }
        return false
    }

    /// 轻量同步读取最新确认状态（只读小文件），供总览页在点击时决定动作与进行中文案。
    public func freshAutoReplyPausedState() -> Bool {
        let stateDir = getStateDir()
        let marker = Self.pauseMarkerActive(at: stateDir)
        let healthFile = stateDir.appendingPathComponent("health.json")
        var healthState: String? = nil
        var healthReason: String? = nil
        if let hData = try? Data(contentsOf: healthFile),
           let hObj = try? JSONSerialization.jsonObject(with: hData, options: []) as? [String: Any] {
            healthState = hObj["state"] as? String
            healthReason = hObj["reason"] as? String
        }
        return Self.effectiveAutoReplyPaused(healthState: healthState, healthReason: healthReason, pauseMarker: marker)
    }

    private func loadInitialConfig() {
        let url = getConfigURL()
        currentConfigURL = url
        guard FileManager.default.fileExists(atPath: url.path),
              let data = try? Data(contentsOf: url),
              let json = try? JSONSerialization.jsonObject(with: data, options: []) as? [String: Any] else {
            setConfigFormEnabled(false)
            configErrorLabel.stringValue = L10n.t(.uiStatusPanel078, String(describing: url.path))
            return
        }
        self.rawConfigDict = json
        populateConfigUI(json)
        setConfigFormEnabled(true)
        configErrorLabel.stringValue = ""
    }

    private func setConfigFormEnabled(_ enabled: Bool) {
        for field in [allowlistField, ignorelistField, maxAttachmentField, maxRepliesField,
                      cooldownField, quietSecField, maxSecField, contextMsgField] {
            field.isEnabled = enabled
        }
        manageWindowCheck.isEnabled = enabled
        brainModePopup.isEnabled = enabled
        brainTimeoutField.isEnabled = enabled
        brainTimeoutActionPopup.isEnabled = enabled
        configSaveButton.isEnabled = enabled
    }

    private func populateConfigUI(_ raw: [String: Any]) {
        let masked = ConfigFormLogic.maskConfig(raw)
        accountLabel.stringValue = masked["account_id"] as? String ?? "-"
        backendLabel.stringValue = masked["model_backend"] as? String ?? "-"
        modelLabel.stringValue = masked["model_name"] as? String ?? "-"
        keyStatusLabel.stringValue = masked["api_key_status"] as? String ?? L10n.t(.modelUnconfigured)

        let editable = masked["editable"] as? [String: Any] ?? [:]
        if let allow = editable["allowlist"] as? [[String: Any]] {
            allowlistField.stringValue = ConfigFormLogic.formatContactText(allow)
        } else if let allowArr = editable["allowlist"] {
            allowlistField.stringValue = formatListOrString(allowArr)
        }

        if let ignore = editable["ignorelist"] as? [[String: Any]] {
            ignorelistField.stringValue = ConfigFormLogic.formatContactText(ignore)
        } else if let ignoreArr = editable["ignorelist"] {
            ignorelistField.stringValue = formatListOrString(ignoreArr)
        }

        if let att = editable["max_attachment_mb"] {
            maxAttachmentField.stringValue = "\(att)"
        }
        if let rep = editable["max_replies_per_hour"] {
            maxRepliesField.stringValue = "\(rep)"
        }
        if let cd = editable["cooldown_seconds"] {
            cooldownField.stringValue = "\(cd)"
        }
        if let tq = editable["turn_quiet_seconds"] {
            quietSecField.stringValue = "\(tq)"
        }
        if let tm = editable["turn_max_seconds"] {
            maxSecField.stringValue = "\(tm)"
        }
        if let cm = editable["context_messages"] {
            contextMsgField.stringValue = "\(cm)"
        }
        // The bot defaults manage_window to true when the key is absent.
        let mw = editable["manage_window"] as? Bool ?? true
        manageWindowCheck.state = mw ? .on : .off
        let brain = editable["brain"] as? [String: Any] ?? [:]
        brainModePopup.selectItem(at: (brain["mode"] as? String) == "external" ? 1 : 0)
        let ext = brain["external"] as? [String: Any] ?? [:]
        brainTimeoutField.stringValue = (ext["timeout_seconds"]).map { "\($0)" } ?? ""
        brainTimeoutActionPopup.selectItem(at: ["skip", "builtin", "handoff"].firstIndex(of: ext["timeout_action"] as? String ?? "skip") ?? 0)
    }

    private func formatListOrString(_ val: Any) -> String {
        if let arr = val as? [Any] {
            if let dicts = arr as? [[String: Any]] {
                let recips = dicts.compactMap { $0["recipient"] as? String }
                return recips.joined(separator: ", ")
            }
            let strs = arr.map { "\($0)" }
            return strs.joined(separator: ", ")
        }
        return "\(val)"
    }

    // --- Action Handlers ---

    private func confirmIfSending(actionName: String) -> Bool {
        if latestBotState == "sending" {
            let alert = NSAlert()
            alert.messageText = L10n.t(.uiStatusPanel079)
            alert.informativeText = L10n.t(.uiStatusPanel080, String(describing: actionName))
            alert.addButton(withTitle: L10n.t(.continueAction, String(describing: actionName)))
            alert.addButton(withTitle: L10n.t(.cancel))
            return alert.runModal() == .alertFirstButtonReturn
        }
        return true
    }

    @objc private func handleRestartDesktopService() {
        actionMessageLabel.stringValue = L10n.t(.uiStatusPanel081)
        let ok = HostActions.restartDesktopService(worker: worker, healthState: latestBotState) { [weak self] in
            return self?.confirmIfSending(actionName: L10n.t(.actionRestartDesktopService)) ?? false
        }
        if ok {
            actionMessageLabel.stringValue = L10n.t(.uiStatusPanel082)
        } else {
            actionMessageLabel.stringValue = L10n.t(.actionCancelled)
        }
        refresh()
    }

    /// The Rust core is supervised in-process: restart it the same way as 「重启机器人」 (a planned
    /// stop, not counted as a crash). The legacy launchd label `local.wechat-rpa.bot` no longer
    /// exists, so kickstarting it left saved settings without effect.
    fileprivate func restartCoreForConfig() throws {
        guard FileManager.default.fileExists(atPath: coreSupervisor.coreEnabledURL.path) else {
            try ConfigFormLogic.defaultReloadBot()
            return
        }
        let supervisor = coreSupervisor
        DispatchQueue.global(qos: .userInitiated).async {
            supervisor.reset()
            supervisor.stopProcess()
            supervisor.checkAndReconcile()
        }
    }

    @objc private func handleRestartBot() {
        actionMessageLabel.stringValue = L10n.t(.uiStatusPanel083)
        if FileManager.default.fileExists(atPath: coreSupervisor.coreEnabledURL.path) {
            coreSupervisor.reset()
            coreSupervisor.stopProcess()
            coreSupervisor.checkAndReconcile()
            actionMessageLabel.stringValue = L10n.t(.uiStatusPanel084)
            refresh()
            return
        }
        do {
            let ok = try HostActions.restartBot(healthState: latestBotState, confirmHandler: { [weak self] in
                return self?.confirmIfSending(actionName: L10n.t(.actionRestartBot)) ?? false
            })
            if ok {
                actionMessageLabel.stringValue = L10n.t(.uiStatusPanel085)
            } else {
                actionMessageLabel.stringValue = L10n.t(.actionCancelled)
            }
        } catch {
            actionMessageLabel.stringValue = L10n.t(.uiStatusPanel086, String(describing: error.localizedDescription))
        }
        refresh()
    }

    @objc private func handleTogglePause() {
        if executionMode == "copilot" {
            return
        }
        toggleAutoReplyAsync { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .success(let paused):
                self.actionMessageLabel.stringValue = L10n.t(paused ? .uiStatusPanel088 : .uiStatusPanel087)
            case .failure(let error):
                self.actionMessageLabel.stringValue = L10n.t(.uiStatusPanel089, error.localizedDescription)
            }
        }
    }

    /// 异步暂停/恢复自动回复：后台从最新确认状态计算动作并执行 + 校验，主线程应用结果。
    public func toggleAutoReplyAsync(completion: @escaping (Result<Bool, StatusOperationFailure>) -> Void) {
        guard executionMode != "copilot" else {
            completion(.failure(.unavailable))
            return
        }
        guard let token = acquireOperation("autoReply") else {
            completion(.failure(.busy))
            return
        }
        autoReplyToggleInvocationCount += 1
        pauseGeneration &+= 1
        let generation = pauseGeneration
        let stateDir = getStateDir()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            let result = self.performAutoReplyToggle(stateDir: stateDir)
            DispatchQueue.main.async {
                self.releaseOperation(token)
                guard generation == self.pauseGeneration else {
                    completion(.failure(.stale))
                    return
                }
                switch result {
                case .success(let paused):
                    self.latestBotState = paused ? "paused" : "watching"
                    if var input = self.latestInput {
                        input.bot.healthState = paused ? "paused" : "watching"
                        input.bot.healthReason = paused ? "admin_pause" : nil
                        self.applyCollectedStatus(items: evaluate(input), input: input, handoffNames: self.handoffSessionNames)
                    } else {
                        self.pauseResumeButton.title = paused ? L10n.t(.uiStatusPanel076) : L10n.t(.uiStatusPanel060)
                    }
                    completion(.success(paused))
                case .failure(let error):
                    completion(.failure(error))
                }
            }
        }
    }

    /// 后台执行：用最新确认状态决定暂停还是恢复；执行后校验 admin-pause.json / 健康状态。
    private func performAutoReplyToggle(stateDir: URL) -> Result<Bool, StatusOperationFailure> {
        let resuming = freshAutoReplyPausedState()
        do {
            if resuming {
                try HostActions.resumeBot(stateDir: stateDir)
                guard !Self.pauseMarkerActive(at: stateDir), !freshAutoReplyPausedState() else {
                    return .failure(.failed(L10n.t(.actionResumeFailed)))
                }
                return .success(false)
            } else {
                try HostActions.pauseBot(stateDir: stateDir)
                guard Self.pauseMarkerActive(at: stateDir), freshAutoReplyPausedState() else {
                    return .failure(.failed(L10n.t(.actionPauseFailed)))
                }
                return .success(true)
            }
        } catch {
            return .failure(.failed(L10n.t(resuming ? .actionResumeFailed : .actionPauseFailed)))
        }
    }

    /// Hands the listed sessions back to automatic replies through `wechat-mcp control resume-session`
    /// (the running core is told over core.sock; without a core the handoff marker file is removed).
    @objc private func handleResumeHandoff() {
        let names = handoffSessionNames
        guard !names.isEmpty else { return }
        let bin = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".wechat-rpa/bin/wechat-mcp")
        let config = getConfigURL().path
        actionMessageLabel.stringValue = L10n.t(.uiStatusPanel090, String(describing: names.joined(separator: "、")))
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var failed: [String] = []
            for name in names {
                let process = Process()
                process.executableURL = bin
                process.arguments = ["control", "resume-session", name, "--config", config]
                var env = ProcessInfo.processInfo.environment
                env["LANG"] = "en_US.UTF-8"; env["LC_ALL"] = "en_US.UTF-8"
                process.environment = env
                do { try process.run(); process.waitUntilExit() } catch { failed.append(name); continue }
                if process.terminationStatus != 0 { failed.append(name) }
            }
            DispatchQueue.main.async {
                self?.actionMessageLabel.stringValue = failed.isEmpty ? L10n.t(.uiStatusPanel091) : L10n.t(.uiStatusPanel092, String(describing: failed.joined(separator: "、")))
                self?.refresh()
            }
        }
    }

    @objc private func handleRestoreWechatWindow() {
        do {
            try HostActions.restoreWechatWindow(wechatPID: nil)
            actionMessageLabel.stringValue = L10n.t(.uiStatusPanel093)
        } catch {
            actionMessageLabel.stringValue = error.localizedDescription
        }
        refresh()
    }

    @objc private func handleOpenAttachments() {
        let stateDir = getStateDir()
        let attDir = stateDir.appendingPathComponent("attachments", isDirectory: true)
        HostActions.openFolder(attDir)
    }

    @objc private func handleOpenLogs() {
        let logsDir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".wechat-rpa/logs", isDirectory: true)
        HostActions.openFolder(logsDir)
    }

    @objc private func handleCopyDiagnostics() {
        let text = generateDiagnostics(items: latestItems, appVersion: hostAppVersion())
        HostActions.copyDiagnostics(text)
        actionMessageLabel.stringValue = L10n.t(.copiedDiagnostics)
    }

    @objc private func handleSaveConfig() {
        configErrorLabel.stringValue = ""
        actionMessageLabel.stringValue = L10n.t(.uiStatusPanel094)

        guard let targetURL = currentConfigURL else {
            configErrorLabel.stringValue = L10n.t(.uiStatusPanel095)
            return
        }

        var formInputs: [String: Any] = [:]
        formInputs["allowlist"] = allowlistField.stringValue
        formInputs["ignorelist"] = ignorelistField.stringValue
        formInputs["max_attachment_mb"] = maxAttachmentField.stringValue
        formInputs["max_replies_per_hour"] = maxRepliesField.stringValue
        formInputs["cooldown_seconds"] = cooldownField.stringValue
        formInputs["turn_quiet_seconds"] = quietSecField.stringValue
        formInputs["turn_max_seconds"] = maxSecField.stringValue
        formInputs["context_messages"] = contextMsgField.stringValue
        formInputs["manage_window"] = (manageWindowCheck.state == .on)
        formInputs["brain_mode"] = brainModePopup.indexOfSelectedItem == 1 ? "external" : "builtin"
        if brainModePopup.indexOfSelectedItem == 1 {
            formInputs["brain_timeout_seconds"] = brainTimeoutField.stringValue
            formInputs["brain_timeout_action"] = ["skip", "builtin", "handoff"][max(0, brainTimeoutActionPopup.indexOfSelectedItem)]
        }

        let newConfig: [String: Any]
        do {
            newConfig = try ConfigFormLogic.buildUpdatedConfig(original: rawConfigDict, formInputs: formInputs)
        } catch {
            configErrorLabel.stringValue = L10n.t(.uiStatusPanel096, String(describing: error.localizedDescription))
            actionMessageLabel.stringValue = L10n.t(.saveRejected)
            return
        }

        do {
            let data = try JSONSerialization.data(withJSONObject: newConfig, options: [.prettyPrinted])
            try ConfigFormLogic.saveConfig(
                targetPath: targetURL,
                newConfigData: data,
                checker: ConfigFormLogic.defaultCheckConfig,
                reloader: { [weak self] in try self?.restartCoreForConfig() }
            )
            rawConfigDict = newConfig
            actionMessageLabel.stringValue = L10n.t(.uiStatusPanel097)
            configErrorLabel.stringValue = ""
            refresh()
        } catch {
            configErrorLabel.stringValue = L10n.t(.saveFailed, String(describing: error.localizedDescription))
            actionMessageLabel.stringValue = L10n.t(.saveRejected)
        }
    }

    public func collectLatestStatus() -> ([StatusItem], StatusInput) {
        let input = collectStatusInput()
        let items = evaluate(input)
        latestItems = items
        latestInput = input
        latestBotState = input.bot.healthState
        return (items, input)
    }

    /// Current execution mode persisted in config.json: autonomous (全自动) or copilot (销售助手).
    public var executionMode: String {
        if let override = executionModeOverride { return override }
        return (rawConfigDict["execution_mode"] as? String) ?? "autonomous"
    }

    /// Switch between autonomous and sales-assistant mode, then restart the core so it
    /// starts or stops the docked wechat_copilot panel. Shares the operation lock with
    /// refresh and pause/resume so concurrent actions cannot race on stale state.
    @discardableResult
    public func setExecutionMode(_ mode: String) -> Bool {
        let normalized = (mode == "copilot") ? "copilot" : "autonomous"
        guard let token = acquireOperation("mode") else {
            actionMessageLabel.stringValue = L10n.t(.actionBusy)
            return false
        }
        var ok = true
        var newConfig = rawConfigDict
        newConfig["execution_mode"] = normalized
        do {
            try persistConfig(newConfig, restartCore: true)
            actionMessageLabel.stringValue = normalized == "copilot"
                ? "已切换到销售助手模式：自动回复暂停，右侧面板将在核心重启后出现。"
                : "已切换到全自动模式：自动回复恢复，销售助手面板将关闭。"
            if normalized == "copilot" {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
                    guard let window = NSApp.windows.first(where: {
                        $0.isVisible && !$0.isMiniaturized && $0.styleMask.contains(.titled)
                    }) else { return }
                    if window.attachedSheet == nil {
                        window.miniaturize(nil)
                    }
                }
            }
        } catch {
            actionMessageLabel.stringValue = "切换运行模式失败：\(error.localizedDescription)"
            ok = false
        }
        releaseOperation(token)
        refresh()
        return ok
    }

    /// Whether the latest observed bot health is the manually paused state.
    public var isBotPaused: Bool {
        return latestBotState == "paused" && executionMode != "copilot"
    }

    public func pauseResumeBot() {
        handleTogglePause()
    }

    public func restartDesktopService() {
        handleRestartDesktopService()
    }

    public func restartBot() {
        handleRestartBot()
    }

    public func repositionWechat() {
        handleRestoreWechatWindow()
    }

    public func resumeHandoff(sessionName: String? = nil) {
        if let name = sessionName {
            handoffSessionNames = [name]
        }
        handleResumeHandoff()
    }

    public func openAttachments() {
        handleOpenAttachments()
    }

    public func openLogs() {
        handleOpenLogs()
    }

    public func copyDiagnostics() {
        handleCopyDiagnostics()
    }

    func mayReferenceModelKey(_ path: String) -> Bool {
        guard let url = currentConfigURL else { return false }
        guard let data = try? Data(contentsOf: url),
              let config = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return true }
        let library = ModelLibrary(config)
        return library.primary.apiKeyFile == path || library.profiles.contains { $0.draft.apiKeyFile == path }
    }

    /// Saves the config; `restartCore` restarts serve-core so settings read only at start (brain,
    /// open_api, pacing) take effect. Allowlist edits are re-read live and need no restart.
    public func persistConfig(_ newConfig: [String: Any], restartCore: Bool = true) throws {
        guard let targetURL = currentConfigURL else {
            throw ConfigFormError.writeFailed(L10n.t(.uiStatusPanel095))
        }
        let data = try JSONSerialization.data(withJSONObject: newConfig, options: [.prettyPrinted])
        try ConfigFormLogic.saveConfig(
            targetPath: targetURL,
            newConfigData: data,
            checker: ConfigFormLogic.defaultCheckConfig,
            reloader: restartCore ? { [weak self] in try self?.restartCoreForConfig() } : nil
        )
        rawConfigDict = newConfig
        refresh()
    }
}

/// A document view whose origin is the top-left corner, so scrolled content starts at the top.
public class FlippedView: NSView {
    public override var isFlipped: Bool { true }
}
