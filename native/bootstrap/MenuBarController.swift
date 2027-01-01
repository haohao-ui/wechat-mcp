// MenuBarController.swift: status bar icon and right-click menu for the host runtime.
import AppKit

public final class HostMenuBarController: NSObject, NSMenuDelegate {
    public var onToggleWindow: (() -> Void)?
    public var onRefresh: (() -> Void)?
    public var onTogglePause: (() -> Void)?
    public var onRestartDesktopService: (() -> Void)?
    public var onToggleDock: (() -> Void)?
    public var onQuit: (() -> Void)?
    public var onSelectExecutionMode: ((String) -> Void)?
    public var isWindowVisible: (() -> Bool)?
    public var isBotPaused: (() -> Bool)?
    public var isDockEnabled: (() -> Bool)?
    public var currentExecutionMode: (() -> String)?

    private let statusItem: NSStatusItem
    private let menu = NSMenu()
    private var windowItem: NSMenuItem?
    private var autoModeItem: NSMenuItem?
    private var copilotModeItem: NSMenuItem?
    private var pauseItem: NSMenuItem?
    private var dockItem: NSMenuItem?

    public override init() {
        self.statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        super.init()
        configureStatusItem()
        configureMenu()
        updateMenuState()
    }

    private func configureStatusItem() {
        guard let button = statusItem.button else { return }
        if let image = NSImage(systemSymbolName: "bubble.left.and.bubble.right.fill",
                               accessibilityDescription: L10n.t(.appName)) {
            image.isTemplate = true
            button.image = image
        } else {
            button.title = "微"
        }
        button.imagePosition = .imageOnly
        button.toolTip = L10n.t(.appName)
        button.target = self
        button.action = #selector(statusItemClicked(_:))
        _ = button.sendAction(on: [.leftMouseUp, .rightMouseUp])
    }

    private func configureMenu() {
        menu.delegate = self

        let windowItem = NSMenuItem(title: L10n.t(.menuShowWindow),
                                    action: #selector(handleToggleWindow),
                                    keyEquivalent: "")
        windowItem.target = self
        menu.addItem(windowItem)
        self.windowItem = windowItem
        menu.addItem(.separator())

        let autoModeItem = NSMenuItem(title: L10n.t(.menuAutoMode),
                                      action: #selector(handleSelectAutoMode),
                                      keyEquivalent: "")
        autoModeItem.target = self
        menu.addItem(autoModeItem)
        self.autoModeItem = autoModeItem

        let copilotModeItem = NSMenuItem(title: L10n.t(.menuCopilotMode),
                                         action: #selector(handleSelectCopilotMode),
                                         keyEquivalent: "")
        copilotModeItem.target = self
        menu.addItem(copilotModeItem)
        self.copilotModeItem = copilotModeItem
        menu.addItem(.separator())

        let pauseItem = NSMenuItem(title: L10n.t(.actionPauseAutoReply),
                                   action: #selector(handleTogglePause),
                                   keyEquivalent: "")
        pauseItem.target = self
        menu.addItem(pauseItem)
        self.pauseItem = pauseItem

        let refreshItem = NSMenuItem(title: L10n.t(.actionRecheck),
                                     action: #selector(handleRefresh),
                                     keyEquivalent: "")
        refreshItem.target = self
        menu.addItem(refreshItem)

        let restartItem = NSMenuItem(title: L10n.t(.actionRestartDesktopService),
                                     action: #selector(handleRestartDesktopService),
                                     keyEquivalent: "")
        restartItem.target = self
        menu.addItem(restartItem)
        menu.addItem(.separator())

        let dockItem = NSMenuItem(title: L10n.t(.menuDockToWechatRight),
                                  action: #selector(handleToggleDock),
                                  keyEquivalent: "")
        dockItem.target = self
        menu.addItem(dockItem)
        self.dockItem = dockItem
        menu.addItem(.separator())

        let quitItem = NSMenuItem(title: L10n.t(.quitApp),
                                  action: #selector(handleQuit),
                                  keyEquivalent: "q")
        quitItem.target = self
        menu.addItem(quitItem)
    }

    public func menuWillOpen(_ menu: NSMenu) {
        updateMenuState()
    }

    private func updateMenuState() {
        let visible = isWindowVisible?() ?? false
        windowItem?.title = L10n.t(visible ? .menuHideWindow : .menuShowWindow)
        let paused = isBotPaused?() ?? false
        pauseItem?.title = L10n.t(paused ? .actionResumeAutoReply : .actionPauseAutoReply)
        let copilotMode = (currentExecutionMode?() ?? "autonomous") == "copilot"
        autoModeItem?.state = copilotMode ? .off : .on
        copilotModeItem?.state = copilotMode ? .on : .off
        dockItem?.state = (isDockEnabled?() ?? false) ? .on : .off
        statusItem.button?.toolTip = L10n.t(.appName)
    }

    @objc private func statusItemClicked(_ sender: AnyObject?) {
        let event = NSApp.currentEvent
        let isSecondaryClick = event?.type == .rightMouseUp
            || (event?.type == .leftMouseUp && event?.modifierFlags.contains(.control) == true)
        if isSecondaryClick {
            updateMenuState()
            statusItem.menu = menu
            statusItem.button?.performClick(nil)
            statusItem.menu = nil
        } else {
            onToggleWindow?()
        }
    }

    @objc private func handleToggleWindow() {
        onToggleWindow?()
    }

    @objc private func handleSelectAutoMode() {
        onSelectExecutionMode?("autonomous")
    }

    @objc private func handleSelectCopilotMode() {
        onSelectExecutionMode?("copilot")
    }

    @objc private func handleTogglePause() {
        onTogglePause?()
    }

    @objc private func handleRefresh() {
        onRefresh?()
    }

    @objc private func handleRestartDesktopService() {
        onRestartDesktopService?()
    }

    @objc private func handleToggleDock() {
        onToggleDock?()
    }

    @objc private func handleQuit() {
        onQuit?()
    }
}
