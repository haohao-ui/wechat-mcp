// Theme.swift: Design tokens and reusable UI components.
// Minimum deployment target: macOS 12.0
import Foundation
import AppKit

// MARK: - Color Hex Conversion

extension NSColor {
    /// Convenience initializer to create an sRGB NSColor from a hex string (e.g. "#12A37A" or "12A37A").
    public convenience init(hex: String) {
        var cleanHex = hex.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        if cleanHex.hasPrefix("#") {
            cleanHex.removeFirst()
        }
        guard cleanHex.count == 6, let rgb = UInt64(cleanHex, radix: 16) else {
            self.init(srgbRed: 0, green: 0, blue: 0, alpha: 1)
            return
        }
        let r = CGFloat((rgb >> 16) & 0xFF) / 255.0
        let g = CGFloat((rgb >> 8) & 0xFF) / 255.0
        let b = CGFloat(rgb & 0xFF) / 255.0
        self.init(srgbRed: r, green: g, blue: b, alpha: 1.0)
    }

    /// Converts this color to its uppercase sRGB hex representation (e.g. "#12A37A").
    public var hexString: String {
        guard let rgbColor = usingColorSpace(.sRGB) else { return "#000000" }
        let r = Int(round(rgbColor.redComponent * 255.0))
        let g = Int(round(rgbColor.greenComponent * 255.0))
        let b = Int(round(rgbColor.blueComponent * 255.0))
        return String(format: "#%02X%02X%02X", r, g, b)
    }
}

// MARK: - Design Tokens

public enum Theme {
    public struct Colors {
        // 主按钮 (Primary Button)
        public static let primaryButtonDefaultHex       = "#1E7A4D"
        public static let primaryButtonHoverHex         = "#176540"
        public static let primaryButtonTextHex          = "#FFFFFF"
        public static let primaryButtonDisabledBgHex    = "#F4F5F7"
        public static let primaryButtonDisabledTextHex  = "#6B7280"

        public static let primaryButtonDefault      = NSColor(hex: primaryButtonDefaultHex)
        public static let primaryButtonHover        = NSColor(hex: primaryButtonHoverHex)
        public static let primaryButtonText         = NSColor(hex: primaryButtonTextHex)
        public static let primaryButtonDisabledBg   = NSColor(hex: primaryButtonDisabledBgHex)
        public static let primaryButtonDisabledText = NSColor(hex: primaryButtonDisabledTextHex)

        // 品牌色 (Brand Colors)
        public static let brandHex      = "#1E7A4D"
        public static let brandLightHex = "#E6F4EC"

        public static let brand      = NSColor(hex: brandHex)
        public static let brandLight = NSColor(hex: brandLightHex)

        // 输入框背景与状态 (Input Backgrounds & Borders)
        public static let inputBackgroundHex            = "#FFFFFF"
        public static let inputDisabledBackgroundHex    = "#F7F8FA"
        public static let inputBorderHex        = "#C9CDD4"
        public static let inputErrorBorderHex   = "#E5484D"
        public static let inputErrorTextHex     = "#B73A3E"
        public static let inputDisabledBgHex    = "#F4F5F7"
        public static let inputDisabledTextHex  = "#6B7280"

        public static let inputBackground       = NSColor(hex: inputBackgroundHex)
        public static let inputDisabledBackground = NSColor(hex: inputDisabledBackgroundHex)
        public static let inputBorder       = NSColor(hex: inputBorderHex)
        public static let inputErrorBorder  = NSColor(hex: inputErrorBorderHex)
        public static let inputErrorText    = NSColor(hex: inputErrorTextHex)
        public static let inputDisabledBg   = NSColor(hex: inputDisabledBgHex)
        public static let inputDisabledText = NSColor(hex: inputDisabledTextHex)

        // 四种状态颜色 (圆点 / 文字 / 底色)
        // 正常 (Normal)
        public static let statusNormalDotHex    = "#1AAD78"
        public static let statusNormalTextHex   = "#127954"
        public static let statusNormalBgHex     = "#E4F5EF"

        public static let statusNormalDot   = NSColor(hex: statusNormalDotHex)
        public static let statusNormalText  = NSColor(hex: statusNormalTextHex)
        public static let statusNormalBg    = NSColor(hex: statusNormalBgHex)

        // 注意 (Warning)
        public static let statusWarningDotHex   = "#E08E0B"
        public static let statusWarningTextHex  = "#925C07"
        public static let statusWarningBgHex    = "#FBF1E2"

        public static let statusWarningDot  = NSColor(hex: statusWarningDotHex)
        public static let statusWarningText = NSColor(hex: statusWarningTextHex)
        public static let statusWarningBg   = NSColor(hex: statusWarningBgHex)

        // 异常 (Error)
        public static let statusErrorDotHex     = "#E5484D"
        public static let statusErrorTextHex    = "#B73A3E"
        public static let statusErrorBgHex      = "#FCE9EA"

        public static let statusErrorDot    = NSColor(hex: statusErrorDotHex)
        public static let statusErrorText   = NSColor(hex: statusErrorTextHex)
        public static let statusErrorBg     = NSColor(hex: statusErrorBgHex)

        // 未启用 (Inactive)
        public static let statusInactiveDotHex  = "#9AA0A6"
        public static let statusInactiveTextHex = "#6C7074"
        public static let statusInactiveBgHex   = "#F3F4F4"

        public static let statusInactiveDot     = NSColor(hex: statusInactiveDotHex)
        public static let statusInactiveText    = NSColor(hex: statusInactiveTextHex)
        public static let statusInactiveBg      = NSColor(hex: statusInactiveBgHex)

        // 页面骨架（对齐 11-14 效果图：浅色 + 白卡片）
        public static let pageBackgroundHex   = "#F2F3F5"
        public static let cardBackgroundHex   = "#FFFFFF"
        public static let cardBorderHex       = "#E3E5E8"
        public static let textPrimaryHex      = "#1F2329"
        public static let textSecondaryHex    = "#646A73"
        public static let selectedRowBackgroundHex = "#E6F4EC"
        public static let sidebarBackgroundHex = "#F2F3F5"

        public static let pageBackground   = NSColor(hex: pageBackgroundHex)
        public static let cardBackground   = NSColor(hex: cardBackgroundHex)
        public static let cardBorder       = NSColor(hex: cardBorderHex)
        public static let textPrimary      = NSColor(hex: textPrimaryHex)
        public static let textSecondary    = NSColor(hex: textSecondaryHex)
        public static let selectedRowBackground = NSColor(hex: selectedRowBackgroundHex)
        public static let sidebarBackground = NSColor(hex: sidebarBackgroundHex)
    }
}

// MARK: - Status Tokens Enum

public enum ThemeStatus: String, CaseIterable {
    case normal = "正常"
    case warning = "注意"
    case error = "异常"
    case inactive = "未启用"

    public var title: String {
        switch self {
        case .normal: return L10n.t(.tagNormal)
        case .warning: return L10n.t(.tagAttention)
        case .error: return L10n.t(.tagError)
        case .inactive: return L10n.t(.tagOff)
        }
    }

    public var dotColor: NSColor {
        switch self {
        case .normal:   return Theme.Colors.statusNormalDot
        case .warning:  return Theme.Colors.statusWarningDot
        case .error:    return Theme.Colors.statusErrorDot
        case .inactive: return Theme.Colors.statusInactiveDot
        }
    }

    public var textColor: NSColor {
        switch self {
        case .normal:   return Theme.Colors.statusNormalText
        case .warning:  return Theme.Colors.statusWarningText
        case .error:    return Theme.Colors.statusErrorText
        case .inactive: return Theme.Colors.statusInactiveText
        }
    }

    public var backgroundColor: NSColor {
        switch self {
        case .normal:   return Theme.Colors.statusNormalBg
        case .warning:  return Theme.Colors.statusWarningBg
        case .error:    return Theme.Colors.statusErrorBg
        case .inactive: return Theme.Colors.statusInactiveBg
        }
    }

    public var dotHex: String {
        switch self {
        case .normal:   return Theme.Colors.statusNormalDotHex
        case .warning:  return Theme.Colors.statusWarningDotHex
        case .error:    return Theme.Colors.statusErrorDotHex
        case .inactive: return Theme.Colors.statusInactiveDotHex
        }
    }

    public var textHex: String {
        switch self {
        case .normal:   return Theme.Colors.statusNormalTextHex
        case .warning:  return Theme.Colors.statusWarningTextHex
        case .error:    return Theme.Colors.statusErrorTextHex
        case .inactive: return Theme.Colors.statusInactiveTextHex
        }
    }

    public var backgroundHex: String {
        switch self {
        case .normal:   return Theme.Colors.statusNormalBgHex
        case .warning:  return Theme.Colors.statusWarningBgHex
        case .error:    return Theme.Colors.statusErrorBgHex
        case .inactive: return Theme.Colors.statusInactiveBgHex
        }
    }
}

// MARK: - Reusable UI Components

// 1. 主按钮 (Primary Button)
public final class ThemePrimaryButton: NSButton {
    private var trackingArea: NSTrackingArea?
    private var isHovered: Bool = false

    public override var isEnabled: Bool {
        didSet {
            updateAppearance()
        }
    }

    public override var title: String {
        didSet {
            updateAttributedTitle()
        }
    }

    public init(title: String, target: AnyObject? = nil, action: Selector? = nil) {
        super.init(frame: .zero)
        self.target = target
        self.action = action
        self.title = title
        setup()
    }

    public required init?(coder: NSCoder) {
        super.init(coder: coder)
        setup()
    }

    private func setup() {
        wantsLayer = true
        isBordered = false
        layer?.cornerRadius = 8
        layer?.masksToBounds = true
        focusRingType = .none
        bezelStyle = .regularSquare
        setButtonType(.momentaryPushIn)
        updateAppearance()
    }

    public override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let existing = trackingArea {
            removeTrackingArea(existing)
        }
        let area = NSTrackingArea(
            rect: bounds,
            options: [.mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(area)
        trackingArea = area
    }

    public override func mouseEntered(with event: NSEvent) {
        super.mouseEntered(with: event)
        guard isEnabled else { return }
        isHovered = true
        updateAppearance()
    }

    public override func mouseExited(with event: NSEvent) {
        super.mouseExited(with: event)
        isHovered = false
        updateAppearance()
    }

    private func updateAppearance() {
        if !isEnabled {
            layer?.backgroundColor = Theme.Colors.primaryButtonDisabledBg.cgColor
        } else if isHovered {
            layer?.backgroundColor = Theme.Colors.primaryButtonHover.cgColor
        } else {
            layer?.backgroundColor = Theme.Colors.primaryButtonDefault.cgColor
        }
        updateAttributedTitle()
    }

    private func updateAttributedTitle() {
        let color = isEnabled ? Theme.Colors.primaryButtonText : Theme.Colors.primaryButtonDisabledText
        let font = NSFont.systemFont(ofSize: 13, weight: .medium)
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = .center
        let attr = NSAttributedString(string: title, attributes: [
            .foregroundColor: color,
            .font: font,
            .paragraphStyle: paragraph
        ])
        self.attributedTitle = attr
    }

    public override var intrinsicContentSize: NSSize {
        let base = super.intrinsicContentSize
        return NSSize(width: max(base.width + 24, 76), height: 32)
    }
}

// 1b. 次要按钮 (Secondary Button)：白底描边圆角 8，危险操作红字
// 带 hover / pressed / disabled 状态，供总览页标题栏和诊断行等统一复用。
public final class ThemeSecondaryButton: NSButton {
    public var isDestructive: Bool = false {
        didSet { updateAppearance() }
    }

    /// 可选文字/描边覆盖，用于诊断行等品牌绿按钮。
    public var labelColorOverride: NSColor? {
        didSet { updateAppearance() }
    }
    public var borderColorOverride: NSColor? {
        didSet { updateAppearance() }
    }
    public var minimumHeight: CGFloat = 32 {
        didSet { invalidateIntrinsicContentSize() }
    }
    public var horizontalPadding: CGFloat = 24 {
        didSet { invalidateIntrinsicContentSize() }
    }
    public var fontSize: CGFloat = 13 {
        didSet { updateAppearance() }
    }

    /// 可测试的交互状态：hover 由 tracking area 驱动，pressed 由 highlight/mouseDown 驱动。
    public private(set) var isHovered: Bool = false
    public private(set) var isPressed: Bool = false
    private var trackingArea: NSTrackingArea?

    public override var isEnabled: Bool {
        didSet {
            if !isEnabled {
                isHovered = false
                isPressed = false
            }
            updateAppearance()
        }
    }

    public override var title: String {
        didSet {
            updateAppearance()
            invalidateIntrinsicContentSize()
        }
    }

    public init(
        title: String,
        target: AnyObject? = nil,
        action: Selector? = nil,
        isDestructive: Bool = false,
        labelColor: NSColor? = nil,
        borderColor: NSColor? = nil,
        minimumHeight: CGFloat = 32,
        horizontalPadding: CGFloat = 24,
        fontSize: CGFloat = 13
    ) {
        self.isDestructive = isDestructive
        self.labelColorOverride = labelColor
        self.borderColorOverride = borderColor
        self.minimumHeight = minimumHeight
        self.horizontalPadding = horizontalPadding
        self.fontSize = fontSize
        super.init(frame: .zero)
        self.target = target
        self.action = action
        self.title = title
        setup()
    }

    public required init?(coder: NSCoder) {
        super.init(coder: coder)
        setup()
    }

    private func setup() {
        wantsLayer = true
        isBordered = false
        bezelStyle = .regularSquare
        setButtonType(.momentaryPushIn)
        focusRingType = .none
        layer?.cornerRadius = 8
        layer?.borderWidth = 1
        layer?.masksToBounds = true
        updateAppearance()
    }

    // MARK: Testable appearance resolution

    var appearanceBackgroundColor: NSColor {
        if !isEnabled { return Theme.Colors.inputDisabledBg }
        if isPressed {
            return isDestructive ? Theme.Colors.statusErrorBg : Theme.Colors.brand.withAlphaComponent(0.18)
        }
        if isHovered {
            return isDestructive ? Theme.Colors.statusErrorBg : Theme.Colors.brandLight
        }
        return Theme.Colors.cardBackground
    }

    var appearanceBorderColor: NSColor {
        if !isEnabled { return Theme.Colors.cardBorder.withAlphaComponent(0.7) }
        if isPressed || isHovered {
            return isDestructive ? Theme.Colors.inputErrorText : Theme.Colors.brand
        }
        return borderColorOverride ?? Theme.Colors.cardBorder
    }

    var appearanceTextColor: NSColor {
        if !isEnabled { return Theme.Colors.inputDisabledText }
        if isDestructive { return Theme.Colors.inputErrorText }
        if isPressed { return Theme.Colors.primaryButtonHover }
        if isHovered {
            if labelColorOverride == Theme.Colors.brand { return Theme.Colors.primaryButtonHover }
            return Theme.Colors.brand
        }
        return labelColorOverride ?? Theme.Colors.textPrimary
    }

    // MARK: Interaction

    public override func updateTrackingAreas() {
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

    public override func mouseEntered(with event: NSEvent) {
        super.mouseEntered(with: event)
        guard isEnabled else { return }
        isHovered = true
        updateAppearance()
    }

    public override func mouseExited(with event: NSEvent) {
        super.mouseExited(with: event)
        isHovered = false
        isPressed = false
        updateAppearance()
    }

    public override func highlight(_ flag: Bool) {
        isPressed = flag && isEnabled
        updateAppearance()
    }

    public override func mouseDown(with event: NSEvent) {
        guard isEnabled else { return }
        isPressed = true
        updateAppearance()
        super.mouseDown(with: event)
        isPressed = false
        updateAppearance()
    }

    public override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil {
            isHovered = false
            isPressed = false
            updateAppearance()
        }
        super.viewWillMove(toWindow: newWindow)
    }

    /// 命中区域为完整 bounds，避免圆角/自绘区域导致边缘点击失效。
    public override func hitTest(_ point: NSPoint) -> NSView? {
        guard !isHiddenOrHasHiddenAncestor, alphaValue > 0 else { return nil }
        let local = superview.map { convert(point, from: $0) } ?? point
        return bounds.contains(local) ? self : nil
    }

    public override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        appearanceBackgroundColor.setFill()
        path.fill()
        appearanceBorderColor.setStroke()
        path.lineWidth = 1
        path.stroke()

        let p = NSMutableParagraphStyle()
        p.alignment = .center
        let attr = NSAttributedString(string: title, attributes: [
            .foregroundColor: appearanceTextColor,
            .font: NSFont.systemFont(ofSize: fontSize, weight: .medium),
            .paragraphStyle: p
        ])
        let size = attr.size()
        let rect = NSRect(x: 0, y: (bounds.height - size.height) / 2, width: bounds.width, height: size.height)
        attr.draw(in: rect)
    }

    private func updateAppearance() {
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.borderWidth = 1
        layer?.masksToBounds = true
        layer?.backgroundColor = appearanceBackgroundColor.cgColor
        layer?.borderColor = appearanceBorderColor.cgColor
        let p = NSMutableParagraphStyle()
        p.alignment = .center
        attributedTitle = NSAttributedString(string: title, attributes: [
            .foregroundColor: appearanceTextColor,
            .font: NSFont.systemFont(ofSize: fontSize, weight: .medium),
            .paragraphStyle: p
        ])
        needsDisplay = true
    }

    public override var intrinsicContentSize: NSSize {
        let base = super.intrinsicContentSize
        return NSSize(width: max(base.width + horizontalPadding, 52), height: max(base.height + 8, minimumHeight))
    }
}

// 2. 状态标签 (Status Tag)
public final class ThemeStatusTag: NSView {
    public var status: ThemeStatus {
        didSet { updateContent() }
    }
    public var customText: String? {
        didSet { updateContent() }
    }
    public var showsDot: Bool = true {
        didSet {
            dotView.isHidden = !showsDot
            invalidateIntrinsicContentSize()
        }
    }

    private let dotView = NSView()
    private let titleLabel = NSTextField(labelWithString: "")

    public init(status: ThemeStatus, customText: String? = nil, showsDot: Bool = true) {
        self.status = status
        self.customText = customText
        self.showsDot = showsDot
        super.init(frame: .zero)
        setup()
    }

    public required init?(coder: NSCoder) {
        self.status = .normal
        super.init(coder: coder)
        setup()
    }

    private func setup() {
        wantsLayer = true
        layer?.cornerRadius = 11
        layer?.masksToBounds = true

        dotView.wantsLayer = true
        dotView.layer?.cornerRadius = 3.5
        dotView.layer?.masksToBounds = true
        dotView.translatesAutoresizingMaskIntoConstraints = false

        titleLabel.isBezeled = false
        titleLabel.isEditable = false
        titleLabel.drawsBackground = false
        titleLabel.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        titleLabel.translatesAutoresizingMaskIntoConstraints = false

        addSubview(dotView)
        addSubview(titleLabel)

        NSLayoutConstraint.activate([
            dotView.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8),
            dotView.centerYAnchor.constraint(equalTo: centerYAnchor),
            dotView.widthAnchor.constraint(equalToConstant: 7),
            dotView.heightAnchor.constraint(equalToConstant: 7),

            titleLabel.leadingAnchor.constraint(equalTo: dotView.trailingAnchor, constant: 6),
            titleLabel.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8),
            titleLabel.centerYAnchor.constraint(equalTo: centerYAnchor),

            heightAnchor.constraint(equalToConstant: 22)
        ])

        updateContent()
    }

    private func updateContent() {
        layer?.backgroundColor = status.backgroundColor.cgColor
        dotView.layer?.backgroundColor = status.dotColor.cgColor
        titleLabel.textColor = status.textColor
        titleLabel.stringValue = customText ?? status.title
        dotView.isHidden = !showsDot
    }
}

// 3. 状态横幅 (Status Banner)
public final class ThemeStatusBanner: NSView {
    public var status: ThemeStatus {
        didSet { updateAppearance() }
    }

    public var titleText: String {
        didSet { titleLabel.stringValue = titleText }
    }

    public var messageText: String {
        didSet { messageLabel.stringValue = messageText }
    }

    private let indicatorDot = NSView()
    private let titleLabel = NSTextField(wrappingLabelWithString: "")
    private let messageLabel = NSTextField(wrappingLabelWithString: "")
    public private(set) var actionButton: NSButton?

    public init(
        status: ThemeStatus,
        title: String,
        message: String,
        actionTitle: String? = nil,
        actionTarget: AnyObject? = nil,
        actionSelector: Selector? = nil
    ) {
        self.status = status
        self.titleText = title
        self.messageText = message
        if let actionTitle = actionTitle {
            let btn = NSButton(title: actionTitle, target: actionTarget, action: actionSelector)
            btn.bezelStyle = .rounded
            self.actionButton = btn
        } else {
            self.actionButton = nil
        }
        super.init(frame: .zero)
        setup()
    }

    public required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func setup() {
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.borderWidth = 1
        layer?.masksToBounds = true

        indicatorDot.wantsLayer = true
        indicatorDot.layer?.cornerRadius = 4
        indicatorDot.translatesAutoresizingMaskIntoConstraints = false

        titleLabel.font = NSFont.systemFont(ofSize: 13, weight: .semibold)
        titleLabel.isEditable = false
        titleLabel.isBezeled = false
        titleLabel.drawsBackground = false
        titleLabel.stringValue = titleText
        titleLabel.translatesAutoresizingMaskIntoConstraints = false

        messageLabel.font = NSFont.systemFont(ofSize: 12, weight: .regular)
        messageLabel.isEditable = false
        messageLabel.isBezeled = false
        messageLabel.drawsBackground = false
        messageLabel.stringValue = messageText
        messageLabel.translatesAutoresizingMaskIntoConstraints = false

        let textStack = NSStackView(views: [titleLabel, messageLabel])
        textStack.orientation = .vertical
        textStack.alignment = .leading
        textStack.spacing = 3
        textStack.translatesAutoresizingMaskIntoConstraints = false

        let rowStack = NSStackView()
        rowStack.orientation = .horizontal
        rowStack.alignment = .centerY
        rowStack.spacing = 10
        rowStack.translatesAutoresizingMaskIntoConstraints = false

        rowStack.addArrangedSubview(indicatorDot)
        rowStack.addArrangedSubview(textStack)

        if let btn = actionButton {
            btn.translatesAutoresizingMaskIntoConstraints = false
            rowStack.addArrangedSubview(btn)
        }

        addSubview(rowStack)

        NSLayoutConstraint.activate([
            indicatorDot.widthAnchor.constraint(equalToConstant: 8),
            indicatorDot.heightAnchor.constraint(equalToConstant: 8),

            rowStack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            rowStack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            rowStack.topAnchor.constraint(equalTo: topAnchor, constant: 10),
            rowStack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10),
        ])

        updateAppearance()
    }

    private func updateAppearance() {
        layer?.backgroundColor = status.backgroundColor.cgColor
        layer?.borderColor = status.dotColor.withAlphaComponent(0.35).cgColor
        indicatorDot.layer?.backgroundColor = status.dotColor.cgColor
        titleLabel.textColor = status.textColor
        messageLabel.textColor = status.textColor
    }
}

// 4. 二次确认弹窗 (Confirm Dialog)
public final class ThemeConfirmDialog: NSObject {
    private let alert: NSAlert
    private let checkbox: NSButton
    private weak var confirmButton: NSButton?

    public init(
        title: String,
        message: String,
        checkboxText: String,
        confirmTitle: String = "确认",
        cancelTitle: String = "取消"
    ) {
        alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = message

        let confirmBtn = alert.addButton(withTitle: confirmTitle)
        alert.addButton(withTitle: cancelTitle)

        checkbox = NSButton(checkboxWithTitle: checkboxText, target: nil, action: nil)
        checkbox.state = .off
        checkbox.font = NSFont.systemFont(ofSize: 12)
        checkbox.sizeToFit()

        let container = NSView(frame: NSRect(x: 0, y: 0, width: max(checkbox.bounds.width + 16, 320), height: checkbox.bounds.height + 6))
        checkbox.frame.origin = CGPoint(x: 0, y: 2)
        container.addSubview(checkbox)
        alert.accessoryView = container

        self.confirmButton = confirmBtn
        confirmBtn.isEnabled = false // 初始必须勾选才可确认

        super.init()
        checkbox.target = self
        checkbox.action = #selector(checkboxChanged(_:))
    }

    @objc private func checkboxChanged(_ sender: NSButton) {
        confirmButton?.isEnabled = (sender.state == .on)
    }

    /// 显示模态确认弹窗，只有在用户勾选了复选框并点击确认按钮时才返回 true。
    public func runModal() -> Bool {
        let res = alert.runModal()
        return res == .alertFirstButtonReturn && checkbox.state == .on
    }

    @discardableResult
    public static func show(
        title: String,
        message: String,
        checkboxText: String,
        confirmTitle: String = "确认",
        cancelTitle: String = "取消"
    ) -> Bool {
        let dialog = ThemeConfirmDialog(
            title: title,
            message: message,
            checkboxText: checkboxText,
            confirmTitle: confirmTitle,
            cancelTitle: cancelTitle
        )
        return dialog.runModal()
    }
}

// Keep the field editor, placeholder and inactive title on the same baseline.
// The outer border owns the padding. Never compress a native single-line cell.
extension NSTextField {
    func preserveSingleLineHeight() {
        usesSingleLineMode = true
        setContentHuggingPriority(.required, for: .vertical)
        setContentCompressionResistancePriority(.required, for: .vertical)
    }

    func embedSingleLine(in host: NSView, inset: CGFloat, leading: CGFloat? = nil) {
        preserveSingleLineHeight()
        translatesAutoresizingMaskIntoConstraints = false
        host.addSubview(self)
        NSLayoutConstraint.activate([
            leadingAnchor.constraint(equalTo: host.leadingAnchor, constant: leading ?? inset),
            trailingAnchor.constraint(equalTo: host.trailingAnchor, constant: -inset),
            centerYAnchor.constraint(equalTo: host.centerYAnchor),
            topAnchor.constraint(greaterThanOrEqualTo: host.topAnchor, constant: 3),
            host.heightAnchor.constraint(greaterThanOrEqualToConstant: 32)
        ])
    }
}

// 5. 自绘描边输入框 (ThemeTextField - 自绘描边与状态切换)
public final class ThemeTextField: NSView {
    public enum State {
        case normal
        case error
        case disabled
    }

    public var state: State = .normal {
        didSet { updateAppearance() }
    }

    public let textField: NSTextField
    private var showsFocus = false

    // AppKit installs a shared field editor for clicks and keyboard navigation.
    // Observe the actual first responder, including focus before any keystroke.
    public override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        let center = NotificationCenter.default
        center.removeObserver(self, name: NSWindow.didUpdateNotification, object: nil)
        if let window {
            center.addObserver(self, selector: #selector(syncFocus), name: NSWindow.didUpdateNotification, object: window)
        }
        syncFocus()
    }

    @objc private func syncFocus() {
        let focused = textField.currentEditor().map { $0 === window?.firstResponder } ?? false
        guard focused != showsFocus else { return }
        showsFocus = focused
        updateBorder()
    }

    private func updateBorder() {
        let color: NSColor
        switch state {
        case .normal: color = showsFocus ? Theme.Colors.brand : Theme.Colors.inputBorder
        case .disabled: color = Theme.Colors.inputBorder
        case .error: color = Theme.Colors.inputErrorBorder
        }
        layer?.borderColor = color.cgColor
    }

    public override func mouseDown(with event: NSEvent) {
        // Padding is part of the click target. The native field still owns
        // text selection, IME input, search clear and combo-box interactions.
        if textField.isEnabled && textField.isEditable {
            window?.makeFirstResponder(textField)
        } else {
            super.mouseDown(with: event)
        }
    }

    public var stringValue: String {
        get { textField.stringValue }
        set { textField.stringValue = newValue }
    }

    public var placeholderString: String? {
        get { textField.placeholderString }
        set {
            if let text = newValue {
                textField.placeholderAttributedString = NSAttributedString(
                    string: text,
                    attributes: [
                        .foregroundColor: Theme.Colors.textSecondary,
                        .font: NSFont.systemFont(ofSize: 13)
                    ]
                )
            } else {
                textField.placeholderAttributedString = nil
            }
        }
    }

    public var isEditable: Bool {
        get { textField.isEditable }
        set {
            textField.isEditable = newValue
            if !newValue && state != .error {
                state = .disabled
            } else if newValue && state == .disabled {
                state = .normal
            }
        }
    }

    public convenience init(placeholder: String? = nil) {
        self.init(placeholder: placeholder, field: NSTextField())
    }

    init(placeholder: String?, field: NSTextField) {
        self.textField = field
        super.init(frame: .zero)
        self.placeholderString = placeholder
        setup()
    }

    public required init?(coder: NSCoder) {
        self.textField = NSTextField()
        super.init(coder: coder)
        setup()
    }

    private func setup() {
        wantsLayer = true
        layer?.cornerRadius = 6
        layer?.borderWidth = 1.0
        layer?.masksToBounds = true

        textField.isBordered = false
        textField.isBezeled = false
        textField.drawsBackground = false
        textField.focusRingType = .none
        textField.font = NSFont.systemFont(ofSize: 13)
        textField.textColor = Theme.Colors.textPrimary
        if let search = textField as? NSSearchField {
            // On Monterey a borderless search cell paints its magnifier at
            // the same origin as the field editor. Reserve a separate slot.
            (search.cell as? NSSearchFieldCell)?.searchButtonCell = nil
            let icon = NSImageView()
            icon.image = NSImage(systemSymbolName: "magnifyingglass", accessibilityDescription: nil)
            icon.contentTintColor = Theme.Colors.textSecondary
            icon.translatesAutoresizingMaskIntoConstraints = false
            addSubview(icon)
            NSLayoutConstraint.activate([
                icon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
                icon.centerYAnchor.constraint(equalTo: centerYAnchor),
                icon.widthAnchor.constraint(equalToConstant: 14),
                icon.heightAnchor.constraint(equalToConstant: 14)
            ])
            search.embedSingleLine(in: self, inset: 6, leading: 29)
        } else {
            textField.embedSingleLine(in: self, inset: 9)
        }

        updateAppearance()
    }

    private func updateAppearance() {
        updateBorder()
        switch state {
        case .normal:
            layer?.backgroundColor = Theme.Colors.inputBackground.cgColor
            textField.textColor = Theme.Colors.textPrimary
            textField.isEditable = true
        case .error:
            layer?.backgroundColor = Theme.Colors.inputBackground.cgColor
            textField.textColor = Theme.Colors.inputErrorText
            textField.isEditable = true
        case .disabled:
            layer?.backgroundColor = Theme.Colors.inputDisabledBackground.cgColor
            textField.textColor = Theme.Colors.inputDisabledText
            textField.isEditable = false
        }
    }
}

// 6. 表单字段封装 (ThemeFormField - 包含标签、输入框、说明和错误提示)
public final class ThemeFormField: NSView {
    public let label = NSTextField(labelWithString: "")
    public let input: ThemeTextField
    public let helperLabel = NSTextField(wrappingLabelWithString: "")
    public let errorLabel = NSTextField(wrappingLabelWithString: "")

    public convenience init(label title: String, placeholder: String? = nil, helper: String? = nil) {
        self.init(label: title, placeholder: placeholder, helper: helper, field: NSTextField())
    }

    init(label title: String, placeholder: String?, helper: String? = nil, field: NSTextField) {
        self.input = ThemeTextField(placeholder: placeholder, field: field)
        super.init(frame: .zero)
        self.label.stringValue = title
        if let helper = helper {
            self.helperLabel.stringValue = helper
        }
        setup()
    }

    public required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func setup() {
        label.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        label.textColor = Theme.Colors.textPrimary
        label.translatesAutoresizingMaskIntoConstraints = false

        helperLabel.font = NSFont.systemFont(ofSize: 11, weight: .regular)
        helperLabel.textColor = Theme.Colors.textSecondary
        helperLabel.translatesAutoresizingMaskIntoConstraints = false

        errorLabel.font = NSFont.systemFont(ofSize: 11, weight: .medium)
        errorLabel.textColor = Theme.Colors.inputErrorText
        errorLabel.translatesAutoresizingMaskIntoConstraints = false
        errorLabel.isHidden = true

        input.translatesAutoresizingMaskIntoConstraints = false

        let stack = NSStackView(views: [label, input, errorLabel, helperLabel])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 6
        stack.translatesAutoresizingMaskIntoConstraints = false

        addSubview(stack)

        NSLayoutConstraint.activate([
            input.widthAnchor.constraint(equalTo: stack.widthAnchor),
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor)
        ])
    }

    public func setNormal(helper: String? = nil) {
        input.state = .normal
        errorLabel.isHidden = true
        if let helper = helper {
            helperLabel.stringValue = helper
        }
        helperLabel.isHidden = helperLabel.stringValue.isEmpty
    }

    public func setError(_ message: String) {
        input.state = .error
        errorLabel.stringValue = message
        errorLabel.isHidden = false
        helperLabel.isHidden = true
    }

    public func setDisabled(helper: String? = nil) {
        input.state = .disabled
        errorLabel.isHidden = true
        if let helper = helper {
            helperLabel.stringValue = helper
        }
        helperLabel.isHidden = helperLabel.stringValue.isEmpty
    }
}


// 7. 自定义绘制分段单元（选中浅绿底绿字，未选中白底深字，高 28，圆角 8）
public final class ThemeSegmentedCell: NSSegmentedCell {
    public override func draw(withFrame cellFrame: NSRect, in controlView: NSView) {
        Theme.Colors.cardBackground.setFill()
        cellFrame.fill()
        super.draw(withFrame: cellFrame, in: controlView)
    }

    public override func drawSegment(_ segment: Int, inFrame frame: NSRect, with controlView: NSView) {
        let isSel = isSelected(forSegment: segment)
        let bg = isSel ? Theme.Colors.brandLight : Theme.Colors.cardBackground
        bg.setFill()
        frame.fill()

        if !isSel && segment < segmentCount - 1 && !isSelected(forSegment: segment + 1) {
            let divRect = NSRect(x: frame.maxX - 1, y: frame.minY, width: 1, height: frame.height)
            Theme.Colors.cardBorder.setFill()
            divRect.fill()
        }

        let segImage = image(forSegment: segment)
        let labelText = label(forSegment: segment) ?? ""
        let textColor = isSel ? Theme.Colors.brand : Theme.Colors.textPrimary
        let font = self.font ?? NSFont.systemFont(ofSize: 12, weight: .medium)

        let hasImage = (segImage != nil)
        let hasText = !labelText.isEmpty

        var textSize = CGSize.zero
        var attrString: NSAttributedString?
        if hasText {
            let paragraph = NSMutableParagraphStyle()
            paragraph.alignment = hasImage ? .left : .center
            let attrs: [NSAttributedString.Key: Any] = [
                .foregroundColor: textColor,
                .font: font,
                .paragraphStyle: paragraph
            ]
            let str = NSAttributedString(string: labelText, attributes: attrs)
            attrString = str
            textSize = str.size()
        }

        func renderImage(_ img: NSImage, in rect: NSRect) {
            if img.isTemplate {
                if let tinted = img.copy() as? NSImage {
                    tinted.lockFocus()
                    (isSel ? Theme.Colors.brand : Theme.Colors.textPrimary).set()
                    NSRect(origin: .zero, size: tinted.size).fill(using: .sourceAtop)
                    tinted.unlockFocus()
                    tinted.isTemplate = false
                    tinted.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1.0)
                    return
                }
            }
            img.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1.0)
        }

        if hasImage, let img = segImage {
            let imgSize = img.size
            let maxH = max(1.0, frame.height - 8.0)
            let iconH = (imgSize.height > 0 && imgSize.height <= maxH) ? imgSize.height : min(16.0, maxH)
            let scale = (imgSize.height > 0) ? (iconH / imgSize.height) : 1.0
            let iconW = (imgSize.width > 0) ? (imgSize.width * scale) : iconH

            if hasText, let str = attrString {
                let spacing: CGFloat = 6.0
                let totalWidth = iconW + spacing + textSize.width
                let startX = frame.minX + max(0.0, (frame.width - totalWidth) / 2.0)
                let iconRect = NSRect(
                    x: startX,
                    y: frame.minY + (frame.height - iconH) / 2.0,
                    width: iconW,
                    height: iconH
                )
                renderImage(img, in: iconRect)

                let textRect = NSRect(
                    x: startX + iconW + spacing,
                    y: frame.minY + (frame.height - textSize.height) / 2.0,
                    width: textSize.width,
                    height: textSize.height
                )
                str.draw(in: textRect)
            } else {
                let iconRect = NSRect(
                    x: frame.minX + (frame.width - iconW) / 2.0,
                    y: frame.minY + (frame.height - iconH) / 2.0,
                    width: iconW,
                    height: iconH
                )
                renderImage(img, in: iconRect)
            }
        } else if hasText, let str = attrString {
            let textRect = NSRect(
                x: frame.minX,
                y: frame.minY + (frame.height - textSize.height) / 2.0,
                width: frame.width,
                height: textSize.height
            )
            str.draw(in: textRect)
        }
    }
}

// MARK: - 页面级复用样式（客服角色/模型等页共享）

public enum ThemePageStyle {
    static let pageTitleFont = NSFont.systemFont(ofSize: 15, weight: .semibold)
    static let sectionFont = NSFont.systemFont(ofSize: 14, weight: .semibold)
    static let bodyFont = NSFont.systemFont(ofSize: 12)
    static let cardInset: CGFloat = 14
    static let cardSpacing: CGFloat = 12

    /// 页面根视图背景 + 浅色底
    public static func applyPageBackground(_ view: NSView) {
        view.wantsLayer = true
        view.layer?.backgroundColor = Theme.Colors.cardBackground.cgColor
    }

    public static func sectionTitle(_ text: String) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = sectionFont
        label.textColor = Theme.Colors.textPrimary
        return label
    }

    public static func body(_ text: String) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = bodyFont
        label.textColor = Theme.Colors.textPrimary
        return label
    }

    public static func caption(_ text: String) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: text)
        label.font = NSFont.systemFont(ofSize: 12)
        label.textColor = Theme.Colors.textSecondary
        return label
    }

    /// 白底 1px 描边的次要按钮
    public static func secondaryButton(title: String, target: AnyObject?, action: Selector?) -> NSButton {
        let button = ThemeSecondaryButton(title: title, target: target, action: action)
        button.setAccessibilityLabel(title)
        return button
    }

    /// 分段控件统一风格：选中段绿底白字、未选中白底深字、整体圆角 8、高 28
    public static func styleSegmented(_ control: NSSegmentedControl) {
        if !(control.cell is ThemeSegmentedCell) {
            let oldCell = control.cell as? NSSegmentedCell
            let newCell = ThemeSegmentedCell()
            if let old = oldCell {
                newCell.segmentCount = old.segmentCount
                newCell.trackingMode = old.trackingMode
                for i in 0..<old.segmentCount {
                    newCell.setLabel(old.label(forSegment: i) ?? "", forSegment: i)
                    newCell.setWidth(old.width(forSegment: i), forSegment: i)
                    newCell.setSelected(old.isSelected(forSegment: i), forSegment: i)
                    newCell.setEnabled(old.isEnabled(forSegment: i), forSegment: i)
                    if let img = old.image(forSegment: i) {
                        newCell.setImage(img, forSegment: i)
                    }
                }
                newCell.selectedSegment = old.selectedSegment
                newCell.target = old.target
                newCell.action = old.action
            }
            control.cell = newCell
        }
        control.segmentStyle = .separated
        control.selectedSegmentBezelColor = Theme.Colors.primaryButtonDefault
        control.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        control.wantsLayer = true
        control.layer?.cornerRadius = 8
        control.layer?.masksToBounds = true
        control.layer?.borderWidth = 1
        control.layer?.borderColor = Theme.Colors.cardBorder.cgColor
        if let existing = control.constraints.first(where: { $0.firstAttribute == .height }) {
            existing.constant = 28
            existing.isActive = true
        } else {
            let h = control.heightAnchor.constraint(equalToConstant: 28)
            h.identifier = "theme.segmented.height"
            h.isActive = true
        }
    }

    /// 卡片盒子统一：白底/10 圆角/1px 描边（内容请用 NSBox.setContent 装入）
    public static func styleCard(_ box: NSBox, title: String? = nil) {
        box.boxType = .custom
        box.titlePosition = .noTitle
        box.fillColor = Theme.Colors.cardBackground
        box.borderColor = Theme.Colors.cardBorder
        box.borderWidth = 1
        box.cornerRadius = 10
        if let title = title { box.title = title }
    }
}

private final class WorkspaceTabButton: NSButton {
    public var isSelectedTab: Bool = false {
        didSet { updateAppearance() }
    }

    public init(title: String, tag: Int, target: AnyObject?, action: Selector?) {
        super.init(frame: .zero)
        self.title = title
        self.tag = tag
        self.target = target
        self.action = action
        isBordered = false
        bezelStyle = .regularSquare
        setButtonType(.momentaryChange)
        focusRingType = .none
        wantsLayer = true
        layer?.cornerRadius = 0
        layer?.masksToBounds = true
        updateAppearance()
    }

    public required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override var title: String {
        didSet { updateAppearance() }
    }

    private func updateAppearance() {
        setAccessibilityValue(isSelectedTab ? 1 : 0)
        toolTip = title
        needsDisplay = true
        attributedTitle = NSAttributedString(string: title, attributes: [
            .foregroundColor: isSelectedTab ? Theme.Colors.brand : Theme.Colors.textSecondary,
            .font: NSFont.systemFont(ofSize: 13, weight: isSelectedTab ? .semibold : .regular)
        ])
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard isSelectedTab else { return }
        Theme.Colors.brand.setFill()
        NSRect(x: 0, y: isFlipped ? bounds.maxY - 2 : 0, width: bounds.width, height: 2).fill()
    }

    public override var intrinsicContentSize: NSSize {
        return NSSize(width: super.intrinsicContentSize.width, height: 39)
    }
}

/// Page-level text tabs. Buttons keep their original target, tag and keyboard handling.
final class WorkspaceTabBar: NSView {
    private var buttons: [WorkspaceTabButton] = []
    private let stack = NSStackView()

    public var selectedIndex: Int {
        get { buttons.firstIndex(where: { $0.isSelectedTab }) ?? 0 }
        set {
            for (index, button) in buttons.enumerated() {
                button.isSelectedTab = (index == newValue)
            }
        }
    }

    func setTrailingView(_ view: NSView) {
        view.translatesAutoresizingMaskIntoConstraints = false
        addSubview(view)
        NSLayoutConstraint.activate([
            view.centerYAnchor.constraint(equalTo: centerYAnchor),
            view.trailingAnchor.constraint(equalTo: trailingAnchor),
            view.leadingAnchor.constraint(greaterThanOrEqualTo: stack.trailingAnchor, constant: 12)
        ])
    }

    public init(titles: [String], target: AnyObject?, action: Selector?) {
        super.init(frame: .zero)
        wantsLayer = true
        translatesAutoresizingMaskIntoConstraints = false
        let line = NSView()
        line.translatesAutoresizingMaskIntoConstraints = false
        line.wantsLayer = true
        line.layer?.backgroundColor = Theme.Colors.cardBorder.cgColor
        addSubview(line)
        NSLayoutConstraint.activate([
            line.leadingAnchor.constraint(equalTo: leadingAnchor),
            line.trailingAnchor.constraint(equalTo: trailingAnchor),
            line.bottomAnchor.constraint(equalTo: bottomAnchor),
            line.heightAnchor.constraint(equalToConstant: 1)
        ])

        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.distribution = .fill
        stack.spacing = 22
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)

        for (index, title) in titles.enumerated() {
            let button = WorkspaceTabButton(title: title, tag: index, target: target, action: action)
            button.translatesAutoresizingMaskIntoConstraints = false
            button.cell?.lineBreakMode = .byTruncatingTail
            buttons.append(button)
            stack.addArrangedSubview(button)
        }
        buttons.first?.isSelectedTab = true

        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 1),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
            heightAnchor.constraint(equalToConstant: 39)
        ])
    }

    public required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public func setTitles(_ titles: [String]) {
        for (index, title) in titles.enumerated() where index < buttons.count {
            buttons[index].title = title
        }
    }
}

func agentIcon(_ symbol: String, color: NSColor, size: CGFloat) -> NSView {
    let box = NSView()
    box.wantsLayer = true
    box.layer?.backgroundColor = color.withAlphaComponent(0.10).cgColor
    box.layer?.cornerRadius = size * 0.26
    let icon = NSImageView(image: NSImage(systemSymbolName: symbol, accessibilityDescription: nil) ?? NSImage())
    icon.symbolConfiguration = .init(pointSize: size * 0.47, weight: .medium)
    icon.contentTintColor = color
    icon.translatesAutoresizingMaskIntoConstraints = false
    box.addSubview(icon)
    NSLayoutConstraint.activate([
        box.widthAnchor.constraint(equalToConstant: size),
        box.heightAnchor.constraint(equalToConstant: size),
        icon.centerXAnchor.constraint(equalTo: box.centerXAnchor),
        icon.centerYAnchor.constraint(equalTo: box.centerYAnchor)
    ])
    return box
}

// Preserve standard keyboard and accessibility behavior while matching the editor palette.
final class WorkspaceSwitch: NSButton {
    func configure(label: String, target: AnyObject? = nil, action: Selector? = nil) {
        setButtonType(.switch)
        title = ""
        isBordered = false
        self.target = target
        self.action = action
        setAccessibilityLabel(label)
        setContentHuggingPriority(.required, for: .horizontal)
    }

    override var intrinsicContentSize: NSSize { NSSize(width: 36, height: 24) }

    override func draw(_ dirtyRect: NSRect) {
        let enabled = state == .on
        let track = NSRect(x: bounds.midX - 17, y: bounds.midY - 10, width: 34, height: 20)
        let color = enabled ? Theme.Colors.brand : NSColor(hex: "#C5CDD2")
        color.withAlphaComponent(isEnabled ? (isHighlighted ? 0.8 : 1) : 0.48).setFill()
        NSBezierPath(roundedRect: track, xRadius: 10, yRadius: 10).fill()
        NSColor.white.setFill()
        NSBezierPath(ovalIn: NSRect(x: enabled ? track.maxX - 18 : track.minX + 2,
                                   y: track.minY + 2, width: 16, height: 16)).fill()
    }
}

/// Settings rows keep their control on the trailing edge at every window size.
final class WorkspaceOptions: NSStackView {
    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        orientation = .vertical
        alignment = .leading
        spacing = 0
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    private func addFullWidth(_ view: NSView) {
        addArrangedSubview(view)
        view.widthAnchor.constraint(equalTo: widthAnchor).isActive = true
    }
    func addOption(_ symbol: String, _ title: String, _ controls: [NSView]) {
        if !arrangedSubviews.isEmpty {
            let line = NSView()
            line.wantsLayer = true
            line.layer?.backgroundColor = Theme.Colors.cardBorder.cgColor
            line.heightAnchor.constraint(equalToConstant: 1).isActive = true
            addFullWidth(line)
        }
        let label = ThemePageStyle.body(title)
        label.lineBreakMode = .byTruncatingTail
        label.toolTip = title
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        let icon = agentIcon(symbol, color: Theme.Colors.brand, size: 30)
        let item = NSStackView(views: [icon, label, spacer] + controls)
        item.spacing = 10
        item.alignment = .centerY
        item.edgeInsets = NSEdgeInsets(top: 8, left: 0, bottom: 8, right: 0)
        item.heightAnchor.constraint(greaterThanOrEqualToConstant: 52).isActive = true
        addFullWidth(item)
    }
}
