// OverviewPage.swift: System status overview with actionable diagnose items.
// 视觉对齐 docs/design/current-pages-v1/01-overview.png：浅色页面 + 三张指标卡 + 系统检查卡片。
// 页标题由 Shell 统一渲染，本页内容从标题下方开始。
import Foundation
import AppKit

public final class OverviewPageController: NSViewController, ShellPageActionProviding {
    private let context: StatusPanelController
    /// 只读「今日已发送」统计（issue #2 AC4 / T2）。底层拿不到时保持「—」，不编造数字。
    private let sessionData = SessionDataClient()

    // 三张指标卡：标题 次要色在上，数值 在下（效果图）。
    private let todayValueLabel = NSTextField(labelWithString: "—")
    private let activeSessionsValueLabel = NSTextField(labelWithString: "—")
    private let pendingHandoffValueLabel = NSTextField(labelWithString: "—")
    private let footnoteLabel = ThemePageStyle.caption(L10n.t(.sentNotDelivered))

    // 顶部操作按钮（与 Shell 页标题同一视觉层级，右对齐排在本页第一行）。
    // 统一使用带 hover / pressed / disabled 视觉的 ThemeSecondaryButton，不再维护页面私有按钮。
    private let recheckButton = ThemeSecondaryButton(
        title: L10n.t(.actionRecheck),
        minimumHeight: 32,
        horizontalPadding: 24,
        fontSize: 12
    )
    private let pauseResumeButton = ThemeSecondaryButton(
        title: L10n.t(.actionPauseAutoReply),
        minimumHeight: 32,
        horizontalPadding: 24,
        fontSize: 12
    )
    private let modeControl = ExecutionModeSwitchView()

    // 诊断行容器（行间用 1px 分隔线）。
    private let itemsStack = NSStackView()
    /// 顶部操作行容器：无 Shell 的单页测试仍保留；接入 Shell 时按钮交给标题行，容器塌陷为 0 高。
    private let headerRow = NSStackView()
    /// 操作完成/失败的简短反馈（自动隐藏）。
    private let feedbackLabel = NSTextField(labelWithString: "")

    // 异步操作与进行中锁：同一时间只允许一个重新检查、一个暂停/恢复操作；
    // 请求代号用于忽略过期回调。
    private var recheckInFlight = false
    private var pauseInFlight = false
    private var recheckRequestID: UInt64 = 0
    private var pauseRequestID: UInt64 = 0
    private var isPausedState = false
    private var feedbackResetWorkItem: DispatchWorkItem?
    private(set) var recheckTriggerCount = 0
    private(set) var pauseTriggerCount = 0


    public init(context: StatusPanelController) {
        self.context = context
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        self.view = NSView(frame: NSRect(x: 0, y: 0, width: 700, height: 720))
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        setupUI()
        NotificationCenter.default.addObserver(self, selector: #selector(hostStatusRefreshed(_:)),
                                               name: hostStatusDidRefreshNotification, object: context)
        refreshData()
    }

    deinit { NotificationCenter.default.removeObserver(self) }

    public override func viewWillAppear() {
        super.viewWillAppear()
        refreshData()
    }

    @objc private func hostStatusRefreshed(_ notification: Notification) {
        guard view.window != nil,
              let input = notification.userInfo?["input"] as? StatusInput,
              let items = notification.userInfo?["items"] as? [StatusItem] else { return }
        applyStatus(items: items, input: input)
    }

    private func setupUI() {
        let scrollView = NSScrollView(frame: view.bounds)
        scrollView.autoresizingMask = [.width, .height]
        scrollView.hasVerticalScroller = true
        scrollView.drawsBackground = false

        let mainStack = NSStackView()
        mainStack.orientation = .vertical
        mainStack.alignment = .leading
        mainStack.spacing = ThemePageStyle.cardSpacing
        mainStack.translatesAutoresizingMaskIntoConstraints = false

        // 1. 顶部操作行：无 Shell 时右对齐显示；接入 Shell 时按钮被移到页标题行（见 shellPageActionViews）。
        headerRow.orientation = .horizontal
        headerRow.alignment = .centerY
        headerRow.spacing = 12
        let headerSpacer = NSView()
        headerSpacer.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        headerSpacer.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        recheckButton.target = self
        recheckButton.action = #selector(handleRecheck)
        recheckButton.identifier = NSUserInterfaceItemIdentifier("overview.recheck")
        recheckButton.toolTip = L10n.t(.actionRecheck)
        recheckButton.setAccessibilityLabel(L10n.t(.actionRecheck))
        pauseResumeButton.target = self
        pauseResumeButton.action = #selector(handlePauseResume)
        pauseResumeButton.identifier = NSUserInterfaceItemIdentifier("overview.pauseResume")
        pauseResumeButton.toolTip = L10n.t(.actionPauseAutoReply)
        pauseResumeButton.setAccessibilityLabel(L10n.t(.actionPauseAutoReply))
        modeControl.onSelect = { [weak self] mode in
            self?.handleModeSelect(mode)
        }
        modeControl.toolTip = "全自动：自动回复客户；销售助手：暂停自动回复并在微信窗口右侧显示副驾面板（仅填充不代发）"
        modeControl.setContentHuggingPriority(.required, for: .horizontal)
        modeControl.setContentCompressionResistancePriority(.required, for: .horizontal)
        headerRow.addArrangedSubview(headerSpacer)
        headerRow.addArrangedSubview(modeControl)
        headerRow.addArrangedSubview(recheckButton)
        headerRow.addArrangedSubview(pauseResumeButton)
        mainStack.addArrangedSubview(headerRow)

        feedbackLabel.identifier = NSUserInterfaceItemIdentifier("overview.actionFeedback")
        feedbackLabel.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        feedbackLabel.textColor = Theme.Colors.textSecondary
        feedbackLabel.isHidden = true
        mainStack.addArrangedSubview(feedbackLabel)

        // 2. 三张并排指标卡（等宽）。
        let metricsRow = NSStackView()
        metricsRow.orientation = .horizontal
        metricsRow.alignment = .top
        metricsRow.distribution = .fillEqually
        metricsRow.spacing = ThemePageStyle.cardSpacing
        let todayCard = makeMetricCard(
            title: L10n.t(.overviewMetricRepliesToday),
            valueLabel: todayValueLabel,
            valueColor: Theme.Colors.textPrimary
        )
        let activeCard = makeMetricCard(
            title: L10n.t(.metricListening),
            valueLabel: activeSessionsValueLabel,
            valueColor: Theme.Colors.statusNormalText
        )
        let handoffCard = makeMetricCard(
            title: L10n.t(.metricHandoff),
            valueLabel: pendingHandoffValueLabel,
            valueColor: Theme.Colors.statusWarningDot
        )
        todayValueLabel.identifier = NSUserInterfaceItemIdentifier("overview.metric.sentToday")
        activeSessionsValueLabel.identifier = NSUserInterfaceItemIdentifier("overview.metric.listening")
        pendingHandoffValueLabel.identifier = NSUserInterfaceItemIdentifier("overview.metric.handoff")
        for card in [todayCard, activeCard, handoffCard] {
            metricsRow.addArrangedSubview(card)
        }
        mainStack.addArrangedSubview(metricsRow)

        // 3. 系统检查与诊断卡片。
        let checksCard = NSBox()
        checksCard.title = L10n.t(.checksBox)
        itemsStack.orientation = .vertical
        itemsStack.alignment = .leading
        itemsStack.spacing = 0
        itemsStack.translatesAutoresizingMaskIntoConstraints = false
        checksCard.setContent(itemsStack, inset: ThemePageStyle.cardInset)
        mainStack.addArrangedSubview(checksCard)

        // 发送统计可用时才显示口径说明。
        footnoteLabel.isHidden = true
        mainStack.addArrangedSubview(footnoteLabel)

        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(mainStack)
        scrollView.documentView = document
        view.addSubview(scrollView)

        NSLayoutConstraint.activate([
            document.leadingAnchor.constraint(equalTo: scrollView.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scrollView.contentView.trailingAnchor),
            document.topAnchor.constraint(equalTo: scrollView.contentView.topAnchor),
            mainStack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 24),
            mainStack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -24),
            mainStack.topAnchor.constraint(equalTo: document.topAnchor, constant: 18),
            mainStack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -24),
            headerRow.widthAnchor.constraint(equalTo: mainStack.widthAnchor),
            metricsRow.widthAnchor.constraint(equalTo: mainStack.widthAnchor),
            checksCard.widthAnchor.constraint(equalTo: mainStack.widthAnchor)
        ])
    }

    /// 指标卡：白底卡片 + 次要色标题 + 等宽数字。
    private func makeMetricCard(title: String, valueLabel: NSTextField, valueColor: NSColor) -> NSBox {
        let card = NSBox()
        card.titlePosition = .noTitle

        let titleLabel = NSTextField(labelWithString: title)
        titleLabel.font = NSFont.systemFont(ofSize: 12)
        titleLabel.textColor = Theme.Colors.textSecondary

        valueLabel.font = NSFont.monospacedDigitSystemFont(ofSize: 24, weight: .semibold)
        valueLabel.textColor = valueColor
        valueLabel.lineBreakMode = .byTruncatingTail

        let stack = NSStackView(views: [titleLabel, valueLabel])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 4
        stack.translatesAutoresizingMaskIntoConstraints = false
        let symbol = valueLabel === todayValueLabel ? "paperplane.fill" : (valueLabel === activeSessionsValueLabel ? "bubble.left.and.bubble.right.fill" : "person.fill")
        let tint = valueLabel === todayValueLabel ? NSColor.systemBlue : valueColor
        let row = NSStackView(views: [agentIcon(symbol, color: tint, size: 36), stack, NSView()])
        row.alignment = .centerY
        row.spacing = 12
        card.setContent(row, inset: ThemePageStyle.cardInset)
        return card
    }

    public func refreshData() {
        let (items, input) = context.collectLatestStatus()
        applyStatus(items: items, input: input)
        refreshSentToday()
    }

    /// 发送统计走只读 control status：读不到就显示「—」，不把「已触发」当成送达。
    private func refreshSentToday() {
        let client = sessionData
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let count = (try? client.sentToday()) ?? nil
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.todayValueLabel.stringValue = count.map(String.init) ?? "—"
                self.todayValueLabel.toolTip = count == nil ? L10n.t(.valueUnavailable) : L10n.t(.sentNotDelivered)
                self.footnoteLabel.isHidden = count == nil
            }
        }
    }

    private func applyStatus(items: [StatusItem], input: StatusInput) {
        // 统计指标
        let activeCount = input.sessions.filter { $0.value.state == "watching" || $0.value.state == "listening" }.count
        let handoffCount = input.sessions.filter { $0.value.handoff == true || $0.value.state == "handoff" }.count
        activeSessionsValueLabel.stringValue = String(describing: activeCount)
        pendingHandoffValueLabel.stringValue = String(describing: handoffCount)

        let copilotMode = context.executionMode == "copilot"
        modeControl.setSelected(mode: copilotMode ? "copilot" : "autonomous")
        pauseResumeButton.isHidden = copilotMode
        let isPaused = (input.bot.healthState == "paused")
        isPausedState = isPaused
        if !pauseInFlight {
            updatePauseButton(paused: isPaused)
        }

        // 渲染各项检查（行间 1px 分隔线）
        itemsStack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for (index, item) in items.enumerated() {
            if index > 0 {
                itemsStack.addArrangedSubview(makeRowSeparator())
            }
            let row = createItemRow(item: item)
            itemsStack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: itemsStack.widthAnchor).isActive = true
        }
    }

    private func makeRowSeparator() -> NSView {
        let line = NSView()
        line.wantsLayer = true
        line.layer?.backgroundColor = Theme.Colors.cardBorder.cgColor
        line.translatesAutoresizingMaskIntoConstraints = false
        line.heightAnchor.constraint(equalToConstant: 1).isActive = true
        return line
    }

    private func createItemRow(item: StatusItem) -> NSView {
        let row = NSView()
        row.translatesAutoresizingMaskIntoConstraints = false

        // 状态圆点
        let dot = NSView()
        dot.wantsLayer = true
        dot.layer?.cornerRadius = 4
        dot.layer?.masksToBounds = true
        dot.layer?.backgroundColor = statusDotColor(for: item.level).cgColor
        dot.translatesAutoresizingMaskIntoConstraints = false
        dot.widthAnchor.constraint(equalToConstant: 8).isActive = true
        dot.heightAnchor.constraint(equalToConstant: 8).isActive = true

        // 名称（12pt 中黑）
        let nameLabel = NSTextField(labelWithString: itemTitle(key: item.key))
        nameLabel.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        nameLabel.textColor = Theme.Colors.textPrimary
        nameLabel.lineBreakMode = .byTruncatingTail
        nameLabel.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)

        // 状态文字（12pt）
        let stateLabel = NSTextField(labelWithString: item.reason)
        stateLabel.font = NSFont.systemFont(ofSize: 12)
        stateLabel.textColor = item.level == .green ? Theme.Colors.textSecondary : Theme.Colors.textPrimary
        stateLabel.lineBreakMode = .byTruncatingTail
        stateLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        let help = [item.reason, item.fix].compactMap { $0 }.joined(separator: "\n")
        stateLabel.toolTip = help
        stateLabel.setAccessibilityHelp(help)
        let rowStack = NSStackView()
        rowStack.orientation = .horizontal
        rowStack.alignment = .centerY
        rowStack.spacing = 10
        rowStack.translatesAutoresizingMaskIntoConstraints = false
        rowStack.addArrangedSubview(dot)
        rowStack.addArrangedSubview(nameLabel)
        rowStack.addArrangedSubview(stateLabel)
        if let fix = item.fix, !fix.isEmpty, item.level != .green {
            let helpButton = NSButton(image: NSImage(systemSymbolName: "info.circle", accessibilityDescription: fix) ?? NSImage(), target: self, action: #selector(showHelp(_:)))
            helpButton.contentTintColor = Theme.Colors.textSecondary
            helpButton.isBordered = false
            helpButton.toolTip = fix
            rowStack.addArrangedSubview(helpButton)
        }
        let spacer = NSView()
        spacer.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        rowStack.addArrangedSubview(spacer)
        rowStack.distribution = .fill
        let buttons = actionButtons(for: item)
        if !buttons.isEmpty {
            let buttonStack = NSStackView(views: buttons)
            buttonStack.orientation = .horizontal
            buttonStack.alignment = .centerY
            buttonStack.spacing = 8
            buttonStack.setContentCompressionResistancePriority(.required, for: .horizontal)
            rowStack.addArrangedSubview(buttonStack)
        }

        row.addSubview(rowStack)
        let nameWidth = nameLabel.widthAnchor.constraint(equalToConstant: 76)
        NSLayoutConstraint.activate([
            rowStack.leadingAnchor.constraint(equalTo: row.leadingAnchor),
            rowStack.trailingAnchor.constraint(equalTo: row.trailingAnchor),
            rowStack.topAnchor.constraint(equalTo: row.topAnchor, constant: 6),
            rowStack.bottomAnchor.constraint(equalTo: row.bottomAnchor, constant: -6),
            row.heightAnchor.constraint(greaterThanOrEqualToConstant: 38),
            nameWidth,
            stateLabel.widthAnchor.constraint(greaterThanOrEqualToConstant: 92)
        ])
        return row
    }

    @objc private func showHelp(_ sender: NSButton) {
        guard let message = sender.toolTip else { return }
        let alert = NSAlert()
        alert.messageText = L10n.t(.checksBox)
        alert.informativeText = message
        alert.runModal()
    }

    private func statusDotColor(for level: StatusLevel) -> NSColor {
        switch level {
        case .green: return Theme.Colors.statusNormalDot
        case .yellow: return Theme.Colors.statusWarningDot
        case .red: return Theme.Colors.statusErrorDot
        }
    }

    private func actionButtons(for item: StatusItem) -> [NSButton] {
        switch item.key {
        case "desktop_service":
            return [rowActionButton(title: L10n.t(.actionRestartDesktopService),
                                    action: #selector(confirmRestartDesktopService))]
        case "bot":
            return [rowActionButton(title: L10n.t(.actionRestartBot),
                                    action: #selector(confirmRestartBot))]
        case "wechat":
            return [rowActionButton(title: L10n.t(.actionRepositionWechat),
                                    action: #selector(handleRepositionWechat))]
        case "permissions" where item.level != .green:
            return [
                rowActionButton(title: L10n.t(.overviewRequestScreenPermission),
                                action: #selector(handleRequestScreen)),
                rowActionButton(title: L10n.t(.overviewRequestAccessibilityPermission),
                                action: #selector(handleRequestAccessibility))
            ]
        default:
            return []
        }
    }

    /// 诊断行右侧次要按钮：白底 + 品牌绿描边/文字（对齐效果图），复用统一 hover 组件。
    private func rowActionButton(title: String, action: Selector) -> NSButton {
        let button = ThemeSecondaryButton(
            title: title,
            target: self,
            action: action,
            labelColor: Theme.Colors.brand,
            borderColor: Theme.Colors.cardBorder,
            minimumHeight: 28,
            horizontalPadding: 12,
            fontSize: 12
        )
        button.toolTip = title
        button.setAccessibilityLabel(title)
        return button
    }

    private func itemTitle(key: String) -> String {
        switch key {
        case "permissions": return L10n.t(.itemPermissions)
        case "desktop_service": return L10n.t(.itemDesktopService)
        case "bot": return L10n.t(.itemBot)
        case "sessions": return L10n.t(.navSessions)
        case "wechat": return L10n.t(.itemWechat)
        case "layout": return L10n.t(.itemLayout)
        case "disk": return L10n.t(.itemDisk)
        case "brain": return L10n.t(.uiOverview008)
        default: return key
        }
    }

    // MARK: - Async actions

    @objc private func handleRecheck() {
        guard !recheckInFlight else { return }
        recheckTriggerCount += 1
        recheckRequestID &+= 1
        let requestID = recheckRequestID
        setRecheckBusy(true)
        context.refreshAsync { [weak self] result in
            guard let self = self else { return }
            guard requestID == self.recheckRequestID else { return }
            self.setRecheckBusy(false)
            switch result {
            case .success(let payload):
                self.applyStatus(items: payload.items, input: payload.input)
                self.refreshSentToday()
                self.showFeedback(L10n.t(.actionCheckComplete))
            case .failure(let error):
                self.showFeedback(self.failureMessage(error), isError: true)
            }
        }
    }

    @objc private func handlePauseResume() {
        guard !pauseInFlight, context.executionMode != "copilot" else { return }
        pauseTriggerCount += 1
        pauseRequestID &+= 1
        let requestID = pauseRequestID
        // 从最新确认状态（暂停标记/健康文件）决定本次动作与进行中文案，不依赖可能过期的 latestBotState。
        let resuming = context.freshAutoReplyPausedState()
        setPauseBusy(true, resuming: resuming)
        context.toggleAutoReplyAsync { [weak self] result in
            guard let self = self else { return }
            guard requestID == self.pauseRequestID else { return }
            self.pauseInFlight = false
            switch result {
            case .success(let paused):
                self.isPausedState = paused
                self.updatePauseButton(paused: paused)
                self.showFeedback(paused ? L10n.t(.actionPausedDone) : L10n.t(.actionResumedDone))
            case .failure(let error):
                self.updatePauseButton(paused: self.isPausedState)
                self.showFeedback(self.pauseFailureMessage(error, resuming: resuming), isError: true)
            }
        }
    }

    private func handleModeSelect(_ mode: String) {
        guard mode != context.executionMode else { return }
        if context.setExecutionMode(mode) {
            refreshData()
        } else {
            modeControl.setSelected(mode: context.executionMode)
            showFeedback(L10n.t(.actionOperationFailed), isError: true)
        }
    }

    private func setRecheckBusy(_ busy: Bool) {
        recheckInFlight = busy
        let title = L10n.t(busy ? .actionChecking : .actionRecheck)
        recheckButton.title = title
        recheckButton.toolTip = title
        recheckButton.setAccessibilityLabel(title)
        recheckButton.isEnabled = !busy
    }

    private func setPauseBusy(_ busy: Bool, resuming: Bool) {
        pauseInFlight = busy
        if busy {
            let title = L10n.t(resuming ? .actionResuming : .actionPausing)
            pauseResumeButton.title = title
            pauseResumeButton.toolTip = title
            pauseResumeButton.setAccessibilityLabel(title)
            pauseResumeButton.isEnabled = false
        } else {
            updatePauseButton(paused: isPausedState)
        }
    }

    private func updatePauseButton(paused: Bool) {
        let title = L10n.t(paused ? .actionResumeAutoReply : .actionPauseAutoReply)
        pauseResumeButton.title = title
        pauseResumeButton.toolTip = title
        pauseResumeButton.setAccessibilityLabel(title)
        pauseResumeButton.isEnabled = !pauseInFlight
    }

    private func failureMessage(_ error: StatusOperationFailure) -> String {
        switch error {
        case .busy, .stale: return L10n.t(.actionBusy)
        case .unavailable: return L10n.t(.actionOperationFailed)
        case .failed: return L10n.t(.actionCheckFailed)
        }
    }

    private func pauseFailureMessage(_ error: StatusOperationFailure, resuming: Bool) -> String {
        switch error {
        case .busy, .stale: return L10n.t(.actionBusy)
        case .unavailable: return L10n.t(.actionOperationFailed)
        case .failed:
            return L10n.t(resuming ? .actionResumeFailed : .actionPauseFailed)
        }
    }

    private func showFeedback(_ text: String, isError: Bool = false) {
        feedbackResetWorkItem?.cancel()
        feedbackLabel.stringValue = text
        feedbackLabel.textColor = isError ? Theme.Colors.statusErrorText : Theme.Colors.textSecondary
        feedbackLabel.isHidden = text.isEmpty
        let work = DispatchWorkItem { [weak self] in
            self?.feedbackLabel.stringValue = ""
            self?.feedbackLabel.isHidden = true
        }
        feedbackResetWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 3.0, execute: work)
    }

    // MARK: - Test seams

    var isRecheckInFlightForTest: Bool { recheckInFlight }
    var isPauseInFlightForTest: Bool { pauseInFlight }
    var isAutoReplyPausedForTest: Bool { isPausedState }
    var feedbackTextForTest: String { feedbackLabel.stringValue }
    var feedbackIsErrorForTest: Bool { feedbackLabel.textColor == Theme.Colors.statusErrorText }

    @objc private func confirmRestartDesktopService() {
        let alert = NSAlert()
        alert.messageText = L10n.t(.confirmRestartDesktopTitle)
        alert.informativeText = L10n.t(.confirmRestartDesktopBody)
        alert.addButton(withTitle: L10n.t(.confirmRestart))
        alert.addButton(withTitle: L10n.t(.cancel))
        if alert.runModal() == .alertFirstButtonReturn {
            context.restartDesktopService()
            refreshData()
        }
    }

    @objc private func confirmRestartBot() {
        let alert = NSAlert()
        alert.messageText = L10n.t(.confirmRestartBotTitle)
        alert.informativeText = L10n.t(.confirmRestartBotBody)
        alert.addButton(withTitle: L10n.t(.confirmRestart))
        alert.addButton(withTitle: L10n.t(.cancel))
        if alert.runModal() == .alertFirstButtonReturn {
            context.restartBot()
            refreshData()
        }
    }

    @objc private func handleRepositionWechat() {
        context.repositionWechat()
        refreshData()
    }

    @objc private func handleRequestScreen() {
        requestPermission(.screen)
    }

    @objc private func handleRequestAccessibility() {
        requestPermission(.accessibility)
    }

    // MARK: - ShellPageActionProviding

    /// 把「重新检查 / 暂停自动回复」交给 Shell 标题行右侧；页面内的动作行保留空容器
    /// （无 Shell 的单页测试仍能遍历到这两个按钮，标题行接入后容器高度为 0，不再占内容区）。
    public func shellPageActionViews() -> [NSView] {
        let actionViews: [NSView] = [modeControl, recheckButton, pauseResumeButton]
        for actionView in actionViews {
            if headerRow.arrangedSubviews.contains(actionView) {
                headerRow.removeArrangedSubview(actionView)
            }
            actionView.removeFromSuperview()
        }
        if let mainStack = headerRow.superview as? NSStackView {
            mainStack.setCustomSpacing(0, after: headerRow)
        }
        return actionViews
    }
}

// MARK: - 运行模式切换（与总览页设计体系统一的自定义分段按钮）

private func modeSymbolImage(_ name: String, color: NSColor, pointSize: CGFloat) -> NSImage? {
    guard let base = NSImage(systemSymbolName: name, accessibilityDescription: nil) else { return nil }
    let config = NSImage.SymbolConfiguration(pointSize: pointSize, weight: .semibold)
    let configured = base.withSymbolConfiguration(config) ?? base
    let size = configured.size
    guard size.width > 0, size.height > 0 else { return nil }
    let output = NSImage(size: size)
    output.lockFocus()
    configured.draw(in: NSRect(origin: .zero, size: size))
    color.set()
    NSRect(origin: .zero, size: size).fill(using: .sourceAtop)
    output.unlockFocus()
    output.isTemplate = false
    return output
}

/// 单个模式分段按钮：自绘胶囊选中态，保留 NSButton 的原生点击与辅助功能。
final class ModeSegmentButton: NSButton {
    let modeID: String
    private let labelText: String
    private let symbolName: String
    private var hovered = false
    private var trackingArea: NSTrackingArea?

    var isSelectedMode = false {
        didSet {
            needsDisplay = true
            updateAccessibilityState()
        }
    }

    init(id: String, title: String, symbol: String) {
        self.modeID = id
        self.labelText = title
        self.symbolName = symbol
        super.init(frame: .zero)
        isBordered = false
        self.title = title
        setButtonType(.momentaryChange)
        wantsLayer = true
        setAccessibilityRole(.radioButton)
        setAccessibilityLabel(title)
        updateAccessibilityState()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func updateAccessibilityState() {
        setAccessibilityValue(NSNumber(value: isSelectedMode ? 1 : 0))
        setAccessibilityHelp(isSelectedMode ? "\(labelText)模式已启用" : "切换到\(labelText)模式")
    }

    override func highlight(_ flag: Bool) {
        // 自绘按钮不绘制系统高亮，避免破坏胶囊样式。
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let existing = trackingArea { removeTrackingArea(existing) }
        let area = NSTrackingArea(
            rect: bounds,
            options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(area)
        trackingArea = area
    }

    override func mouseEntered(with event: NSEvent) {
        hovered = true
        needsDisplay = true
    }

    override func mouseExited(with event: NSEvent) {
        hovered = false
        needsDisplay = true
    }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: .pointingHand)
    }

    override func draw(_ dirtyRect: NSRect) {
        let pillRect = bounds.insetBy(dx: 0, dy: 0.5)
        let path = NSBezierPath(roundedRect: pillRect, xRadius: 8, yRadius: 8)

        if isSelectedMode {
            NSGraphicsContext.saveGraphicsState()
            let shadow = NSShadow()
            shadow.shadowColor = NSColor(calibratedRed: 0.118, green: 0.478, blue: 0.302, alpha: 0.30)
            shadow.shadowBlurRadius = 4
            shadow.shadowOffset = NSSize(width: 0, height: -1)
            shadow.set()
            let gradient = NSGradient(
                starting: NSColor(hex: "#2B9364"),
                ending: NSColor(hex: "#1A6B44")
            )
            gradient?.draw(in: path, angle: -90)
            NSGraphicsContext.restoreGraphicsState()
        } else if hovered {
            NSColor(hex: "#F1F4F2").setFill()
            path.fill()
        }

        let foreground = isSelectedMode ? NSColor.white : NSColor(hex: "#4B5563")
        let font = NSFont.systemFont(ofSize: 12.5, weight: isSelectedMode ? .semibold : .medium)
        let attributes: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: foreground,
        ]
        let textSize = (labelText as NSString).size(withAttributes: attributes)
        let iconSide: CGFloat = 12
        let spacing: CGFloat = 5
        let totalWidth = iconSide + spacing + textSize.width
        var cursorX = bounds.midX - totalWidth / 2
        if let icon = modeSymbolImage(symbolName, color: foreground, pointSize: 11) {
            let iconRect = NSRect(
                x: cursorX,
                y: bounds.midY - iconSide / 2,
                width: iconSide,
                height: iconSide
            )
            icon.draw(in: iconRect, from: .zero, operation: .sourceOver, fraction: 1)
        }
        cursorX += iconSide + spacing
        (labelText as NSString).draw(
            at: NSPoint(x: cursorX, y: bounds.midY - textSize.height / 2),
            withAttributes: attributes
        )
    }
}

/// 全自动 / 销售助手 两段式模式切换：白底细描边容器 + 品牌绿渐变选中胶囊。
final class ExecutionModeSwitchView: NSView {
    var onSelect: ((String) -> Void)?
    private(set) var selectedMode: String = "autonomous"
    private let autoButton = ModeSegmentButton(id: "autonomous", title: "全自动", symbol: "bolt.fill")
    private let copilotButton = ModeSegmentButton(id: "copilot", title: "销售助手", symbol: "sparkles")

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setup()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override var intrinsicContentSize: NSSize {
        let autoWidth = Self.segmentWidth(title: "全自动")
        let copilotWidth = Self.segmentWidth(title: "销售助手")
        return NSSize(width: 2 + autoWidth + copilotWidth + 2, height: 32)
    }

    private static func segmentWidth(title: String) -> CGFloat {
        let font = NSFont.systemFont(ofSize: 12.5, weight: .semibold)
        let textWidth = (title as NSString).size(withAttributes: [.font: font]).width
        return ceil(textWidth) + 12 + 5 + 26
    }

    private func setup() {
        wantsLayer = true
        layer?.backgroundColor = NSColor.white.cgColor
        layer?.cornerRadius = 10
        layer?.borderWidth = 1
        layer?.borderColor = Theme.Colors.cardBorder.cgColor
        translatesAutoresizingMaskIntoConstraints = false

        let autoWidth = Self.segmentWidth(title: "全自动")
        let copilotWidth = Self.segmentWidth(title: "销售助手")
        for button in [autoButton, copilotButton] {
            button.translatesAutoresizingMaskIntoConstraints = false
            button.target = self
            button.action = #selector(segmentClicked(_:))
            addSubview(button)
        }
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 32),
            autoButton.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 2),
            autoButton.topAnchor.constraint(equalTo: topAnchor, constant: 2),
            autoButton.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -2),
            autoButton.widthAnchor.constraint(equalToConstant: autoWidth),
            copilotButton.leadingAnchor.constraint(equalTo: autoButton.trailingAnchor),
            copilotButton.topAnchor.constraint(equalTo: topAnchor, constant: 2),
            copilotButton.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -2),
            copilotButton.widthAnchor.constraint(equalToConstant: copilotWidth),
            copilotButton.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -2),
        ])
        setSelected(mode: "autonomous")
    }

    @objc private func segmentClicked(_ sender: ModeSegmentButton) {
        let mode = sender.modeID
        guard mode != selectedMode else { return }
        setSelected(mode: mode)
        onSelect?(mode)
    }

    func setSelected(mode: String) {
        selectedMode = (mode == "copilot") ? "copilot" : "autonomous"
        autoButton.isSelectedMode = selectedMode == "autonomous"
        copilotButton.isSelectedMode = selectedMode == "copilot"
    }
}
