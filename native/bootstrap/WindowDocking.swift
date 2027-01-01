// WindowDocking.swift: compact default window size and geometry for docking beside WeChat.
import AppKit
import CoreGraphics

public enum HostWindowLayout {
    /// Smaller than the old 1180×800 workbench so the window can sit beside WeChat.
    public static let defaultContentSize = CGSize(width: 960, height: 680)
    /// Smallest frame accepted when the user resizes the window.
    public static let minimumFrameSize = CGSize(width: 900, height: 640)
    /// Sidebar widths: icon + label, and the collapsed single icon column.
    public static let expandedSidebarWidth: CGFloat = 188
    public static let collapsedSidebarWidth: CGFloat = 56
    public static let sidebarCollapseScreenWidth: CGFloat = 1400
    public static let sidebarCollapseWindowWidth: CGFloat = 940

    /// A narrow window or a narrow screen switches the sidebar to an icon-only column.
    public static func shouldCollapseSidebar(windowWidth: CGFloat, screenWidth: CGFloat) -> Bool {
        return windowWidth < sidebarCollapseWindowWidth || screenWidth < sidebarCollapseScreenWidth
    }
}

public enum HostWindowDocking {
    public static let gap: CGFloat = 8

    /// Converts a CoreGraphics window frame (top-left origin, relative to the main display)
    /// into AppKit screen coordinates (bottom-left origin).
    public static func appKitFrame(fromCoreGraphics rect: CGRect, mainScreenHeight: CGFloat) -> CGRect {
        return CGRect(x: rect.minX,
                      y: mainScreenHeight - rect.maxY,
                      width: rect.width,
                      height: rect.height)
    }

    /// Places the host window directly to the right of WeChat, top aligned, inside the visible
    /// screen area. When there is not enough room on the right it hugs the screen's right edge.
    public static func dockedFrame(hostSize: CGSize, wechatFrame: CGRect, visibleFrame: CGRect) -> CGRect {
        let width = min(hostSize.width, visibleFrame.width)
        let height = min(hostSize.height, visibleFrame.height)
        let preferredX = wechatFrame.maxX + gap
        let rightMostX = visibleFrame.maxX - width
        let x = min(max(preferredX, visibleFrame.minX), rightMostX)
        let preferredY = wechatFrame.maxY - height
        let topMostY = visibleFrame.maxY - height
        let y = min(max(preferredY, visibleFrame.minY), topMostY)
        return CGRect(x: x, y: y, width: width, height: height)
    }
}

public enum WeChatWindowLocator {
    /// The largest on-screen top-level WeChat window, in AppKit screen coordinates.
    public static func mainWindowFrame() -> CGRect? {
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: "com.tencent.xinWeChat")
        let pids = Set(apps.map { $0.processIdentifier })
        guard !pids.isEmpty else { return nil }
        let entries = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                                 kCGNullWindowID) as? [[String: Any]] ?? []
        var best: CGRect?
        for entry in entries {
            guard let pid = entry[kCGWindowOwnerPID as String] as? NSNumber,
                  pids.contains(pid.int32Value),
                  let layer = entry[kCGWindowLayer as String] as? NSNumber,
                  layer.intValue == 0,
                  let bounds = entry[kCGWindowBounds as String] as? [String: Any],
                  let cgFrame = CGRect(dictionaryRepresentation: bounds as CFDictionary),
                  cgFrame.width >= 300,
                  cgFrame.height >= 200,
                  (entry[kCGWindowIsOnscreen as String] as? Bool) == true else { continue }
            if let current = best {
                if cgFrame.width * cgFrame.height > current.width * current.height {
                    best = cgFrame
                }
            } else {
                best = cgFrame
            }
        }
        guard let cgFrame = best, let mainScreen = NSScreen.screens.first else { return nil }
        return HostWindowDocking.appKitFrame(fromCoreGraphics: cgFrame,
                                              mainScreenHeight: mainScreen.frame.height)
    }

    /// The screen that displays the largest part of the given AppKit frame.
    public static func screen(containing frame: CGRect) -> NSScreen? {
        var best: NSScreen?
        var bestArea: CGFloat = 0
        for screen in NSScreen.screens {
            let intersection = screen.frame.intersection(frame)
            let area = intersection.isNull ? 0 : intersection.width * intersection.height
            if area > bestArea {
                best = screen
                bestArea = area
            }
        }
        return best
    }
}

private func framesApproximatelyEqual(_ a: CGRect, _ b: CGRect, tolerance: CGFloat = 0.5) -> Bool {
    return abs(a.minX - b.minX) < tolerance
        && abs(a.minY - b.minY) < tolerance
        && abs(a.width - b.width) < tolerance
        && abs(a.height - b.height) < tolerance
}

/// Keeps the host window snapped to the right edge of the main WeChat window.
/// The user can turn the behavior off from the menu bar's right-click menu.
public final class HostWindowDockController {
    public static let enabledDefaultsKey = "host_dock_to_wechat_right"
    public static let defaultPollInterval: TimeInterval = 0.5

    private let window: NSWindow
    private let defaults: UserDefaults
    private let targetProvider: () -> (wechatFrame: CGRect, visibleFrame: CGRect)?
    private var timer: Timer?
    public var isEnabled: Bool {
        didSet {
            defaults.set(isEnabled, forKey: Self.enabledDefaultsKey)
            if isEnabled && !oldValue {
                snapNow()
            }
        }
    }

    public init(window: NSWindow,
                defaults: UserDefaults = .standard,
                targetProvider: @escaping () -> (wechatFrame: CGRect, visibleFrame: CGRect)? =
                    HostWindowDockController.currentDockTarget) {
        self.window = window
        self.defaults = defaults
        self.targetProvider = targetProvider
        if defaults.object(forKey: Self.enabledDefaultsKey) == nil {
            self.isEnabled = true
        } else {
            self.isEnabled = defaults.bool(forKey: Self.enabledDefaultsKey)
        }
    }

    deinit {
        timer?.invalidate()
    }

    public func start(interval: TimeInterval = HostWindowDockController.defaultPollInterval) {
        stop()
        let pollTimer = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
            self?.tick()
        }
        RunLoop.main.add(pollTimer, forMode: .common)
        timer = pollTimer
    }

    public func stop() {
        timer?.invalidate()
        timer = nil
    }

    /// The current WeChat main window frame and the visible area of the screen that contains it.
    public static func currentDockTarget() -> (wechatFrame: CGRect, visibleFrame: CGRect)? {
        guard let wechatFrame = WeChatWindowLocator.mainWindowFrame(),
              let screen = WeChatWindowLocator.screen(containing: wechatFrame) else { return nil }
        return (wechatFrame, screen.visibleFrame)
    }

    /// Computes the docked frame from the current WeChat window and moves the host there.
    /// Returns false when docking is disabled or WeChat has no observable on-screen window.
    @discardableResult
    public func snapNow() -> Bool {
        guard isEnabled else { return false }
        guard let dockTarget = targetProvider() else { return false }
        let targetFrame = HostWindowDocking.dockedFrame(hostSize: window.frame.size,
                                                        wechatFrame: dockTarget.wechatFrame,
                                                        visibleFrame: dockTarget.visibleFrame)
        if !framesApproximatelyEqual(window.frame, targetFrame) {
            window.setFrame(targetFrame, display: true)
        }
        return true
    }

    private func tick() {
        guard isEnabled, window.isVisible, !window.isMiniaturized,
              !window.styleMask.contains(.fullScreen) else { return }
        // Do not fight a drag in progress; snap again once the mouse is released.
        guard NSEvent.pressedMouseButtons == 0 else { return }
        _ = snapNow()
    }
}
