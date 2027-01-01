import AppKit
import CoreGraphics

var failures: [String] = []

func check(_ condition: Bool, _ message: String) {
    if !condition {
        failures.append(message)
    }
}

func close(_ a: CGFloat, _ b: CGFloat) -> Bool {
    return abs(a - b) < 0.01
}

// 1. The default window is smaller than the old 1180×800 workbench, while the minimum stays usable.
check(HostWindowLayout.defaultContentSize == CGSize(width: 960, height: 680),
      "default content size should be 960×680")
check(HostWindowLayout.defaultContentSize.width < 1180
        && HostWindowLayout.defaultContentSize.height < 800,
      "default window size must be smaller than 1180×800")
check(HostWindowLayout.minimumFrameSize == CGSize(width: 900, height: 640),
      "minimum frame size should stay 900×640")
check(HostWindowLayout.collapsedSidebarWidth == 56
        && HostWindowLayout.expandedSidebarWidth == 188,
      "sidebar widths should be 56 collapsed / 188 expanded")
check(HostWindowLayout.shouldCollapseSidebar(windowWidth: 960, screenWidth: 1280),
      "a 1280-wide screen should collapse the sidebar")
check(!HostWindowLayout.shouldCollapseSidebar(windowWidth: 960, screenWidth: 1440),
      "default window on a 1440-wide screen should keep the expanded sidebar")
check(HostWindowLayout.shouldCollapseSidebar(windowWidth: 930, screenWidth: 1440),
      "a narrow window should collapse the sidebar even on a large screen")

// 2. CoreGraphics frames (top-left origin) convert to AppKit frames (bottom-left origin).
let coreGraphics = CGRect(x: 100, y: 0, width: 880, height: 640)
let appKit = HostWindowDocking.appKitFrame(fromCoreGraphics: coreGraphics, mainScreenHeight: 900)
check(appKit == CGRect(x: 100, y: 260, width: 880, height: 640),
      "CG y=0 should map to the top of a 900pt main screen, got \(appKit)")

// A window on a display above the main screen (negative CoreGraphics Y) maps to the upper screen.
let above = HostWindowDocking.appKitFrame(
    fromCoreGraphics: CGRect(x: -536, y: -1440, width: 2560, height: 1440),
    mainScreenHeight: 900
)
check(above == CGRect(x: -536, y: 900, width: 2560, height: 1440),
      "display above main screen should convert to AppKit y=900, got \(above)")

// 3. Enough room on the right: left edge sits exactly one gap after WeChat and tops align.
let visible = CGRect(x: 0, y: 0, width: 2560, height: 1385)
let wechat = CGRect(x: 100, y: 600, width: 880, height: 640)
let hostSize = CGSize(width: 960, height: 680)
let docked = HostWindowDocking.dockedFrame(hostSize: hostSize, wechatFrame: wechat, visibleFrame: visible)
check(close(docked.minX, wechat.maxX + HostWindowDocking.gap),
      "host should sit one gap to the right of WeChat, got x=\(docked.minX)")
check(close(docked.maxY, wechat.maxY),
      "host top should align with WeChat top, got maxY=\(docked.maxY)")
check(docked.size == hostSize, "host size should be preserved when it fits")

// 4. Not enough room on the right: hug the screen's right edge instead of leaving the display.
let smallVisible = CGRect(x: 0, y: 0, width: 1440, height: 815)
let smallWechat = CGRect(x: 0, y: 100, width: 880, height: 640)
let clamped = HostWindowDocking.dockedFrame(hostSize: hostSize,
                                            wechatFrame: smallWechat,
                                            visibleFrame: smallVisible)
check(close(clamped.maxX, smallVisible.maxX),
      "without right-side room the host should hug the right edge, got maxX=\(clamped.maxX)")
check(clamped.minX >= smallVisible.minX && clamped.maxY <= smallVisible.maxY,
      "clamped host must stay inside the visible frame, got \(clamped)")

// 5. Top alignment is clamped when it would leave the visible screen.
let highWechat = CGRect(x: 100, y: 800, width: 880, height: 640)
let topClamped = HostWindowDocking.dockedFrame(hostSize: hostSize,
                                               wechatFrame: highWechat,
                                               visibleFrame: visible)
check(topClamped.maxY <= visible.maxY,
      "host top must not exceed the visible frame, got \(topClamped)")
check(close(topClamped.maxY, visible.maxY),
      "top-clamped host should rest at the visible frame's top")

// 6. A host larger than the visible frame is clamped into it rather than placed offscreen.
let tinyVisible = CGRect(x: 0, y: 0, width: 800, height: 500)
let tiny = HostWindowDocking.dockedFrame(hostSize: hostSize,
                                         wechatFrame: CGRect(x: 0, y: 50, width: 500, height: 400),
                                         visibleFrame: tinyVisible)
check(tiny.width <= tinyVisible.width && tiny.height <= tinyVisible.height,
      "host must shrink to fit the visible frame, got \(tiny)")
check(tiny.minX >= tinyVisible.minX && tiny.maxY <= tinyVisible.maxY,
      "shrunk host must remain in the visible frame, got \(tiny)")

// 7. The real window controller moves an NSWindow to the docked frame on the right of WeChat.
let suite = "HostWindowDockControllerTest-\(UUID().uuidString)"
let defaults = UserDefaults(suiteName: suite)!
defaults.removePersistentDomain(forName: suite)
defer { defaults.removePersistentDomain(forName: suite) }
let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 960, height: 680),
                      styleMask: [.titled, .resizable],
                      backing: .buffered,
                      defer: false)
let fixedWechat = CGRect(x: 100, y: 300, width: 880, height: 640)
let fixedVisible = CGRect(x: 0, y: 0, width: 2560, height: 1385)
let controller = HostWindowDockController(window: window, defaults: defaults) {
    return (wechatFrame: fixedWechat, visibleFrame: fixedVisible)
}
let previousFrame = window.frame
check(controller.snapNow(), "controller should snap when a WeChat frame is available")
let expectedFromController = HostWindowDocking.dockedFrame(hostSize: previousFrame.size,
                                                           wechatFrame: fixedWechat,
                                                           visibleFrame: fixedVisible)
check(close(window.frame.minX, expectedFromController.minX)
        && close(window.frame.minY, expectedFromController.minY)
        && close(window.frame.width, expectedFromController.width)
        && close(window.frame.height, expectedFromController.height),
      "NSWindow should move to the docked frame, got \(window.frame), expected \(expectedFromController)")
controller.isEnabled = false
check(!controller.snapNow(), "disabled controller must not snap")
check(close(window.frame.minX, expectedFromController.minX),
      "disabling docking must leave the window where it is")
check(defaults.object(forKey: HostWindowDockController.enabledDefaultsKey) as? Bool == false,
      "docking toggle must persist in UserDefaults")
controller.isEnabled = true
check(close(window.frame.minX, expectedFromController.minX)
        && close(window.frame.maxY, expectedFromController.maxY),
      "re-enabling docking should snap the window again")
window.close()

if failures.isEmpty {
    print("{\"ok\":true}")
    exit(0)
} else {
    for failure in failures {
        fputs("FAIL: \(failure)\n", stderr)
    }
    exit(1)
}
