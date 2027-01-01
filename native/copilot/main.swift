import AppKit
import Foundation

// MARK: - 协议数据结构

struct WindowRectPayload: Decodable {
    let x: Double
    let y: Double
    let width: Double
    let height: Double
}

struct NextStepPayload: Decodable {
    let summary: String
    let message_ref: String?
}

struct DraftPayload: Decodable {
    let label: String
    let scenario: String?
    let reply_text: String
    let risk_warning: String?
}

struct CopilotCommand: Decodable {
    let type: String
    let window: WindowRectPayload?
    let recipient: String?
    let account_label: String?
    let next_steps: [NextStepPayload]?
    let suggestions: [DraftPayload]?
    let task_summary: String?
    let token_used: Int?
    let token_limit: Int?
}

struct OutboundEvent: Encodable {
    let event: String
    let recipient: String?
    let text: String?
    let action: String?
}

// MARK: - 吸附坐标计算（CoreGraphics 左上原点 -> AppKit 左下原点）

func computeDockedOrigin(
    wechatCG: CGRect,
    panelSize: NSSize,
    primaryScreenHeight: CGFloat,
    visibleFrame: CGRect
) -> NSPoint {
    let gap: CGFloat = 8
    // 微信窗口在 AppKit 坐标系下的顶部 Y
    let wechatAppKitTop = primaryScreenHeight - wechatCG.origin.y
    var targetY = wechatAppKitTop - panelSize.height
    targetY = max(visibleFrame.minY + 8, min(targetY, visibleFrame.maxY - panelSize.height - 8))

    // 优先吸附微信主窗口右侧
    let rightX = wechatCG.origin.x + wechatCG.size.width + gap
    if rightX + panelSize.width <= visibleFrame.maxX - 4 {
        return NSPoint(x: rightX, y: targetY)
    }
    // 右侧空间不足时自动退让到左侧
    let leftX = wechatCG.origin.x - panelSize.width - gap
    if leftX >= visibleFrame.minX + 4 {
        return NSPoint(x: leftX, y: targetY)
    }
    // 极端窄屏下贴紧屏幕右边缘浮动
    let clampedX = max(visibleFrame.minX + 4, visibleFrame.maxX - panelSize.width - 4)
    return NSPoint(x: clampedX, y: targetY)
}

func emitEvent(_ event: OutboundEvent) {
    let encoder = JSONEncoder()
    if let data = try? encoder.encode(event), let line = String(data: data, encoding: .utf8) {
        FileHandle.standardOutput.write(Data((line + "\n").utf8))
    }
}

// MARK: - 视觉令牌（与 Wbot 宿主设计体系一致）

private enum CopilotTheme {
    static let pageBackground = NSColor(hex: "#F4F6F8")
    static let cardBackground = NSColor.white
    static let cardBorder = NSColor(hex: "#E3E6EA")
    static let divider = NSColor(hex: "#E8EBEF")
    static let textPrimary = NSColor(hex: "#1F2329")
    static let textSecondary = NSColor(hex: "#646A73")
    static let textTertiary = NSColor(hex: "#8F959E")
    static let brand = NSColor(hex: "#1E7A4D")
    static let brandHover = NSColor(hex: "#176540")
    static let brandSoft = NSColor(hex: "#EAF5EF")
    static let brandSoftBorder = NSColor(hex: "#6FB894")
    static let warningText = NSColor(hex: "#A85B00")
    static let fieldBorder = NSColor(hex: "#DDE1E6")
}

private extension NSColor {
    convenience init(hex: String) {
        let raw = hex.trimmingCharacters(in: CharacterSet(charactersIn: "#"))
        var value: UInt64 = 0
        Scanner(string: raw).scanHexInt64(&value)
        let r: CGFloat
        let g: CGFloat
        let b: CGFloat
        let a: CGFloat
        if raw.count == 8 {
            r = CGFloat((value >> 24) & 0xFF) / 255.0
            g = CGFloat((value >> 16) & 0xFF) / 255.0
            b = CGFloat((value >> 8) & 0xFF) / 255.0
            a = CGFloat(value & 0xFF) / 255.0
        } else {
            r = CGFloat((value >> 16) & 0xFF) / 255.0
            g = CGFloat((value >> 8) & 0xFF) / 255.0
            b = CGFloat(value & 0xFF) / 255.0
            a = 1.0
        }
        self.init(calibratedRed: r, green: g, blue: b, alpha: a)
    }
}

private func tintedSymbol(
    _ name: String,
    color: NSColor,
    pointSize: CGFloat,
    weight: NSFont.Weight = .semibold
) -> NSImage? {
    guard let base = NSImage(systemSymbolName: name, accessibilityDescription: nil) else { return nil }
    let configuration = NSImage.SymbolConfiguration(pointSize: pointSize, weight: weight)
    let configured = base.withSymbolConfiguration(configuration) ?? base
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

private func paragraphStyle(lineSpacing: CGFloat, alignment: NSTextAlignment = .left) -> NSParagraphStyle {
    let style = NSMutableParagraphStyle()
    style.lineSpacing = lineSpacing
    style.alignment = alignment
    style.lineBreakMode = .byWordWrapping
    return style
}

private func attributedText(
    _ text: String,
    font: NSFont,
    color: NSColor,
    lineSpacing: CGFloat = 3
) -> NSAttributedString {
    NSAttributedString(string: text, attributes: [
        .font: font,
        .foregroundColor: color,
        .paragraphStyle: paragraphStyle(lineSpacing: lineSpacing),
    ])
}

private func wrappingLabel(_ attributed: NSAttributedString) -> NSTextField {
    let label = NSTextField(wrappingLabelWithString: "")
    label.attributedStringValue = attributed
    label.isEditable = false
    label.isSelectable = false
    label.isBordered = false
    label.drawsBackground = false
    label.translatesAutoresizingMaskIntoConstraints = false
    label.lineBreakMode = .byWordWrapping
    label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    label.setContentHuggingPriority(.defaultLow, for: .horizontal)
    if let cell = label.cell {
        cell.wraps = true
        cell.isScrollable = false
    }
    return label
}

private final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}

// MARK: - 自绘控件

private final class CopilotButton: NSButton {
    enum Style {
        case primary
        case secondary
        case pill
        case chip
        case statusChip
        case icon
    }

    var style: Style {
        didSet { needsDisplay = true }
    }
    let titleFont: NSFont
    let horizontalPadding: CGFloat
    let fixedHeight: CGFloat
    let cornerRadius: CGFloat
    let iconSide: CGFloat
    let iconSpacing: CGFloat
    let showsDot: Bool
    var payload: String = ""
    private let symbolName: String?
    private var displayTitle: String
    private var hovered = false
    private var pressed = false
    private var trackingArea: NSTrackingArea?

    var titleText: String {
        get { displayTitle }
        set {
            displayTitle = newValue
            self.title = newValue
            setAccessibilityLabel(newValue)
            invalidateIntrinsicContentSize()
            needsDisplay = true
        }
    }

    init(
        title: String,
        symbol: String? = nil,
        style: Style,
        height: CGFloat = 30,
        cornerRadius: CGFloat = 8,
        fontSize: CGFloat = 12.5,
        weight: NSFont.Weight = .medium,
        padding: CGFloat = 14,
        iconSide: CGFloat = 12,
        iconSpacing: CGFloat = 5,
        showsDot: Bool = false,
        target: AnyObject?,
        action: Selector?
    ) {
        self.style = style
        self.symbolName = symbol
        self.displayTitle = title
        self.titleFont = NSFont.systemFont(ofSize: fontSize, weight: weight)
        self.horizontalPadding = padding
        self.fixedHeight = height
        self.cornerRadius = cornerRadius
        self.iconSide = iconSide
        self.iconSpacing = iconSpacing
        self.showsDot = showsDot
        super.init(frame: .zero)
        isBordered = false
        self.title = title
        setButtonType(.momentaryChange)
        wantsLayer = true
        self.target = target
        self.action = action
        setAccessibilityLabel(title)
        translatesAutoresizingMaskIntoConstraints = false
        heightAnchor.constraint(equalToConstant: height).isActive = true
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override var intrinsicContentSize: NSSize {
        let textSize = (displayTitle as NSString).size(withAttributes: [.font: titleFont])
        var width = textSize.width + horizontalPadding * 2
        if symbolName != nil {
            width += iconSide + iconSpacing
            if displayTitle.isEmpty {
                width = horizontalPadding * 2 + iconSide
            }
        }
        if showsDot {
            width += 12
        }
        return NSSize(width: ceil(width), height: fixedHeight)
    }

    override func highlight(_ flag: Bool) {
        pressed = flag
        needsDisplay = true
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let existing = trackingArea {
            removeTrackingArea(existing)
        }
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
        pressed = false
        needsDisplay = true
    }

    override func resetCursorRects() {
        if target != nil, action != nil {
            addCursorRect(bounds, cursor: .pointingHand)
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        let rect = bounds.insetBy(dx: 0.5, dy: 0.5)
        let path = NSBezierPath(roundedRect: rect, xRadius: cornerRadius, yRadius: cornerRadius)
        let foreground: NSColor

        switch style {
        case .primary:
            let fill = pressed
                ? CopilotTheme.brandHover
                : (hovered ? NSColor(hex: "#24875B") : CopilotTheme.brand)
            fill.setFill()
            path.fill()
            foreground = .white
        case .secondary, .pill:
            let fill = pressed
                ? NSColor(hex: "#ECEFF1")
                : (hovered ? NSColor(hex: "#F4F6F7") : NSColor.white)
            fill.setFill()
            path.fill()
            (pressed ? NSColor(hex: "#D0D5DB") : CopilotTheme.fieldBorder).setStroke()
            path.lineWidth = 1
            path.stroke()
            foreground = CopilotTheme.textPrimary
        case .chip:
            let fill = pressed
                ? NSColor(hex: "#ECEFF1")
                : (hovered ? NSColor(hex: "#F4F6F7") : NSColor.white)
            fill.setFill()
            path.fill()
            (pressed ? NSColor(hex: "#D0D5DB") : CopilotTheme.cardBorder).setStroke()
            path.lineWidth = 1
            path.stroke()
            foreground = hovered ? CopilotTheme.textPrimary : CopilotTheme.textSecondary
        case .statusChip:
            CopilotTheme.brandSoft.setFill()
            path.fill()
            NSColor(hex: "#D5E8DD").setStroke()
            path.lineWidth = 1
            path.stroke()
            foreground = CopilotTheme.brand
        case .icon:
            (hovered ? NSColor(hex: "#F1F3F5") : NSColor.clear).setFill()
            path.fill()
            foreground = hovered ? CopilotTheme.textPrimary : CopilotTheme.textSecondary
        }

        let textSize = (displayTitle as NSString).size(withAttributes: [.font: titleFont])
        let hasIcon = symbolName != nil
        let totalWidth = (showsDot ? 12 : 0) + (hasIcon ? iconSide + iconSpacing : 0) + textSize.width
        var cursorX = bounds.midX - totalWidth / 2
        if showsDot {
            let dotRect = NSRect(x: cursorX, y: bounds.midY - 3.5, width: 7, height: 7)
            (style == .statusChip ? NSColor(hex: "#1FA971") : CopilotTheme.textTertiary).setFill()
            NSBezierPath(ovalIn: dotRect).fill()
            cursorX += 12
        }
        if let symbolName = symbolName,
           let icon = tintedSymbol(symbolName, color: foreground, pointSize: iconSide * 0.85) {
            icon.draw(
                in: NSRect(x: cursorX, y: bounds.midY - iconSide / 2, width: iconSide, height: iconSide),
                from: .zero,
                operation: .sourceOver,
                fraction: 1
            )
            cursorX += iconSide + iconSpacing
        }
        let attributes: [NSAttributedString.Key: Any] = [
            .font: titleFont,
            .foregroundColor: foreground,
        ]
        (displayTitle as NSString).draw(
            at: NSPoint(x: cursorX, y: bounds.midY - textSize.height / 2),
            withAttributes: attributes
        )
    }
}

private final class AvatarView: NSView {
    override func draw(_ dirtyRect: NSRect) {
        let rect = bounds.insetBy(dx: 0.5, dy: 0.5)
        let path = NSBezierPath(ovalIn: rect)
        CopilotTheme.brand.setFill()
        path.fill()
        let symbol = tintedSymbol("bubble.left.and.bubble.right.fill", color: .white, pointSize: bounds.width * 0.40)
            ?? tintedSymbol("bubble.left.fill", color: .white, pointSize: bounds.width * 0.40)
        if let symbol = symbol {
            let side = bounds.width * 0.50
            symbol.draw(
                in: NSRect(x: bounds.midX - side / 2, y: bounds.midY - side / 2 + 0.5, width: side, height: side),
                from: .zero,
                operation: .sourceOver,
                fraction: 1
            )
        }
    }
}

private final class CardView: NSView {
    private let contentStack = NSStackView()

    init(
        background: NSColor,
        border: NSColor,
        borderWidth: CGFloat = 1,
        radius: CGFloat = 8
    ) {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.backgroundColor = background.cgColor
        layer?.cornerRadius = radius
        layer?.borderWidth = borderWidth
        layer?.borderColor = border.cgColor
        contentStack.orientation = .vertical
        contentStack.alignment = .leading
        contentStack.spacing = 8
        contentStack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(contentStack)
        NSLayoutConstraint.activate([
            contentStack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            contentStack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            contentStack.topAnchor.constraint(equalTo: topAnchor, constant: 12),
            contentStack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
        ])
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func addFullWidth(_ view: NSView) {
        view.translatesAutoresizingMaskIntoConstraints = false
        contentStack.addArrangedSubview(view)
        view.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true
    }
}

final class CopilotPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
}

// MARK: - 销售助手可交互侧边栏

final class CopilotPanelController: NSObject {
    let panel: CopilotPanel
    private var panelSize = NSSize(width: 400, height: 640)
    private let minPanelHeight: CGFloat = 640

    private let recipientLabel = NSTextField(labelWithString: "等待连接微信会话...")
    private let accountLabel = NSTextField(labelWithString: "当前微信")
    private let loginKey = ProcessInfo.processInfo.environment["WBOT_LOGIN_KEY"] ?? ""
    private let aliases = UserDefaults(suiteName: "local.wechat-mcp.copilot")
    private var aliasKey: String? { loginKey.isEmpty ? nil : "login_" + loginKey }
    private var accountFallback = "当前微信"

    private func refreshAccountLabel() {
        let name = aliasKey.flatMap { aliases?.string(forKey: $0) } ?? ""
        accountLabel.stringValue = name.isEmpty ? accountFallback : name
        accountLabel.toolTip = aliasKey == nil ? nil : accountLabel.stringValue + " · 点击修改本机微信昵称"
        accountLabel.setAccessibilityLabel("当前微信：" + accountLabel.stringValue)
    }

    @objc private func editAccountName() {
        guard let key = aliasKey, let aliases else { return }
        let alert = NSAlert()
        alert.messageText = "当前微信昵称"
        alert.informativeText = "仅在本机显示，切换微信账号后分别记住。留空可清除。"
        let input = NSTextField(frame: NSRect(x: 0, y: 0, width: 260, height: 26))
        input.stringValue = aliases.string(forKey: key) ?? ""
        alert.accessoryView = input
        alert.window.initialFirstResponder = input
        alert.addButton(withTitle: "保存")
        alert.addButton(withTitle: "取消")
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        let value = input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.isEmpty { aliases.removeObject(forKey: key) }
        else { aliases.set(String(value.prefix(64)), forKey: key) }
        refreshAccountLabel()
    }
    private let scrollView = NSScrollView()
    private let contentStack = NSStackView()
    private let inputField = NSTextField()
    private let usageLabel = NSTextField(labelWithString: "今日已用 0 / 20,000,000 token")
    private var searchChip: CopilotButton!
    private var connectChip: CopilotButton!
    private var settingsChip: CopilotButton!
    private var quickButtons: [String: CopilotButton] = [:]
    private var activeQuickAction = "suggest"
    private var boxWidthConstraints: [NSLayoutConstraint] = []
    private var lastNextSteps: [NextStepPayload] = []
    private var lastSuggestions: [DraftPayload] = []
    private var lastTaskSummary: String?
    private var currentRecipient: String = ""

    override init() {
        let styleMask: NSWindow.StyleMask = [.borderless, .nonactivatingPanel]
        panel = CopilotPanel(
            contentRect: NSRect(origin: .zero, size: NSSize(width: 400, height: 640)),
            styleMask: styleMask,
            backing: .buffered,
            defer: false
        )
        super.init()
        panel.title = "微信销售助手"
        panel.isMovableByWindowBackground = true
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.isReleasedWhenClosed = false
        panel.appearance = NSAppearance(named: .aqua)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        setupUI()
        renderCards(nextSteps: [], suggestions: [], taskSummary: nil)
    }

    private func setupUI() {
        let root = FlippedView(frame: NSRect(origin: .zero, size: panelSize))
        root.wantsLayer = true
        root.layer?.backgroundColor = CopilotTheme.pageBackground.cgColor
        root.layer?.cornerRadius = 10
        root.layer?.masksToBounds = true
        root.layer?.borderWidth = 1
        root.layer?.borderColor = CopilotTheme.cardBorder.cgColor
        root.autoresizingMask = [.width, .height]

        // 顶部：头像 + 会话名 + 快捷操作
        let header = FlippedView()
        header.translatesAutoresizingMaskIntoConstraints = false

        let avatar = AvatarView()
        avatar.translatesAutoresizingMaskIntoConstraints = false

        recipientLabel.font = .systemFont(ofSize: 15, weight: .semibold)
        recipientLabel.textColor = CopilotTheme.textPrimary
        // 窄面板优先保留姓名尾部，避免“示例客户甲/示例客户乙”都被截成无法区分的“示例客户…”。
        recipientLabel.lineBreakMode = .byTruncatingMiddle
        recipientLabel.maximumNumberOfLines = 1
        recipientLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        refreshAccountLabel()
        accountLabel.addGestureRecognizer(NSClickGestureRecognizer(target: self, action: #selector(editAccountName)))
        accountLabel.font = .systemFont(ofSize: 11, weight: .regular)
        accountLabel.textColor = CopilotTheme.textSecondary
        accountLabel.lineBreakMode = .byTruncatingTail
        accountLabel.maximumNumberOfLines = 1
        accountLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        let nameStack = NSStackView(views: [recipientLabel, accountLabel])
        nameStack.orientation = .vertical
        nameStack.alignment = .leading
        nameStack.spacing = 2
        nameStack.translatesAutoresizingMaskIntoConstraints = false

        searchChip = CopilotButton(
            title: "搜索",
            symbol: "magnifyingglass",
            style: .chip,
            height: 24,
            cornerRadius: 6,
            fontSize: 10.5,
            weight: .medium,
            padding: 8,
            iconSide: 10,
            iconSpacing: 3,
            target: self,
            action: #selector(onSearch)
        )
        connectChip = CopilotButton(
            title: "连接中",
            symbol: nil,
            style: .statusChip,
            height: 24,
            cornerRadius: 6,
            fontSize: 10.5,
            weight: .medium,
            padding: 8,
            showsDot: true,
            target: nil,
            action: nil
        )
        settingsChip = CopilotButton(
            title: "设置",
            symbol: "gearshape",
            style: .chip,
            height: 24,
            cornerRadius: 6,
            fontSize: 10.5,
            weight: .medium,
            padding: 8,
            iconSide: 10,
            iconSpacing: 3,
            target: self,
            action: #selector(onSettings)
        )
        let chipsStack = NSStackView(views: [searchChip, connectChip, settingsChip])
        chipsStack.orientation = .horizontal
        chipsStack.alignment = .centerY
        chipsStack.spacing = 4
        chipsStack.translatesAutoresizingMaskIntoConstraints = false
        chipsStack.setContentHuggingPriority(.required, for: .horizontal)
        chipsStack.setContentCompressionResistancePriority(.required, for: .horizontal)

        header.addSubview(avatar)
        header.addSubview(nameStack)
        header.addSubview(chipsStack)
        NSLayoutConstraint.activate([
            avatar.leadingAnchor.constraint(equalTo: header.leadingAnchor, constant: 14),
            avatar.topAnchor.constraint(equalTo: header.topAnchor, constant: 14),
            avatar.widthAnchor.constraint(equalToConstant: 34),
            avatar.heightAnchor.constraint(equalToConstant: 34),
            nameStack.leadingAnchor.constraint(equalTo: avatar.trailingAnchor, constant: 8),
            nameStack.centerYAnchor.constraint(equalTo: avatar.centerYAnchor),
            nameStack.trailingAnchor.constraint(lessThanOrEqualTo: chipsStack.leadingAnchor, constant: -8),
            chipsStack.trailingAnchor.constraint(equalTo: header.trailingAnchor, constant: -14),
            chipsStack.centerYAnchor.constraint(equalTo: avatar.centerYAnchor),
        ])

        let divider = NSView()
        divider.translatesAutoresizingMaskIntoConstraints = false
        divider.wantsLayer = true
        divider.layer?.backgroundColor = CopilotTheme.divider.cgColor

        // 中部：可滚动卡片区
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.hasVerticalScroller = true
        // Keep the indicator visible whenever more cards exist below the fold;
        // overlay scrollers that hide by default made a clipped second reply
        // look like it had disappeared entirely.
        scrollView.autohidesScrollers = false
        scrollView.scrollerStyle = .overlay
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder

        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        contentStack.orientation = .vertical
        contentStack.alignment = .leading
        contentStack.spacing = 10
        contentStack.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(contentStack)
        scrollView.documentView = document
        NSLayoutConstraint.activate([
            document.leadingAnchor.constraint(equalTo: scrollView.contentView.leadingAnchor),
            document.topAnchor.constraint(equalTo: scrollView.contentView.topAnchor),
            document.widthAnchor.constraint(equalTo: scrollView.contentView.widthAnchor),
            contentStack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 12),
            contentStack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -12),
            contentStack.topAnchor.constraint(equalTo: document.topAnchor, constant: 12),
            contentStack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -12),
        ])

        // 底部：快捷意图 + 自由指令 + 用量
        let bottom = FlippedView()
        bottom.translatesAutoresizingMaskIntoConstraints = false

        let quickRow = NSStackView()
        quickRow.orientation = .horizontal
        quickRow.alignment = .centerY
        quickRow.spacing = 8
        quickRow.translatesAutoresizingMaskIntoConstraints = false
        let quickSpecs: [(String, String)] = [("总结", "summarize"), ("回复建议", "suggest"), ("提取订单", "extract_order")]
        for (title, key) in quickSpecs {
            let button = CopilotButton(
                title: title,
                symbol: nil,
                style: key == "suggest" ? .primary : .pill,
                height: 30,
                cornerRadius: 15,
                fontSize: 12.5,
                weight: .medium,
                padding: 14,
                target: self,
                action: #selector(onQuickAction(_:))
            )
            button.payload = key
            quickButtons[key] = button
            quickRow.addArrangedSubview(button)
        }
        let quickSpacer = NSView()
        quickSpacer.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        quickRow.addArrangedSubview(quickSpacer)

        let inputContainer = NSView()
        inputContainer.translatesAutoresizingMaskIntoConstraints = false
        inputContainer.wantsLayer = true
        inputContainer.layer?.backgroundColor = NSColor.white.cgColor
        inputContainer.layer?.cornerRadius = 9
        inputContainer.layer?.borderWidth = 1
        inputContainer.layer?.borderColor = CopilotTheme.fieldBorder.cgColor

        let paperclip = CopilotButton(
            title: "",
            symbol: "paperclip",
            style: .icon,
            height: 28,
            cornerRadius: 6,
            fontSize: 12,
            padding: 7,
            iconSide: 13,
            target: self,
            action: #selector(focusInput)
        )
        paperclip.toolTip = "输入自由指令"

        inputField.translatesAutoresizingMaskIntoConstraints = false
        inputField.isBordered = false
        inputField.drawsBackground = false
        inputField.focusRingType = .none
        inputField.font = .systemFont(ofSize: 12.5)
        inputField.textColor = CopilotTheme.textPrimary
        inputField.placeholderAttributedString = NSAttributedString(
            string: "让它干活：导出报价单、记住客户要求...",
            attributes: [
                .font: NSFont.systemFont(ofSize: 12.5),
                .foregroundColor: CopilotTheme.textTertiary,
            ]
        )
        inputField.toolTip = "让它干活：把订单做成 Excel、或提取出报价单、记住客户的付款要求..."
        inputField.target = self
        inputField.action = #selector(onSendTask)

        let sendButton = CopilotButton(
            title: "发送",
            symbol: nil,
            style: .primary,
            height: 30,
            cornerRadius: 7,
            fontSize: 12,
            weight: .semibold,
            padding: 12,
            target: self,
            action: #selector(onSendTask)
        )

        inputContainer.addSubview(paperclip)
        inputContainer.addSubview(inputField)
        inputContainer.addSubview(sendButton)
        NSLayoutConstraint.activate([
            paperclip.leadingAnchor.constraint(equalTo: inputContainer.leadingAnchor, constant: 4),
            paperclip.centerYAnchor.constraint(equalTo: inputContainer.centerYAnchor),
            inputField.leadingAnchor.constraint(equalTo: paperclip.trailingAnchor, constant: 2),
            inputField.centerYAnchor.constraint(equalTo: inputContainer.centerYAnchor),
            inputField.trailingAnchor.constraint(equalTo: sendButton.leadingAnchor, constant: -6),
            sendButton.trailingAnchor.constraint(equalTo: inputContainer.trailingAnchor, constant: -3),
            sendButton.centerYAnchor.constraint(equalTo: inputContainer.centerYAnchor),
        ])

        usageLabel.translatesAutoresizingMaskIntoConstraints = false
        usageLabel.attributedStringValue = attributedText(
            "今日已用 0 / 20,000,000 token",
            font: .monospacedDigitSystemFont(ofSize: 10.5, weight: .regular),
            color: CopilotTheme.textSecondary,
            lineSpacing: 0
        )

        bottom.addSubview(quickRow)
        bottom.addSubview(inputContainer)
        bottom.addSubview(usageLabel)
        NSLayoutConstraint.activate([
            quickRow.topAnchor.constraint(equalTo: bottom.topAnchor, constant: 8),
            quickRow.leadingAnchor.constraint(equalTo: bottom.leadingAnchor, constant: 16),
            quickRow.trailingAnchor.constraint(equalTo: bottom.trailingAnchor, constant: -16),
            inputContainer.topAnchor.constraint(equalTo: quickRow.bottomAnchor, constant: 10),
            inputContainer.leadingAnchor.constraint(equalTo: bottom.leadingAnchor, constant: 16),
            inputContainer.trailingAnchor.constraint(equalTo: bottom.trailingAnchor, constant: -16),
            inputContainer.heightAnchor.constraint(equalToConstant: 36),
            usageLabel.topAnchor.constraint(equalTo: inputContainer.bottomAnchor, constant: 8),
            usageLabel.leadingAnchor.constraint(equalTo: bottom.leadingAnchor, constant: 18),
            usageLabel.bottomAnchor.constraint(equalTo: bottom.bottomAnchor, constant: -10),
        ])

        root.addSubview(header)
        root.addSubview(divider)
        root.addSubview(scrollView)
        root.addSubview(bottom)
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: root.topAnchor),
            header.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            header.heightAnchor.constraint(equalToConstant: 62),
            divider.topAnchor.constraint(equalTo: header.bottomAnchor),
            divider.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            divider.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            divider.heightAnchor.constraint(equalToConstant: 1),
            scrollView.topAnchor.constraint(equalTo: divider.bottomAnchor),
            scrollView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            scrollView.bottomAnchor.constraint(equalTo: bottom.topAnchor),
            bottom.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            bottom.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            bottom.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])

        panel.contentView = root
        panel.layoutIfNeeded()
    }

    private func resizePanelIfNeeded(width: CGFloat) {
        if abs(panelSize.width - width) < 0.5 { return }
        panelSize.width = width
        panel.setContentSize(NSSize(width: width, height: panelSize.height))
        panel.contentView?.layoutSubtreeIfNeeded()
        updatePanelHeightIfNeeded()
    }

    // Grow the panel so reply cards fit in the initial viewport when the screen
    // allows it; the card area still scrolls once the content exceeds the
    // visible screen height.
    private func updatePanelHeightIfNeeded() {
        guard let root = panel.contentView else { return }
        panel.layoutIfNeeded()
        root.layoutSubtreeIfNeeded()
        let contentHeight = ceil(contentStack.fittingSize.height) + 24
        let chrome = max(0, panel.frame.height - scrollView.bounds.height)
        let required = ceil(chrome + contentHeight)
        let visibleHeight = (panel.screen ?? NSScreen.main)?.visibleFrame.height ?? 900
        let maxHeight = max(minPanelHeight, visibleHeight - 16)
        let target = min(maxHeight, max(minPanelHeight, required))
        guard abs(panelSize.height - target) > 0.5 else { return }
        let oldFrame = panel.frame
        panelSize.height = target
        panel.setContentSize(NSSize(width: panelSize.width, height: target))
        if panel.isVisible {
            // Keep the top edge attached to the WeChat window while the bottom grows.
            var origin = oldFrame.origin
            origin.y = oldFrame.maxY - panel.frame.height
            if let visible = (panel.screen ?? NSScreen.main)?.visibleFrame {
                origin.y = max(visible.minY + 8, min(origin.y, visible.maxY - panel.frame.height - 8))
            }
            panel.setFrameOrigin(origin)
        }
        panel.contentView?.layoutSubtreeIfNeeded()
    }

    func apply(_ cmd: CopilotCommand) {
        switch cmd.type {
        case "window":
            if let win = cmd.window, let screen = NSScreen.main {
                let primaryH = NSScreen.screens.first?.frame.height ?? screen.frame.height
                let cgRect = CGRect(x: win.x, y: win.y, width: win.width, height: win.height)
                let visible = screen.visibleFrame
                let gap: CGFloat = 8
                let minWidth: CGFloat = 320
                let rightSpace = visible.maxX - 4 - (cgRect.maxX + gap)
                let leftSpace = (cgRect.minX - gap) - (visible.minX + 4)
                var targetWidth: CGFloat = 400
                if rightSpace >= minWidth {
                    targetWidth = min(400, rightSpace)
                } else if leftSpace >= minWidth {
                    targetWidth = min(400, leftSpace)
                }
                resizePanelIfNeeded(width: targetWidth)
                let origin = computeDockedOrigin(
                    wechatCG: cgRect,
                    panelSize: panel.frame.size,
                    primaryScreenHeight: primaryH,
                    visibleFrame: visible
                )
                panel.setFrameOrigin(origin)
                #if !COPILOT_UI_TEST
            panel.orderFront(nil)
            #endif
            }
        case "card":
            if let r = cmd.recipient {
                if r.isEmpty {
                    // 会话标题缺失或已切换：清空旧收件人与旧内容，避免把上一会话草稿误填到当前会话。
                    currentRecipient = ""
                    recipientLabel.stringValue = "正在识别微信会话…"
                    recipientLabel.toolTip = nil
                    connectChip.titleText = "未连接"
                } else {
                    currentRecipient = r
                    recipientLabel.stringValue = r
                    recipientLabel.toolTip = r
                    connectChip.titleText = "已连接"
                }
            }
            let label = (cmd.account_label ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            // Older bridges send the gateway ID followed by a mode, not a nickname.
            accountFallback = label.isEmpty || label.hasSuffix("销售助手模式") ? "当前微信" : label
            refreshAccountLabel()
            lastNextSteps = cmd.next_steps ?? []
            lastSuggestions = cmd.suggestions ?? []
            lastTaskSummary = cmd.task_summary
            renderCards(nextSteps: lastNextSteps, suggestions: lastSuggestions, taskSummary: lastTaskSummary)
            #if !COPILOT_UI_TEST
            panel.orderFront(nil)
            #endif
        case "usage":
            updateUsage(used: cmd.token_used ?? 0, limit: cmd.token_limit ?? 20_000_000)
        case "hide":
            panel.orderOut(nil)
        default:
            break
        }
    }

    private func clearCards() {
        contentStack.arrangedSubviews.forEach { view in
            contentStack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        boxWidthConstraints.removeAll()
    }

    private func attachCard(_ card: CardView) {
        contentStack.addArrangedSubview(card)
        let width = card.widthAnchor.constraint(equalTo: contentStack.widthAnchor)
        width.isActive = true
        boxWidthConstraints.append(width)
    }

    private func renderCards(nextSteps: [NextStepPayload], suggestions: [DraftPayload], taskSummary: String?) {
        clearCards()
        let notice = (taskSummary ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if nextSteps.isEmpty, suggestions.isEmpty, notice.isEmpty {
            addWelcomeCard()
        } else {
            if !notice.isEmpty {
                addNoticeCard(notice)
            }
            if !nextSteps.isEmpty {
                addNextStepsCard(nextSteps)
            }
            for (index, draft) in suggestions.enumerated() {
                addSuggestionCard(index: index, draft: draft)
            }
        }
        contentStack.needsLayout = true
        contentStack.layoutSubtreeIfNeeded()
        updatePanelHeightIfNeeded()
        scrollView.contentView.scroll(to: NSPoint(x: 0, y: 0))
        scrollView.reflectScrolledClipView(scrollView.contentView)
    }

    private func addWelcomeCard() {
        let card = CardView(background: CopilotTheme.cardBackground, border: CopilotTheme.cardBorder)
        let title = wrappingLabel(attributedText(
            "开始使用销售助手",
            font: .systemFont(ofSize: 13, weight: .semibold),
            color: CopilotTheme.textPrimary,
            lineSpacing: 0
        ))
        let body = wrappingLabel(attributedText(
            "点击下方「回复建议」，我会结合当前微信对话、业务知识与历史案例，生成下一步建议和两版可发送话术。",
            font: .systemFont(ofSize: 12.5),
            color: CopilotTheme.textSecondary,
            lineSpacing: 4
        ))
        card.addFullWidth(title)
        card.addFullWidth(body)
        attachCard(card)
    }

    private func addNextStepsCard(_ steps: [NextStepPayload]) {
        let card = CardView(background: CopilotTheme.cardBackground, border: CopilotTheme.cardBorder)
        let title = wrappingLabel(attributedText(
            "下一步建议",
            font: .systemFont(ofSize: 13, weight: .semibold),
            color: CopilotTheme.textPrimary,
            lineSpacing: 0
        ))
        card.addFullWidth(title)
        for step in steps {
            let text = NSMutableAttributedString()
            text.append(NSAttributedString(string: "•  ", attributes: [
                .font: NSFont.systemFont(ofSize: 12.5, weight: .medium),
                .foregroundColor: CopilotTheme.textTertiary,
            ]))
            text.append(NSAttributedString(string: step.summary, attributes: [
                .font: NSFont.systemFont(ofSize: 12.5),
                .foregroundColor: CopilotTheme.textPrimary,
                .paragraphStyle: paragraphStyle(lineSpacing: 4),
            ]))
            if let reference = step.message_ref, !reference.isEmpty {
                text.append(NSAttributedString(string: " \(reference)", attributes: [
                    .font: NSFont.systemFont(ofSize: 12, weight: .semibold),
                    .foregroundColor: CopilotTheme.brand,
                ]))
            }
            let label = wrappingLabel(text)
            card.addFullWidth(label)
        }
        attachCard(card)
    }

    private func addSuggestionCard(index: Int, draft: DraftPayload) {
        let card = CardView(
            background: CopilotTheme.brandSoft,
            border: CopilotTheme.brandSoftBorder,
            borderWidth: 1
        )
        let title = NSMutableAttributedString()
        title.append(NSAttributedString(string: "回复 \(index + 1)", attributes: [
            .font: NSFont.systemFont(ofSize: 13, weight: .semibold),
            .foregroundColor: NSColor(hex: "#176540"),
        ]))
        if let scenario = draft.scenario, !scenario.isEmpty {
            title.append(NSAttributedString(string: "：\(scenario)", attributes: [
                .font: NSFont.systemFont(ofSize: 12),
                .foregroundColor: CopilotTheme.textSecondary,
                .paragraphStyle: paragraphStyle(lineSpacing: 3),
            ]))
        }
        card.addFullWidth(wrappingLabel(title))
        card.addFullWidth(wrappingLabel(attributedText(
            draft.reply_text,
            font: .systemFont(ofSize: 13),
            color: CopilotTheme.textPrimary,
            lineSpacing: 4
        )))
        if let warning = draft.risk_warning, !warning.isEmpty {
            let warningText = NSMutableAttributedString()
            warningText.append(NSAttributedString(string: "⚠ ", attributes: [
                .font: NSFont.systemFont(ofSize: 11.5, weight: .bold),
                .foregroundColor: CopilotTheme.warningText,
            ]))
            warningText.append(NSAttributedString(string: warning, attributes: [
                .font: NSFont.systemFont(ofSize: 11.5, weight: .medium),
                .foregroundColor: CopilotTheme.warningText,
                .paragraphStyle: paragraphStyle(lineSpacing: 3),
            ]))
            card.addFullWidth(wrappingLabel(warningText))
        }

        let row = NSStackView()
        row.orientation = .horizontal
        row.alignment = .centerY
        row.spacing = 8
        row.translatesAutoresizingMaskIntoConstraints = false
        let spacer = NSView()
        spacer.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        spacer.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        row.addArrangedSubview(spacer)

        let fillButton = CopilotButton(
            title: "放进微信",
            symbol: nil,
            style: .primary,
            height: 28,
            cornerRadius: 7,
            fontSize: 12,
            weight: .semibold,
            padding: 13,
            target: self,
            action: #selector(onFillWechat(_:))
        )
        fillButton.payload = draft.reply_text
        fillButton.toolTip = "仅填入微信输入框，不自动发送"
        let copyButton = CopilotButton(
            title: "复制",
            symbol: nil,
            style: .secondary,
            height: 28,
            cornerRadius: 7,
            fontSize: 12,
            weight: .medium,
            padding: 13,
            target: self,
            action: #selector(onCopyDraft(_:))
        )
        copyButton.payload = draft.reply_text
        copyButton.toolTip = "复制话术到剪贴板"
        row.addArrangedSubview(fillButton)
        row.addArrangedSubview(copyButton)
        card.addFullWidth(row)
        attachCard(card)
    }

    private func showPendingNotice(_ message: String) {
        lastTaskSummary = message
        renderCards(nextSteps: lastNextSteps, suggestions: lastSuggestions, taskSummary: message)
    }

    private func addNoticeCard(_ summary: String) {
        let pending = summary.hasPrefix("正在")
        let failure = !pending && (summary.hasPrefix("处理失败")
            || summary.hasPrefix("面板事件无效")
            || summary.hasPrefix("尚未识别")
            || summary.hasPrefix("销售助手返回数据无法解析"))
        let background: NSColor
        let border: NSColor
        let foreground: NSColor
        let markerColor: NSColor
        if pending {
            background = NSColor(hex: "#F8FAFB")
            border = CopilotTheme.cardBorder
            foreground = CopilotTheme.textSecondary
            markerColor = CopilotTheme.textSecondary
        } else if failure {
            background = NSColor(hex: "#FFF7EC")
            border = NSColor(hex: "#F0D7B5")
            foreground = NSColor(hex: "#8A5200")
            markerColor = CopilotTheme.warningText
        } else {
            background = NSColor(hex: "#F0F8F4")
            border = NSColor(hex: "#CFE4D8")
            foreground = NSColor(hex: "#2B5A44")
            markerColor = CopilotTheme.brand
        }

        let card = CardView(background: background, border: border)
        let row = NSStackView()
        row.orientation = .horizontal
        row.alignment = .top
        row.spacing = 8
        row.translatesAutoresizingMaskIntoConstraints = false

        if pending {
            let spinner = NSProgressIndicator()
            spinner.style = .spinning
            spinner.controlSize = .small
            spinner.isIndeterminate = true
            spinner.translatesAutoresizingMaskIntoConstraints = false
            spinner.widthAnchor.constraint(equalToConstant: 14).isActive = true
            spinner.heightAnchor.constraint(equalToConstant: 14).isActive = true
            spinner.startAnimation(nil)
            row.addArrangedSubview(spinner)
        } else {
            let iconName = failure ? "exclamationmark.triangle.fill" : "checkmark.circle.fill"
            let icon = NSImageView()
            icon.image = tintedSymbol(iconName, color: markerColor, pointSize: 13)
            icon.translatesAutoresizingMaskIntoConstraints = false
            icon.widthAnchor.constraint(equalToConstant: 15).isActive = true
            icon.heightAnchor.constraint(equalToConstant: 15).isActive = true
            row.addArrangedSubview(icon)
        }

        let label = wrappingLabel(attributedText(
            summary,
            font: .systemFont(ofSize: 12),
            color: foreground,
            lineSpacing: 3
        ))
        row.addArrangedSubview(label)
        label.widthAnchor.constraint(equalTo: row.widthAnchor, constant: -24).isActive = true
        card.addFullWidth(row)
        attachCard(card)
    }

    private func updateUsage(used: Int, limit: Int) {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.groupingSeparator = ","
        formatter.usesGroupingSeparator = true
        let usedText = formatter.string(from: NSNumber(value: used)) ?? "\(used)"
        let limitText = formatter.string(from: NSNumber(value: limit)) ?? "\(limit)"
        usageLabel.attributedStringValue = attributedText(
            "今日已用 \(usedText) / \(limitText) token",
            font: .monospacedDigitSystemFont(ofSize: 10.5, weight: .regular),
            color: CopilotTheme.textSecondary,
            lineSpacing: 0
        )
    }

    private func setActiveQuickAction(_ key: String) {
        activeQuickAction = key
        for (buttonKey, button) in quickButtons {
            button.style = buttonKey == key ? .primary : .pill
            button.needsDisplay = true
        }
    }

    @objc private func focusInput() {
        panel.makeKey()
        panel.makeFirstResponder(inputField)
    }

    @objc private func onSearch() {
        guard !currentRecipient.isEmpty else {
            showPendingNotice("尚未识别到当前微信会话，请先在微信打开聊天窗口。")
            return
        }
        showPendingNotice("正在检索知识库与历史案例…")
        emitEvent(OutboundEvent(
            event: "custom_task",
            recipient: currentRecipient,
            text: "请检索当前对话最相关的业务规则与历史案例，并给出要点总结。",
            action: nil
        ))
    }

    @objc private func onSettings() {
        let appURL = URL(fileURLWithPath: NSHomeDirectory() + "/Applications/Wbot.app")
        if FileManager.default.fileExists(atPath: appURL.path) {
            NSWorkspace.shared.open(appURL)
        } else if let host = NSWorkspace.shared.runningApplications.first(where: { $0.localizedName == "Wbot" || $0.bundleIdentifier == "local.wechat-mcp.host" }) {
            host.activate(options: [])
        }
    }

    @objc private func onFillWechat(_ sender: CopilotButton) {
        guard !sender.payload.isEmpty else { return }
        guard !currentRecipient.isEmpty else {
            showPendingNotice("尚未识别到当前微信会话，无法填入；请重新打开聊天窗口并生成建议。")
            return
        }
        showPendingNotice("正在填入微信输入框…")
        emitEvent(OutboundEvent(event: "fill_wechat", recipient: currentRecipient, text: sender.payload, action: nil))
    }

    @objc private func onCopyDraft(_ sender: CopilotButton) {
        guard !sender.payload.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(sender.payload, forType: .string)
        emitEvent(OutboundEvent(event: "copy", recipient: currentRecipient, text: sender.payload, action: nil))
    }

    @objc private func onQuickAction(_ sender: CopilotButton) {
        guard !currentRecipient.isEmpty else {
            showPendingNotice("尚未识别到当前微信会话，请先在微信打开聊天窗口。")
            return
        }
        let key = sender.payload.isEmpty ? "suggest" : sender.payload
        setActiveQuickAction(key)
        let title = sender.titleText.isEmpty ? "回复建议" : sender.titleText
        showPendingNotice("正在生成「\(title)」结果…")
        emitEvent(OutboundEvent(event: "quick_action", recipient: currentRecipient, text: nil, action: key))
    }

    @objc private func onSendTask() {
        let text = inputField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        guard !currentRecipient.isEmpty else {
            showPendingNotice("尚未识别到当前微信会话，请先在微信打开聊天窗口。")
            return
        }
        inputField.stringValue = ""
        showPendingNotice("正在处理自由指令…")
        emitEvent(OutboundEvent(event: "custom_task", recipient: currentRecipient, text: text, action: nil))
    }
}

// MARK: - 自检与主入口

func runSelfTest() -> Int32 {
    let screen = CGRect(x: 0, y: 0, width: 1440, height: 900)
    let panelSize = NSSize(width: 400, height: 640)
    let rightDocked = computeDockedOrigin(
        wechatCG: CGRect(x: 80, y: 100, width: 880, height: 640),
        panelSize: panelSize,
        primaryScreenHeight: 900,
        visibleFrame: screen
    )
    assert(rightDocked.x == 968, "应吸附在微信右侧 8px 处")

    let leftFallback = computeDockedOrigin(
        wechatCG: CGRect(x: 500, y: 100, width: 880, height: 640),
        panelSize: panelSize,
        primaryScreenHeight: 900,
        visibleFrame: screen
    )
    assert(leftFallback.x == 92, "右侧空间不足时应自动退让到微信左侧")

    // 窄屏自适应：1280 宽屏幕时可选右侧贴边宽度，不遮挡微信
    let narrowScreen = CGRect(x: 0, y: 0, width: 1280, height: 1024)
    let narrowRightSpace = narrowScreen.maxX - 4 - (33 + 880 + 8)
    let narrowDocked = computeDockedOrigin(
        wechatCG: CGRect(x: 33, y: 140, width: 880, height: 640),
        panelSize: NSSize(width: narrowRightSpace, height: 640),
        primaryScreenHeight: 1024,
        visibleFrame: narrowScreen
    )
    assert(narrowDocked.x == 921, "窄屏下应贴紧微信右侧且不遮挡")
    print("wechat_copilot self-test passed")
    return 0
}

#if COPILOT_UI_TEST
extension CopilotPanelController {
    func verifyReplyCards(output: URL) throws {
        let demoName = ProcessInfo.processInfo.environment["WBOT_TEST_NICKNAME"] ?? "示例 · 工作号"
        let sample = """
        {"type":"card","recipient":"周末读书会","account_label":"当前微信",
         "next_steps":[
           {"summary":"群里有人询问周末读书会的时间和地点。"},
           {"summary":"有成员第一次参加，询问是否需要提前报名以及能否带朋友。"},
           {"summary":"另一位成员提醒周六可能下雨，需要准备室内备选方案。"},
           {"summary":"有人询问本周读物的第三章是否要提前读完，并希望把讨论提纲发到群里。"}
         ],
         "suggestions":[
           {"label":"回复 1","scenario":"直接确认时间","reply_text":"周六下午两点见！地点还是上次那家书店，二楼靠窗的长桌。本周我们继续读第三章，提纲我今晚发到群里。如果下雨，我们会改到三楼室内阅读区，到时候再提醒大家。"},
           {"label":"回复 2","scenario":"邀请第一次参加的朋友","reply_text":"这周六下午两点，欢迎大家一起读书。第一次来的朋友可以提前十分钟到，我在书店门口等大家。如果周六下雨，我们会改到书店三楼的室内阅读区，到时候会在群里再提醒一次。带朋友来完全没问题，提前在群里说一声人数就好，方便我们留座位。","risk_warning":"发送前请确认到场时间，并核对室内备选场地是否可用。"}]}
        """
        let command = try JSONDecoder().decode(CopilotCommand.self, from: Data(sample.utf8))
        guard let key = aliasKey, key.hasPrefix("login_ui-test-"), let aliases else { fatalError() }
        defer { aliases.removeObject(forKey: key) }
        aliases.set(demoName, forKey: key)
        apply(command)
        precondition(accountLabel.stringValue == demoName && recipientLabel.stringValue == "周末读书会")
        panel.layoutIfNeeded()
        let cards = Array(contentStack.arrangedSubviews.suffix(2))
        precondition(cards.count == 2)
        for card in cards {
            precondition(card.layer?.borderWidth == 1 && card.layer?.borderColor == CopilotTheme.brandSoftBorder.cgColor)
            precondition(card.layer?.backgroundColor == CopilotTheme.brandSoft.cgColor)
        }
        func assertReplyCardsVisible(_ width: CGFloat) {
            panel.layoutIfNeeded()
            let visible = scrollView.contentView.bounds
            for card in cards {
                let frame = card.convert(card.bounds, to: scrollView.contentView)
                precondition(
                    frame.minY >= visible.minY - 1 && frame.maxY <= visible.maxY + 1,
                    "reply card clipped at width \(width): \(frame) visible=\(visible) panel=\(panel.frame)"
                )
            }
        }
        precondition(panel.frame.height > 640, "long replies must grow the panel beyond 640, got \(panel.frame.height)")
        assertReplyCardsVisible(panel.frame.width)
        for width: CGFloat in [320, 400] {
            resizePanelIfNeeded(width: width)
            panel.layoutIfNeeded()
            assertReplyCardsVisible(width)
            guard let root = panel.contentView,
                  let rep = root.bitmapImageRepForCachingDisplay(in: root.bounds) else { fatalError() }
            root.cacheDisplay(in: root.bounds, to: rep)
            try rep.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("copilot-\(Int(width)).png"))
        }
        aliases.removeObject(forKey: key)
        apply(command)
        precondition(accountLabel.stringValue == "当前微信")
        panel.orderOut(nil)
        print("Copilot account and card tests passed")
    }
}
let testApp = NSApplication.shared
testApp.setActivationPolicy(.prohibited)
try CopilotPanelController().verifyReplyCards(output: URL(fileURLWithPath: CommandLine.arguments[1]))
exit(0)
#endif

if CommandLine.arguments.contains("--self-test") {
    exit(runSelfTest())
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let controller = CopilotPanelController()

DispatchQueue.global(qos: .userInitiated).async {
    while let line = readLine() {
        guard let data = line.data(using: .utf8),
              let cmd = try? JSONDecoder().decode(CopilotCommand.self, from: data)
        else { continue }
        DispatchQueue.main.async {
            controller.apply(cmd)
        }
    }
    DispatchQueue.main.async {
        app.terminate(nil)
    }
}

app.run()
