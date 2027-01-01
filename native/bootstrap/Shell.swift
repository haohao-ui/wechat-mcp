// Shell.swift: Main container shell with sidebar navigation and dynamic page registration.
import Foundation
import AppKit

public struct ShellPageEntry {
    public let id: String
    public let title: String
    public let controller: NSViewController

    public init(id: String, title: String, controller: NSViewController) {
        self.id = id
        self.title = title
        self.controller = controller
    }
}

/// 页面把「页标题行右侧」的操作视图（按钮、状态标签等）交给 Shell 统一摆放。
/// Shell 负责标题行布局；页面不再在内容区自绘这一行（无 Shell 的单页测试仍保留页面内动作行）。
public protocol ShellPageActionProviding: AnyObject {
    /// 页标题行右侧要展示的操作视图（按钮等）；Shell 负责布局与悬停区域。
    func shellPageActionViews() -> [NSView]
}

public final class ShellViewController: NSViewController, NSTableViewDataSource, NSTableViewDelegate {
    private var pages: [ShellPageEntry] = []
    private let splitView = NSSplitView()
    private let sidebarTable = NSTableView()
    private let sidebarHint = SidebarHint()
    private weak var hoveredRow: NavigationRowView?

    private func showHint(for row: NavigationRowView?, title: String = "") {
        hoveredRow?.isHovered = false
        hoveredRow = row
        row?.isHovered = true
        sidebarHint.isHidden = row == nil || !isSidebarCollapsed
        guard isSidebarCollapsed, let row else { return }
        let region = row.convert(row.itemBounds, to: view)
        sidebarHint.show(title, at: NSPoint(x: sidebarScroll.convert(sidebarScroll.bounds, to: view).maxX + 8,
                                           y: region.midY))
    }
    private let sidebarContainer = NSView()
    private let sidebarTopBar = NSView()
    private let sidebarAvatarSlot = NSView()
    private let sidebarScroll = NSScrollView()
    private let sidebarToggleButton = SidebarToggleButton(frame: .zero)
    private var sidebarWidthConstraint: NSLayoutConstraint?
    private var toggleExpandedConstraint: NSLayoutConstraint?
    private var toggleCollapsedConstraint: NSLayoutConstraint?
    /// 侧栏顶部固定栏高度与底部预留给登录头像的空白槽高度。
    static let sidebarToggleBarHeight: CGFloat = 40
    static let sidebarAvatarSlotHeight: CGFloat = 48
    private static let sidebarPreferenceKey = "wbot.shell.sidebar.collapsed"
    private var sidebarCollapsePreference: Bool?
    private let contentContainer = NSView()
    private let pageHost = NSView()
    private let pageTitle = NSTextField(labelWithString: "")
    private let titleRow = NSStackView()
    private let titleSpacer = NSView()
    private let actionsStack = NSStackView()
    private var activePageController: NSViewController?
    /// 当前选中页面的 id：切换语言重建侧栏时用来保持原页面。
    public private(set) var selectedPageID: String = ""
    public private(set) var isSidebarCollapsed = false
    private var windowObservers: [NSObjectProtocol] = []
    private weak var observedWindow: NSWindow?

    public override func loadView() {
        self.view = NSView(frame: NSRect(origin: .zero, size: HostWindowLayout.defaultContentSize))
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        if UserDefaults.standard.object(forKey: Self.sidebarPreferenceKey) != nil {
            sidebarCollapsePreference = UserDefaults.standard.bool(forKey: Self.sidebarPreferenceKey)
        }
        setupLayout()
        updateSidebarCollapse(force: true)
    }

    deinit {
        for observer in windowObservers {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    public override func viewDidLayout() {
        super.viewDidLayout()
        updateSidebarCollapse()
    }

    public override func viewDidAppear() {
        super.viewDidAppear()
        observeWindowChangesIfNeeded()
        updateSidebarCollapse()
    }

    /// The sidebar follows both window resizes and changes of the window's screen.
    private func observeWindowChangesIfNeeded() {
        guard let window = view.window else { return }
        if observedWindow === window && !windowObservers.isEmpty { return }
        for observer in windowObservers {
            NotificationCenter.default.removeObserver(observer)
        }
        windowObservers.removeAll()
        observedWindow = window
        sidebarScroll.contentView.postsBoundsChangedNotifications = true
        windowObservers.append(NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification,
            object: sidebarScroll.contentView, queue: .main) { [weak self] _ in self?.showHint(for: nil) })
        let names: [Notification.Name] = [
            NSWindow.didResizeNotification,
            NSWindow.didMoveNotification,
            NSWindow.didResignKeyNotification,
            NSWindow.didChangeScreenNotification,
            NSApplication.didChangeScreenParametersNotification
        ]
        for name in names {
            let object: Any? = name == NSApplication.didChangeScreenParametersNotification ? nil : window
            let observer = NotificationCenter.default.addObserver(forName: name, object: object, queue: .main) { [weak self] _ in
                self?.showHint(for: nil)
                self?.updateSidebarCollapse()
            }
            windowObservers.append(observer)
        }
    }

    private func updateSidebarCollapse(force: Bool = false) {
        let windowWidth = view.window?.frame.width ?? view.bounds.width
        let screenWidth = view.window?.screen?.visibleFrame.width
            ?? NSScreen.main?.visibleFrame.width
            ?? .greatestFiniteMagnitude
        let automatic = HostWindowLayout.shouldCollapseSidebar(
            windowWidth: windowWidth,
            screenWidth: screenWidth
        )
        let shouldCollapse = sidebarCollapsePreference ?? automatic
        guard force || shouldCollapse != isSidebarCollapsed else { return }
        applySidebarCollapse(shouldCollapse)
    }

    private func applySidebarCollapse(_ collapsed: Bool) {
        showHint(for: nil)
        isSidebarCollapsed = collapsed
        let sidebarWidth = collapsed
            ? HostWindowLayout.collapsedSidebarWidth
            : HostWindowLayout.expandedSidebarWidth
        sidebarWidthConstraint?.constant = sidebarWidth
        // Monterey's source-list style applies insets and resizes the column as the
        // split view settles. Keep the compact column pinned to its visible width.
        // Both states use .plain plus NavigationRowView's own selection drawing so the
        // selected pill never switches to the system source-list highlight.
        sidebarTable.style = .plain
        sidebarTable.selectionHighlightStyle = .regular
        sidebarTable.columnAutoresizingStyle = .noColumnAutoresizing
        sidebarTable.intercellSpacing = NSSize(width: 0, height: 2)
        if let column = sidebarTable.tableColumns.first {
            column.resizingMask = []
            column.minWidth = 0
            column.maxWidth = sidebarWidth
            column.width = sidebarWidth
            column.minWidth = sidebarWidth
        }
        sidebarToggleButton.collapsedState = collapsed
        toggleExpandedConstraint?.isActive = !collapsed
        toggleCollapsedConstraint?.isActive = collapsed
        updateSidebarToggleAccessibility()
        sidebarScroll.contentView.scroll(to: NSPoint(x: 0, y: sidebarScroll.contentView.bounds.minY))
        sidebarTable.reloadData()
        if let index = pages.firstIndex(where: { $0.id == selectedPageID }) {
            sidebarTable.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
        }
        refreshSidebarSelectionAppearance()
    }

    @objc private func toggleSidebar() {
        let next = !isSidebarCollapsed
        sidebarCollapsePreference = next
        UserDefaults.standard.set(next, forKey: Self.sidebarPreferenceKey)
        applySidebarCollapse(next)
        view.layoutSubtreeIfNeeded()
    }

    private func updateSidebarToggleAccessibility() {
        let label = L10n.t(isSidebarCollapsed ? .navExpandSidebar : .navCollapseSidebar)
        sidebarToggleButton.updateAccessibilityLabel(label)
        sidebarToggleButton.toolTip = label
        sidebarToggleButton.setAccessibilityValue(isSidebarCollapsed ? 1 : 0)
    }

    private func refreshSidebarSelectionAppearance() {
        for row in 0..<pages.count {
            if let cell = sidebarTable.view(atColumn: 0, row: row, makeIfNecessary: false) as? SidebarItemView {
                cell.setSelected(pages[row].id == selectedPageID)
            }
        }
        sidebarTable.enumerateAvailableRowViews { rowView, _ in
            rowView.needsDisplay = true
        }
    }

    private func setupLayout() {
        splitView.isVertical = true
        splitView.dividerStyle = .thin
        splitView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(splitView)
        sidebarHint.isHidden = true
        view.addSubview(sidebarHint)

        // 左侧侧边栏：顶部固定切换栏（40pt）+ 中间可滚动导航 + 底部预留头像槽（48pt，空白）。
        sidebarContainer.translatesAutoresizingMaskIntoConstraints = false
        sidebarContainer.wantsLayer = true
        sidebarContainer.layer?.backgroundColor = Theme.Colors.sidebarBackground.cgColor
        sidebarScroll.hasVerticalScroller = true
        sidebarScroll.hasHorizontalScroller = false
        sidebarScroll.horizontalScrollElasticity = .none
        sidebarScroll.autohidesScrollers = true
        sidebarScroll.drawsBackground = false
        sidebarScroll.translatesAutoresizingMaskIntoConstraints = false
        sidebarContainer.addSubview(sidebarScroll)
        sidebarTopBar.translatesAutoresizingMaskIntoConstraints = false
        sidebarTopBar.identifier = NSUserInterfaceItemIdentifier("shell.sidebar.topBar")
        sidebarContainer.addSubview(sidebarTopBar)
        sidebarAvatarSlot.translatesAutoresizingMaskIntoConstraints = false
        sidebarAvatarSlot.identifier = NSUserInterfaceItemIdentifier("shell.sidebar.avatarSlot")
        sidebarContainer.addSubview(sidebarAvatarSlot)
        sidebarToggleButton.translatesAutoresizingMaskIntoConstraints = false
        sidebarToggleButton.target = self
        sidebarToggleButton.action = #selector(toggleSidebar)
        sidebarToggleButton.identifier = NSUserInterfaceItemIdentifier("shell.sidebar.toggle")
        sidebarTopBar.addSubview(sidebarToggleButton)
        let toggleExpanded = sidebarToggleButton.trailingAnchor.constraint(equalTo: sidebarTopBar.trailingAnchor, constant: -12)
        let toggleCollapsed = sidebarToggleButton.centerXAnchor.constraint(equalTo: sidebarTopBar.centerXAnchor)
        toggleExpandedConstraint = toggleExpanded
        toggleCollapsedConstraint = toggleCollapsed
        NSLayoutConstraint.activate([
            sidebarTopBar.topAnchor.constraint(equalTo: sidebarContainer.topAnchor),
            sidebarTopBar.leadingAnchor.constraint(equalTo: sidebarContainer.leadingAnchor),
            sidebarTopBar.trailingAnchor.constraint(equalTo: sidebarContainer.trailingAnchor),
            sidebarTopBar.heightAnchor.constraint(equalToConstant: Self.sidebarToggleBarHeight),
            sidebarToggleButton.centerYAnchor.constraint(equalTo: sidebarTopBar.centerYAnchor),
            sidebarToggleButton.widthAnchor.constraint(equalToConstant: 32),
            sidebarToggleButton.heightAnchor.constraint(equalToConstant: 32),
            sidebarScroll.topAnchor.constraint(equalTo: sidebarTopBar.bottomAnchor),
            sidebarScroll.leadingAnchor.constraint(equalTo: sidebarContainer.leadingAnchor),
            sidebarScroll.trailingAnchor.constraint(equalTo: sidebarContainer.trailingAnchor),
            sidebarScroll.bottomAnchor.constraint(equalTo: sidebarAvatarSlot.topAnchor),
            sidebarAvatarSlot.leadingAnchor.constraint(equalTo: sidebarContainer.leadingAnchor),
            sidebarAvatarSlot.trailingAnchor.constraint(equalTo: sidebarContainer.trailingAnchor),
            sidebarAvatarSlot.bottomAnchor.constraint(equalTo: sidebarContainer.bottomAnchor),
            sidebarAvatarSlot.heightAnchor.constraint(equalToConstant: Self.sidebarAvatarSlotHeight)
        ])

        let col = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("MainCol"))
        col.title = "导航"
        sidebarTable.addTableColumn(col)
        sidebarTable.headerView = nil
        sidebarTable.dataSource = self
        sidebarTable.delegate = self
        sidebarTable.rowHeight = 34
        sidebarTable.style = .plain
        sidebarTable.selectionHighlightStyle = .regular
        sidebarTable.backgroundColor = Theme.Colors.sidebarBackground
        sidebarTable.setAccessibilityLabel(L10n.t(.uiShell047))
        sidebarTable.intercellSpacing = NSSize(width: 0, height: 2)
        sidebarScroll.documentView = sidebarTable

        // 右侧内容区
        contentContainer.translatesAutoresizingMaskIntoConstraints = false
        contentContainer.wantsLayer = true
        contentContainer.appearance = NSAppearance(named: .aqua)
        contentContainer.layer?.backgroundColor = Theme.Colors.cardBackground.cgColor
        pageTitle.font = ThemePageStyle.pageTitleFont
        pageTitle.textColor = Theme.Colors.textPrimary
        pageTitle.setAccessibilityLabel(L10n.t(.uiShell048))
        pageTitle.setContentHuggingPriority(.required, for: .horizontal)
        pageTitle.setContentCompressionResistancePriority(.required, for: .horizontal)

        titleSpacer.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        titleSpacer.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(1), for: .horizontal)

        actionsStack.orientation = .horizontal
        actionsStack.alignment = .centerY
        actionsStack.spacing = 8

        titleRow.orientation = .horizontal
        titleRow.alignment = .centerY
        titleRow.spacing = 12
        titleRow.translatesAutoresizingMaskIntoConstraints = false
        titleRow.addArrangedSubview(pageTitle)
        titleRow.addArrangedSubview(titleSpacer)
        titleRow.addArrangedSubview(actionsStack)

        pageHost.translatesAutoresizingMaskIntoConstraints = false
        let rule = NSView()
        rule.wantsLayer = true
        rule.layer?.backgroundColor = Theme.Colors.cardBorder.cgColor
        rule.translatesAutoresizingMaskIntoConstraints = false
        contentContainer.addSubview(rule)
        contentContainer.addSubview(pageHost)
        // 标题行（含页面动作按钮）必须位于内容页之上，避免页面视图覆盖或拦截标题栏按钮点击。
        contentContainer.addSubview(titleRow, positioned: .above, relativeTo: pageHost)
        NSLayoutConstraint.activate([
            titleRow.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor, constant: 24),
            titleRow.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor, constant: -24),
            titleRow.topAnchor.constraint(equalTo: contentContainer.topAnchor, constant: 14),
            titleRow.heightAnchor.constraint(greaterThanOrEqualToConstant: 32),
            rule.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor),
            rule.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor),
            rule.topAnchor.constraint(equalTo: titleRow.bottomAnchor, constant: 11),
            rule.heightAnchor.constraint(equalToConstant: 1),
            pageHost.topAnchor.constraint(equalTo: rule.bottomAnchor),
            pageHost.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor),
            pageHost.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor),
            pageHost.bottomAnchor.constraint(equalTo: contentContainer.bottomAnchor)
        ])

        splitView.addArrangedSubview(sidebarContainer)
        splitView.addArrangedSubview(contentContainer)

        let sidebarWidth = sidebarContainer.widthAnchor.constraint(equalToConstant: HostWindowLayout.expandedSidebarWidth)
        sidebarWidthConstraint = sidebarWidth
        NSLayoutConstraint.activate([
            splitView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            splitView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            splitView.topAnchor.constraint(equalTo: view.topAnchor),
            splitView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            sidebarWidth
        ])
    }

    /// 供 Task 6 等外部模块注册新增页面（如 ContactsPage、McpPage）
    public func register(page: NSViewController, id: String, title: String) {
        // 如果已存在同 id，替换
        if let idx = pages.firstIndex(where: { $0.id == id }) {
            pages[idx] = ShellPageEntry(id: id, title: title, controller: page)
        } else {
            pages.append(ShellPageEntry(id: id, title: title, controller: page))
        }
        sidebarTable.reloadData()
        if activePageController == nil && !pages.isEmpty {
            selectPage(at: 0)
        }
    }

    public func selectPage(at index: Int) {
        guard index >= 0 && index < pages.count else { return }
        showHint(for: nil)
        selectedPageID = pages[index].id
        sidebarTable.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
        refreshSidebarSelectionAppearance()

        let target = pages[index].controller
        pageTitle.stringValue = pages[index].title
        if activePageController === target { return }

        activePageController?.view.removeFromSuperview()
        activePageController?.removeFromParent()

        activePageController = target
        addChild(target)
        target.view.translatesAutoresizingMaskIntoConstraints = false
        pageHost.addSubview(target.view)

        NSLayoutConstraint.activate([
            target.view.leadingAnchor.constraint(equalTo: pageHost.leadingAnchor),
            target.view.trailingAnchor.constraint(equalTo: pageHost.trailingAnchor),
            target.view.topAnchor.constraint(equalTo: pageHost.topAnchor),
            target.view.bottomAnchor.constraint(equalTo: pageHost.bottomAnchor)
        ])

        // 页面视图加载完成后再取它在标题行右侧要展示的操作视图（按钮由页面持有，Shell 只负责摆放）。
        refreshPageActions(for: target)
    }

    /// 清空上一页的动作视图，换成新页面提供的按钮/状态标签；未实现协议的页面标题行右侧留空。
    private func refreshPageActions(for controller: NSViewController) {
        for actionView in actionsStack.arrangedSubviews {
            actionsStack.removeArrangedSubview(actionView)
            actionView.removeFromSuperview()
        }
        guard let provider = controller as? ShellPageActionProviding else { return }
        for actionView in provider.shellPageActionViews() {
            actionView.translatesAutoresizingMaskIntoConstraints = false
            actionsStack.addArrangedSubview(actionView)
        }
    }

    public func selectPage(id: String) {
        if let idx = pages.firstIndex(where: { $0.id == id }) {
            selectPage(at: idx)
        }
    }

    // MARK: - NSTableViewDataSource & Delegate

    public func numberOfRows(in tableView: NSTableView) -> Int {
        return pages.count
    }

    private func groupInset(_ index: Int) -> CGFloat {
        ["brain", "model"].contains(pages[index].id) ? 18 : 0
    }

    public func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
        tableView.rowHeight + groupInset(row)
    }

    private func sidebarSymbols(for id: String) -> (base: String, filled: String?) {
        let map: [String: (String, String?)] = [
            "overview": ("square.grid.2x2", "square.grid.2x2.fill"),
            "sessions": ("bubble.left.and.bubble.right", "bubble.left.and.bubble.right.fill"),
            "contacts": ("person.2", "person.2.fill"),
            "brain": ("brain", "brain.fill"),
            "skills": ("square.stack.3d.up", "square.stack.3d.up.fill"),
            "connectors": ("point.3.connected.trianglepath.dotted", nil),
            "model": ("cpu", "cpu.fill"),
            "mcp": ("link", nil),
            "settings": ("gearshape", "gearshape.fill"),
            "logs": ("doc.text", "doc.text.fill"),
            "update": ("arrow.down.circle", "arrow.down.circle.fill")
        ]
        return map[id] ?? ("square", "square.fill")
    }

    public func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let entry = pages[row]
        let symbols = sidebarSymbols(for: entry.id)
        let view = SidebarItemView(
            identifier: "navigation." + entry.id,
            title: entry.title,
            symbol: symbols.base,
            filledSymbol: symbols.filled,
            groupInset: groupInset(row),
            isCompact: isSidebarCollapsed
        )
        view.setSelected(entry.id == selectedPageID)
        return view
    }

    public func tableView(_ tableView: NSTableView, rowViewForRow row: Int) -> NSTableRowView? {
        let cell = NavigationRowView()
        cell.groupInset = groupInset(row)
        cell.isCompact = isSidebarCollapsed
        let title = pages[row].title
        cell.onHover = { [weak self] item, inside in
            guard let self else { return }
            if inside { self.showHint(for: item, title: title) }
            else if self.hoveredRow === item { self.showHint(for: nil) }
        }
        return cell
    }

    public func tableViewSelectionDidChange(_ notification: Notification) {
        let row = sidebarTable.selectedRow
        if row >= 0 {
            selectPage(at: row)
        }
    }
}

extension NSBox {
    /// 把内容放进分组框自带的 contentView 并四边约束，分组框才会随内容撑高。
    /// 不要直接 `box.contentView = stack`：那样框的高度不随内容变化，内容溢出、互相重叠（2026-11-08 设备上所有页面"挤在一起"）。
    public func setContent(_ content: NSView, inset: CGFloat = 8) {
        let embedded: NSView
        if boxType == .primary {
            let stack = NSStackView()
            if titlePosition != .noTitle && !title.isEmpty {
                stack.addArrangedSubview(ThemePageStyle.sectionTitle(title))
            }
            stack.addArrangedSubview(content)
            stack.orientation = .vertical
            stack.alignment = .leading
            stack.spacing = 10
            content.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
            embedded = stack
            ThemePageStyle.styleCard(self)
        } else {
            embedded = content
        }
        guard let host = self.contentView else {
            self.contentView = content
            return
        }
        host.subviews.forEach { $0.removeFromSuperview() }
        embedded.translatesAutoresizingMaskIntoConstraints = false
        host.addSubview(embedded)
        NSLayoutConstraint.activate([
            embedded.leadingAnchor.constraint(equalTo: host.leadingAnchor, constant: inset),
            embedded.trailingAnchor.constraint(equalTo: host.trailingAnchor, constant: -inset),
            embedded.topAnchor.constraint(equalTo: host.topAnchor, constant: inset),
            embedded.bottomAnchor.constraint(equalTo: host.bottomAnchor, constant: -inset),
        ])
    }
}

// A single label outside the scroll view avoids clipping and overlapping
// native tooltips from the table, image and text. It never captures clicks.
private final class SidebarHint: NSView {
    private let label = NSTextField(labelWithString: "")

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.cornerRadius = 6
        layer?.backgroundColor = NSColor(white: 0.14, alpha: 0.96).cgColor
        label.font = .systemFont(ofSize: 12, weight: .medium)
        label.textColor = .white
        label.identifier = NSUserInterfaceItemIdentifier("navigationHint")
        addSubview(label)
    }

    required init?(coder: NSCoder) { fatalError() }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func show(_ title: String, at point: NSPoint) {
        label.stringValue = title
        label.sizeToFit()
        let height = ceil(label.frame.height) + 10
        let top = max(0, (superview?.bounds.height ?? 0) - height)
        frame = NSRect(x: round(point.x), y: min(top, max(0, round(point.y - height / 2))),
                       width: ceil(label.frame.width) + 16, height: height)
        label.setFrameOrigin(NSPoint(x: 8, y: 5))
    }
}

private final class SidebarItemView: FlippedView {
    private let iconView = NSImageView()
    private let labelView = NSTextField(labelWithString: "")
    private let baseImage: NSImage
    private let filledImage: NSImage?

    init(identifier: String, title: String, symbol: String, filledSymbol: String?,
         groupInset: CGFloat, isCompact: Bool) {
        let base = NSImage(systemSymbolName: symbol, accessibilityDescription: title)
            ?? NSApp.applicationIconImage ?? NSImage()
        self.baseImage = base
        let filled: NSImage? = filledSymbol.flatMap { name in
            NSImage(systemSymbolName: name, accessibilityDescription: title)
        }
        self.filledImage = filled
        super.init(frame: .zero)
        iconView.image = base
        iconView.identifier = NSUserInterfaceItemIdentifier(identifier)
        iconView.setAccessibilityLabel(title)
        iconView.imageScaling = .scaleProportionallyUpOrDown
        iconView.contentTintColor = Theme.Colors.textSecondary
        iconView.translatesAutoresizingMaskIntoConstraints = false
        iconView.widthAnchor.constraint(equalToConstant: 16).isActive = true
        iconView.heightAnchor.constraint(equalToConstant: 16).isActive = true
        if isCompact {
            setAccessibilityLabel(title)
            addSubview(iconView)
            NSLayoutConstraint.activate([
                iconView.centerXAnchor.constraint(equalTo: centerXAnchor),
                iconView.centerYAnchor.constraint(equalTo: centerYAnchor, constant: groupInset / 2)
            ])
        } else {
            labelView.stringValue = title
            labelView.font = ThemePageStyle.bodyFont
            labelView.lineBreakMode = .byTruncatingTail
            labelView.textColor = Theme.Colors.textPrimary
            labelView.translatesAutoresizingMaskIntoConstraints = false
            let row = NSStackView(views: [iconView, labelView])
            row.spacing = 10
            row.alignment = .centerY
            row.edgeInsets = NSEdgeInsets(top: 0, left: 20, bottom: 0, right: 16)
            row.translatesAutoresizingMaskIntoConstraints = false
            addSubview(row)
            NSLayoutConstraint.activate([
                row.leadingAnchor.constraint(equalTo: leadingAnchor),
                row.trailingAnchor.constraint(equalTo: trailingAnchor),
                row.centerYAnchor.constraint(equalTo: centerYAnchor, constant: groupInset / 2)
            ])
        }
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    /// 选中项统一为品牌绿文字与图标；有 filled 变体时切换为 filled。
    private var selected = false
    var hovered = false { didSet { setSelected(selected) } }
    func setSelected(_ selected: Bool) {
        self.selected = selected
        if selected {
            iconView.image = filledImage ?? baseImage
            iconView.contentTintColor = Theme.Colors.brand
            labelView.textColor = Theme.Colors.brand
            labelView.font = NSFont.systemFont(ofSize: 13, weight: .medium)
        } else {
            iconView.image = baseImage
            iconView.contentTintColor = hovered ? Theme.Colors.brand : Theme.Colors.textSecondary
            labelView.textColor = hovered ? Theme.Colors.brand : Theme.Colors.textPrimary
            labelView.font = ThemePageStyle.bodyFont
        }
    }
}

/// 侧栏顶部固定栏的收起/展开按钮：仅绘制 sidebar.left/right 图标，不绘制文字。
/// 悬停/按压有背景与图标颜色反馈；title/AX 属性始终保留可读文案供 AppleScript 访问。
final class SidebarToggleButton: NSButton {
    var collapsedState: Bool = false {
        didSet { needsDisplay = true }
    }
    private(set) var isHovered: Bool = false
    private(set) var isPressed: Bool = false
    private var trackingArea: NSTrackingArea?
    private var readableLabel: String = ""

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        isBordered = false
        bezelStyle = .regularSquare
        setButtonType(.momentaryPushIn)
        focusRingType = .none
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.masksToBounds = true
        setAccessibilityRole(.button)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override var isFlipped: Bool { true }

    override var isEnabled: Bool {
        didSet {
            if !isEnabled {
                isHovered = false
                isPressed = false
            }
            needsDisplay = true
        }
    }

    func updateAccessibilityLabel(_ label: String) {
        readableLabel = label
        title = label
        toolTip = label
        setAccessibilityLabel(label)
    }

    override func accessibilityTitle() -> String? {
        readableLabel.isEmpty ? title : readableLabel
    }

    override func accessibilityLabel() -> String? {
        readableLabel.isEmpty ? title : readableLabel
    }

    // MARK: Testable appearance

    var appearanceIconColor: NSColor {
        if !isEnabled { return Theme.Colors.textSecondary.withAlphaComponent(0.4) }
        if isPressed { return Theme.Colors.primaryButtonHover }
        if isHovered { return Theme.Colors.brand }
        return Theme.Colors.textSecondary
    }

    var appearanceBackgroundColor: NSColor? {
        guard isEnabled else { return nil }
        if isPressed { return Theme.Colors.brand.withAlphaComponent(0.18) }
        if isHovered { return Theme.Colors.brand.withAlphaComponent(0.10) }
        return nil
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
        super.mouseEntered(with: event)
        guard isEnabled else { return }
        isHovered = true
        needsDisplay = true
    }

    override func mouseExited(with event: NSEvent) {
        super.mouseExited(with: event)
        isHovered = false
        isPressed = false
        needsDisplay = true
    }

    override func highlight(_ flag: Bool) {
        isPressed = flag && isEnabled
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        guard isEnabled else { return }
        isPressed = true
        needsDisplay = true
        super.mouseDown(with: event)
        isPressed = false
        needsDisplay = true
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil {
            isHovered = false
            isPressed = false
        }
        super.viewWillMove(toWindow: newWindow)
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard !isHiddenOrHasHiddenAncestor, alphaValue > 0 else { return nil }
        let local = superview.map { convert(point, from: $0) } ?? point
        return bounds.contains(local) ? self : nil
    }

    override func draw(_ dirtyRect: NSRect) {
        if let background = appearanceBackgroundColor {
            background.setFill()
            NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8).fill()
        }
        let symbol = collapsedState ? "sidebar.right" : "sidebar.left"
        let fallback = collapsedState ? "chevron.right" : "chevron.left"
        let config = NSImage.SymbolConfiguration(pointSize: 14, weight: .regular)
        let icon = (NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
            ?? NSImage(systemSymbolName: fallback, accessibilityDescription: nil))?
            .withSymbolConfiguration(config)
        let iconSize = icon?.size ?? NSSize(width: 16, height: 16)
        let iconX = (bounds.width - iconSize.width) / 2
        let iconY = (bounds.height - iconSize.height) / 2
        if let icon = icon, let tinted = icon.copy() as? NSImage {
            tinted.lockFocus()
            appearanceIconColor.set()
            NSRect(origin: .zero, size: tinted.size).fill(using: .sourceAtop)
            tinted.unlockFocus()
            tinted.isTemplate = false
            tinted.draw(in: NSRect(x: iconX, y: iconY, width: iconSize.width, height: iconSize.height))
        }
    }
}

private final class NavigationRowView: NSTableRowView {
    var groupInset: CGFloat = 0
    var onHover: ((NavigationRowView, Bool) -> Void)?
    private var hoverArea: NSTrackingArea?
    var itemBounds: NSRect { NSRect(x: 0, y: groupInset, width: bounds.width, height: max(0, bounds.height - groupInset)) }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        let rect = visibleRect.intersection(itemBounds)
        if let old = hoverArea {
            if old.rect == rect { return }
            removeTrackingArea(old)
            hoverArea = nil
        }
        guard !rect.isEmpty else { return }
        let area = NSTrackingArea(rect: rect, options: [.mouseEnteredAndExited, .activeAlways], owner: self)
        addTrackingArea(area)
        hoverArea = area
    }

    override func mouseEntered(with event: NSEvent) { onHover?(self, true) }
    override func mouseExited(with event: NSEvent) { onHover?(self, false) }
    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil { onHover?(self, false) }
        super.viewWillMove(toWindow: newWindow)
    }
    var isCompact: Bool = false

    override var interiorBackgroundStyle: NSView.BackgroundStyle { .normal }
    var isHovered = false {
        didSet {
            (view(atColumn: 0) as? SidebarItemView)?.hovered = isHovered
            needsDisplay = true
        }
    }
    private func fillItem(_ color: NSColor) {
        color.setFill()
        NSBezierPath(roundedRect: itemBounds.insetBy(dx: 8, dy: 2), xRadius: 8, yRadius: 8).fill()
    }

    override func drawBackground(in dirtyRect: NSRect) {
        super.drawBackground(in: dirtyRect)
        if isHovered && !isSelected { fillItem(Theme.Colors.brand.withAlphaComponent(0.07)) }
        guard groupInset > 0, !isCompact else { return }
        Theme.Colors.cardBorder.setFill()
        NSRect(x: 20, y: groupInset / 2, width: max(0, bounds.width - 40), height: 1).fill()
    }

    override func drawSelection(in dirtyRect: NSRect) {
        guard selectionHighlightStyle != .none else { return }
        fillItem(isHovered ? Theme.Colors.brand.withAlphaComponent(0.16) : Theme.Colors.selectedRowBackground)
    }
}


extension NSStackView {
    /// Standalone pages keep the controls inline until the shell adopts them.
    func takeForToolbar() -> [NSView] {
        if let owner = superview as? NSStackView { owner.removeArrangedSubview(self) }
        removeFromSuperview()
        return [self]
    }
}
