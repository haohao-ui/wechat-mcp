import AppKit
import CoreGraphics
import ImageIO
import CryptoKit
import Darwin
import ScreenCaptureKit

let base = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".wechat-rpa")

func checkPrivate(_ path: URL, type: FileAttributeType, mode: Int) throws {
    let info = try FileManager.default.attributesOfItem(atPath:path.path)
    guard info[.type] as? FileAttributeType == type,
          (info[.ownerAccountID] as? NSNumber)?.uint32Value == getuid(),
          (info[.posixPermissions] as? NSNumber)?.intValue == mode else { throw Failure.invalid("unsafe_private_path") }
}

/// Captures one WeChat window at its native pixel scale (no shadow).
/// macOS 14+: ScreenCaptureKit (CGWindowListCreateImage is unavailable on macOS 15+); older: CGWindowList.
/// The window normalised to points, after the screen check passed.
func checkedScreen(_ window: [String:Any], regions: Set<String>? = nil) throws -> CGImage {
    let raw = try windowImage(window)
    let (image, scale) = try normalizedFrame(raw, window: window)
    _ = try checkAnchors(raw, scale: scale, layout: try currentLayout(), regions: regions)
    return image
}

func windowImage(_ window: [String:Any]) throws -> CGImage {
    let id = window["window_id"] as! UInt32
    #if compiler(>=5.9)  // SCScreenshotManager needs the macOS 14 SDK (Xcode 15+); older toolchains build CG only.
    if #available(macOS 14, *) {
        let done = DispatchSemaphore(value:0)
        var image: CGImage?
        var reason = "window_not_shareable"
        SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly:true) { content, error in
            guard let target = content?.windows.first(where: { $0.windowID == id }) else {
                reason = error.map { "shareable_content: \($0.localizedDescription)" } ?? reason
                done.signal(); return
            }
            let filter = SCContentFilter(desktopIndependentWindow:target)
            let config = SCStreamConfiguration()
            let scale = Double(filter.pointPixelScale)
            config.width = Int((target.frame.width*scale).rounded())
            config.height = Int((target.frame.height*scale).rounded())
            config.showsCursor = false
            config.ignoreShadowsSingleWindow = true
            SCScreenshotManager.captureImage(contentFilter:filter, configuration:config) { captured, error in
                image = captured
                if let error = error { reason = "capture: \(error.localizedDescription)" }
                done.signal()
            }
        }
        guard done.wait(timeout:.now()+5) == .success, let image = image else {
            // Typically missing Screen Recording permission; logged for the operator, retried by the bot.
            fputs("window capture failed: \(reason)\n", stderr)
            throw Failure.invalid("window_capture_failed")
        }
        return image
    }
    #endif
    guard let image = CGWindowListCreateImage(.null,.optionIncludingWindow,id,[.boundsIgnoreFraming,.bestResolution]) else {
        throw Failure.invalid("window_capture_failed")
    }
    return image
}

func selectedWindow() throws -> [String:Any] {
    let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements],kCGNullWindowID) as? [[String:Any]] ?? []
    let choices: [[String:Any]] = rows.compactMap { row in
        guard let owner = row[kCGWindowOwnerName as String] as? String, ["WeChat","微信"].contains(owner),
              row[kCGWindowLayer as String] as? Int == 0,
              let id = row[kCGWindowNumber as String] as? UInt32,
              let pid = row[kCGWindowOwnerPID as String] as? Int32,
              let bounds = row[kCGWindowBounds as String] as? [String:Any],
              let rect = CGRect(dictionaryRepresentation:bounds as CFDictionary),rect.width > 0,rect.height > 0 else { return nil }
        return ["window_id":id,"pid":Int(pid),"x":Double(rect.minX),"y":Double(rect.minY),"width":Double(rect.width),"height":Double(rect.height),"on_screen":true]
    }
    guard let result = choices.sorted(by:{
        let a=($0["width"] as! Double)*($0["height"] as! Double),b=($1["width"] as! Double)*($1["height"] as! Double)
        return a == b ? ($0["window_id"] as! UInt32) < ($1["window_id"] as! UInt32) : a > b
    }).first else { throw Failure.invalid("wechat_not_visible") }
    return result
}

func axValue<T>(_ element: AXUIElement, _ attribute: String, _ type: AXValueType, _ empty: T) -> T? {
    var raw: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attribute as CFString, &raw) == .success, let raw = raw,
          CFGetTypeID(raw) == AXValueGetTypeID() else { return nil }
    var value = empty
    return AXValueGetValue(raw as! AXValue, type, &value) ? value : nil
}

func axElement(_ owner: AXUIElement, _ attribute: String) -> AXUIElement? {
    var raw: CFTypeRef?
    guard AXUIElementCopyAttributeValue(owner, attribute as CFString, &raw) == .success, let value = raw,
          CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
    return (value as! AXUIElement)
}

func axFlag(_ element: AXUIElement, _ attribute: String) -> Bool {
    var raw: CFTypeRef?
    return AXUIElementCopyAttributeValue(element, attribute as CFString, &raw) == .success && (raw as? Bool) == true
}

/// Un-minimizes WeChat's main window (dedicated-machine mode). Throws when there is nothing to restore.
func restoreMinimizedWeChat() throws {
    func unavailable(_ why: String) -> Failure {
        fputs("restore minimized WeChat: \(why)\n", stderr)  // operator diagnostics in bot-worker.log
        return Failure.invalid("wechat_not_visible")
    }
    guard AXIsProcessTrusted() else { throw unavailable("accessibility not trusted") }
    guard let app = NSRunningApplication.runningApplications(withBundleIdentifier:"com.tencent.xinWeChat").first else {
        throw unavailable("WeChat not running")
    }
    let ax = AXUIElementCreateApplication(app.processIdentifier)
    var raw: CFTypeRef?
    let windows = AXUIElementCopyAttributeValue(ax, kAXWindowsAttribute as CFString, &raw) == .success ? (raw as? [AXUIElement] ?? []) : []
    let minimized = windows.filter { axFlag($0, kAXMinimizedAttribute as String) }
    fputs("restore minimized WeChat: \(windows.count) AX windows, \(minimized.count) minimized\n", stderr)
    // Several minimized windows (e.g. an image viewer too): restore only the main one, else wait.
    guard let target = axElement(ax, kAXMainWindowAttribute as String).flatMap({ main in minimized.first { CFEqual($0, main) } })
            ?? (windows.count == 1 && minimized.count == 1 ? minimized[0] : nil),
          AXUIElementSetAttributeValue(target, kAXMinimizedAttribute as CFString, kCFBooleanFalse) == .success else {
        throw unavailable("no unique minimized main window or un-minimize refused")
    }
    Thread.sleep(forTimeInterval:0.6)
}

/// Returns the WeChat main window at the calibrated 880x640 points.
/// manage == true (dedicated machine): restores a minimized main window and resizes it, moving it
/// back inside its display when 880x640 would not fit. Only the AX main window is ever touched,
/// never in full screen; any doubt (several candidates, no permission, change not taking effect)
/// is "window unavailable" and retried next sweep. manage == false: check only.
///
/// In dedicated-machine mode the operator may bring the Wbot window (or another app) to the front.
/// Clicks are refused while WeChat is covered (wechat_row_not_topmost), so bring WeChat back before
/// every managed GUI operation. Mirrors `wechat_click activate` in native/click/main.swift.
func bringWeChatToFront(pid: pid_t) {
    guard pid > 0, let app = NSRunningApplication(processIdentifier: pid), !app.isTerminated else { return }
    if !app.isActive || NSWorkspace.shared.frontmostApplication?.processIdentifier != pid {
        _ = app.activate(options: [.activateIgnoringOtherApps])
        let deadline = ProcessInfo.processInfo.systemUptime + 0.75
        while (!app.isActive || NSWorkspace.shared.frontmostApplication?.processIdentifier != pid)
                && ProcessInfo.processInfo.systemUptime < deadline {
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.025))
        }
    }
    // Restoring Wbot from the Dock may put it above WeChat even while WeChat is still active.
    // Raise only WeChat's main window.
    if AXIsProcessTrusted() {
        let client = AXUIElementCreateApplication(pid)
        var window: CFTypeRef?
        if AXUIElementCopyAttributeValue(client, kAXMainWindowAttribute as CFString, &window) == .success,
           let main = window, CFGetTypeID(main) == AXUIElementGetTypeID() {
            _ = AXUIElementPerformAction(main as! AXUIElement, kAXRaiseAction as CFString)
        }
    }
}

func readyWindow(manage: Bool) throws -> (window: [String:Any], resized: Bool) {
    var window: [String:Any]
    do { window = try selectedWindow() } catch Failure.invalid("wechat_not_visible") where manage {
        try restoreMinimizedWeChat()
        window = try selectedWindow()
    }
    if manage { bringWeChatToFront(pid: pid_t(window["pid"] as? Int ?? 0)) }
    let x = window["x"] as! Double, y = window["y"] as! Double
    let width = window["width"] as! Double, height = window["height"] as! Double
    if width.rounded() == 880 && height.rounded() == 640 { return (window, false) }
    guard manage, AXIsProcessTrusted() else { throw Failure.invalid("unsupported_image_geometry") }
    let ax = AXUIElementCreateApplication(pid_t(window["pid"] as! Int))
    var listed: CFTypeRef?
    let windows = AXUIElementCopyAttributeValue(ax, kAXWindowsAttribute as CFString, &listed) == .success ? (listed as? [AXUIElement] ?? []) : []
    // An image viewer or preview in front is itself the AX main window: with more than one visible
    // WeChat window we cannot tell which is the chat window, so touch nothing and wait.
    guard windows.filter({ !axFlag($0, kAXMinimizedAttribute as String) }).count == 1,
          let element = axElement(ax, kAXMainWindowAttribute as String),
          !axFlag(element, kAXMinimizedAttribute as String), !axFlag(element, "AXFullScreen"),
          let origin = axValue(element, kAXPositionAttribute as String, .cgPoint, CGPoint.zero),
          let size = axValue(element, kAXSizeAttribute as String, .cgSize, CGSize.zero),
          abs(origin.x - x) < 1, abs(origin.y - y) < 1, abs(size.width - width) < 1, abs(size.height - height) < 1 else {
        // The largest WeChat window is not the main window (e.g. an image viewer): do not touch it.
        throw Failure.invalid("wechat_not_visible")
    }
    var display = CGDirectDisplayID(0), count = UInt32(0)
    guard CGGetDisplaysWithPoint(CGPoint(x:x + width/2, y:y + height/2), 1, &display, &count) == .success, count == 1 else {
        throw Failure.invalid("unsupported_image_geometry")
    }
    let bounds = CGDisplayBounds(display)
    var target = CGPoint(x:max(bounds.minX, min(x, bounds.maxX - 880)), y:max(bounds.minY + 25, min(y, bounds.maxY - 640)))
    if target != origin {
        guard let position = AXValueCreate(.cgPoint, &target),
              AXUIElementSetAttributeValue(element, kAXPositionAttribute as CFString, position) == .success else {
            throw Failure.invalid("unsupported_image_geometry")
        }
    }
    var wanted = CGSize(width:880, height:640)
    guard let value = AXValueCreate(.cgSize, &wanted),
          AXUIElementSetAttributeValue(element, kAXSizeAttribute as CFString, value) == .success else {
        throw Failure.invalid("unsupported_image_geometry")
    }
    Thread.sleep(forTimeInterval:0.3)
    let after = try selectedWindow()
    guard after["window_id"] as? UInt32 == window["window_id"] as? UInt32,
          (after["width"] as! Double).rounded() == 880, (after["height"] as! Double).rounded() == 640 else {
        throw Failure.invalid("unsupported_image_geometry")
    }
    return (after, true)
}

func screenGate(_ window: [String:Any]) throws {
    let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements],kCGNullWindowID) as? [[String:Any]] ?? []
    let infos = windowInfos(rows)
    let pid = Int32(window["pid"] as? Int ?? 0)
    let width = window["width"] as? Double ?? 880
    let height = window["height"] as? Double ?? 640
    let mainSize = CGSize(width: width, height: height)

    var focusedIdent: String? = nil
    if pid > 0, AXIsProcessTrusted() {
        let ax = AXUIElementCreateApplication(pid)
        var ref: CFTypeRef?
        if AXUIElementCopyAttributeValue(ax, "AXFocusedUIElement" as CFString, &ref) == .success,
           let ref = ref, CFGetTypeID(ref) == AXUIElementGetTypeID() {
            let element = unsafeBitCast(ref, to: AXUIElement.self)
            var idRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(element, "AXIdentifier" as CFString, &idRef) == .success,
               let ident = idRef as? String {
                focusedIdent = ident
            }
        }
    }
    if focusedIdent == nil, AXIsProcessTrusted() {
        let sys = AXUIElementCreateSystemWide()
        var ref: CFTypeRef?
        if AXUIElementCopyAttributeValue(sys, "AXFocusedUIElement" as CFString, &ref) == .success,
           let ref = ref, CFGetTypeID(ref) == AXUIElementGetTypeID() {
            let element = unsafeBitCast(ref, to: AXUIElement.self)
            var idRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(element, "AXIdentifier" as CFString, &idRef) == .success,
               let ident = idRef as? String {
                focusedIdent = ident
            }
        }
    }

    if let kind = blockingScreen(windows: infos, wechatPID: pid, mainSize: mainSize, focusedIdentifier: focusedIdent) {
        throw Failure.invalid("screen_not_main:" + kind.rawValue)
    }
}

func writePNG(_ image: CGImage, path: URL) throws {
    guard let destination = CGImageDestinationCreateWithURL(path as CFURL,"public.png" as CFString,1,nil) else { throw Failure.invalid("png_failed") }
    CGImageDestinationAddImage(destination,image,nil)
    guard CGImageDestinationFinalize(destination) else { throw Failure.invalid("png_failed") }
    try FileManager.default.setAttributes([.posixPermissions:0o600],ofItemAtPath:path.path)
}

func pngData(_ image: CGImage) throws -> Data {
    let data = NSMutableData()
    guard let dest = CGImageDestinationCreateWithData(data as CFMutableData, "public.png" as CFString, 1, nil) else {
        throw Failure.invalid("png_failed")
    }
    CGImageDestinationAddImage(dest, image, nil)
    guard CGImageDestinationFinalize(dest) else {
        throw Failure.invalid("png_failed")
    }
    return data as Data
}

func resolveCurrentLayoutPath() throws -> String {
    let env = ProcessInfo.processInfo.environment
    if let explicit = env["WECHAT_LAYOUT"]?.trimmingCharacters(in: .whitespaces), !explicit.isEmpty {
        return explicit
    }
    guard let ver = wechatAppVersion() else {
        throw Failure.invalid("layout_missing")
    }
    let layoutDir = env["WECHAT_LAYOUT_DIR"] ?? (NSHomeDirectory() + "/.wechat-rpa/layout")
    guard let found = WechatLayout.path(forVersion: ver, directory: layoutDir) else {
        throw Failure.invalid("layout_missing")
    }
    return found
}

func drawAnnotatedLayout(_ image: CGImage, scale: Int, layout: WechatLayout) throws -> CGImage {
    let width = image.width
    let height = image.height
    guard let ctx = CGContext(
        data: nil,
        width: width,
        height: height,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
    ) else {
        throw Failure.invalid("bitmap_failed")
    }
    ctx.translateBy(x: 0, y: CGFloat(height))
    ctx.scaleBy(x: 1.0, y: -1.0)
    ctx.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    ctx.setLineWidth(CGFloat(max(2, 2 * scale)))
    ctx.setStrokeColor(red: 1.0, green: 0.0, blue: 0.0, alpha: 0.9)
    for (_, rect) in layout.regions {
        let box = CGRect(
            x: rect.x * Double(scale),
            y: rect.y * Double(scale),
            width: rect.w * Double(scale),
            height: rect.h * Double(scale)
        )
        ctx.stroke(box)
    }
    guard let annotated = ctx.makeImage() else {
        throw Failure.invalid("bitmap_failed")
    }
    return annotated
}

final class CaptureWorker {
    var cachedID = ""
    private var cachedGroup = false
    var cached: [String:Any] = [:]
    var cachedWindow: [String:Any] = [:]
    var files: [String:URL] = [:]
    var fileAttempts=Set<String>()
    var payloads: [String:(Data,String)] = [:]
    let media = base.appendingPathComponent("bot-media")
    var indicator: Process?
    var indicatorInput: FileHandle?
    let sessionProbe = SessionProbe()

    func showIndicator(_ window: [String:Any]) throws {
        if indicator?.isRunning != true {
            let process=Process(), pipe=Pipe()
            process.executableURL=base.appendingPathComponent("bin/wechat_overlay")
            process.arguments=["--status-only"]
            process.standardInput=pipe; process.standardOutput=FileHandle.nullDevice
            process.standardError=FileHandle.nullDevice
            try process.run()
            indicator=process; indicatorInput=pipe.fileHandleForWriting
            _ = fcntl(pipe.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1)
        }
        guard indicator?.isRunning == true else { throw Failure.invalid("status_indicator_exited") }
        var event=window; event["event"]="window"
        var data=try JSONSerialization.data(withJSONObject:event); data.append(10)
        try indicatorInput?.write(contentsOf:data)
    }

    deinit {
        try? indicatorInput?.close()
        if indicator?.isRunning == true { indicator?.terminate() }
    }

    init() throws {
        try FileManager.default.createDirectory(at:media,withIntermediateDirectories:true,attributes:[.posixPermissions:0o700])
        try checkPrivate(media,type:.typeDirectory,mode:0o700)
    }

    func titleAccepted(_ accepted: Set<String>) -> Bool {
        guard let titles=cached["title_lines"] as? [String], titles.count==1 else { return false }
        return titleMatches(titles[0], accepted)
    }

    /// Keeps the last 40 analyzed window captures (0600, local only) so a skipped message can be
    /// explained afterwards from the exact pixels; core logs the snapshot_id it decided on.
    /// 「转文字」 must be read the same at 2x and 3x (closed vocabulary of one word, edit distance ≤ 1);
    /// returns its box in window points from the 3x read, or nil when the reads disagree.
    func voiceTranscribeButton(_ image: CGImage, _ area: CGRect) throws -> CGRect? {
        let rect=area.integral.intersection(CGRect(x:0,y:0,width:image.width,height:image.height))
        guard !rect.isNull, let crop=image.cropping(to:rect) else { return nil }
        func distance(_ a:[Character],_ b:[Character]) -> Int {
            var previous=Array(0...b.count)
            for (i,x) in a.enumerated() {
                var row=[i+1]
                for (j,y) in b.enumerated() { row.append(min(row[j]+1,previous[j+1]+1,previous[j]+(x==y ? 0:1))) }
                previous=row
            }
            return previous[b.count]
        }
        var found:[CGRect]=[]
        for scale in [2,3] {
            guard let context=CGContext(data:nil,width:crop.width*scale,height:crop.height*scale,bitsPerComponent:8,bytesPerRow:0,
                    space:CGColorSpaceCreateDeviceRGB(),bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
            context.interpolationQuality = .high
            context.draw(crop,in:CGRect(x:0,y:0,width:crop.width*scale,height:crop.height*scale))
            guard let big=context.makeImage() else { return nil }
            let hits=try recognizeContactLines(image:big,timeout:3).filter { line in
                let text=Array((line["text"] as? String ?? "").filter { !$0.isWhitespace && !"•·.。".contains($0) })
                return text.count >= 2 && text.count <= 4 && distance(text,Array("转文字")) <= 1
            }
            guard hits.count==1,let h=hits.first else { return nil }
            let s=Double(scale)
            found.append(CGRect(x:rect.minX+(h["x"] as? Double ?? 0)/s,y:rect.minY+(h["y"] as? Double ?? 0)/s,
                                width:(h["w"] as? Double ?? 0)/s,height:(h["h"] as? Double ?? 0)/s))
        }
        guard found.count==2, abs(found[0].midX-found[1].midX) < 8, abs(found[0].midY-found[1].midY) < 6 else { return nil }
        return found[1]
    }
    func keepDiagnosticFrame(_ image: CGImage, snapshot: String) {
        let directory=base.appendingPathComponent("tmp/frames")
        try? FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true,attributes:[.posixPermissions:0o700])
        let path=directory.appendingPathComponent(snapshot+".png")
        FileManager.default.createFile(atPath:path.path,contents:nil,attributes:[.posixPermissions:0o600])
        try? writePNG(image,path:path)
        let files=((try? FileManager.default.contentsOfDirectory(at:directory,includingPropertiesForKeys:[.contentModificationDateKey])) ?? [])
            .sorted { ((try? $0.resourceValues(forKeys:[.contentModificationDateKey]).contentModificationDate) ?? .distantPast) >
                      ((try? $1.resourceValues(forKeys:[.contentModificationDateKey]).contentModificationDate) ?? .distantPast) }
        for old in files.dropFirst(40) { try? FileManager.default.removeItem(at:old) }
    }
    private let watch = MessageWatch()

    func capture(_ recipient: String, accepted: Set<String>, manage: Bool) throws -> [String:Any] {
        let began=ProcessInfo.processInfo.systemUptime
        let (window, resized) = try readyWindow(manage:manage)
        try screenGate(window)
        let id = window["window_id"] as! UInt32
        let image = try windowImage(window)
        let normalized = try normalizedFrame(image,window:window)
        // Every poll, cached or not: a cached analysis was made under the map current at that time.
        _ = try checkAnchors(image, scale: normalized.scale, layout: try currentLayout())
        let snapshot = try watch.panelDigest(normalized.image, window: window)
        let reused = snapshot == cachedID && groupTitles == cachedGroup
        if !reused {
            cached = try analyzeFrame(image,window:window,mediaRoot:media,recipient:nil,group:groupTitles)
            var bubbles=cached["bubbles"] as? [[String:Any]] ?? []
            for i in bubbles.indices where bubbles[i]["kind"] as? String == "file" {
                let original=bubbles[i]["media_id"] as! String
                bubbles[i]["media_id"]=SHA256.hash(data:Data((snapshot+original+String(describing:bubbles[i]["y"])).utf8)).map { String(format:"%02x",$0) }.joined()
            }
            cached["bubbles"]=bubbles
            cachedGroup = groupTitles
            cachedID=snapshot; cachedWindow=window
            keepDiagnosticFrame(image,snapshot:snapshot)
        }
        guard titleAccepted(accepted) else { throw Failure.invalid("allowlisted_title_mismatch") }
        try? showIndicator(window)
        var result=cached
        result["snapshot_id"]=snapshot; result["window_id"]=id; result["ocr_cached"]=reused
        result["observed_title"]=(cached["title_lines"] as? [String])?.first ?? ""
        result["captured_at_ms"]=Int64(Date().timeIntervalSince1970*1000)
        result["capture_seconds"]=ProcessInfo.processInfo.systemUptime-began
        if resized { result["window_resized"]=true }
        return result
    }

    func request(_ request: [String:Any]) throws -> [String:Any] {
        guard request["protocol_version"] as? Int == 1,
              let operation=request["operation"] as? String,
              let params=request["params"] as? [String:Any] else { throw Failure.invalid("invalid_request") }
        if operation == "watch_changes" {
            let window = try readyWindow(manage: false).window
            try screenGate(window)
            let normalized = try normalizedFrame(windowImage(window), window: window)
            return try watch.changes(normalized.image, window: window,
                listRect: layoutRegion(currentLayout(), "session_list"), cachedID: cachedID)
        }
        if operation == "calibrate" {
            guard let ver = wechatAppVersion() else {
                throw Failure.invalid("layout_missing")
            }
            let layoutPath = try resolveCurrentLayoutPath()
            guard let data = try? Data(contentsOf: URL(fileURLWithPath: layoutPath)),
                  let layoutObj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw Failure.invalid("layout_missing")
            }
            let layout = try currentLayout()

            let (window, _) = try readyWindow(manage: false)
            let rawImage = try windowImage(window)
            let normalized = try normalizedFrame(rawImage, window: window)
            let scale = normalized.scale
            let theme = detectTheme(rawImage, scale: scale, layout: layout)
            let measured = measureAnchors(rawImage, scale: scale, layout: layout)

            let annotated = try drawAnnotatedLayout(rawImage, scale: scale, layout: layout)
            let pngBytes = try pngData(annotated)
            let base64 = pngBytes.base64EncodedString()

            var result: [String: Any] = [
                "wechat_version": ver,
                "layout_path": layoutPath,
                "layout": layoutObj,
                "measured": measured,
                "window": window,
                "scale": scale,
                "annotated_png_base64": base64
            ]
            if let theme = theme {
                result["theme"] = theme
            }
            return result
        }
        if operation.hasPrefix("friend_request_") {
            return try executeFriendRequestOperation(operation:operation, params:params, manage:params["manage_window"] as? Bool ?? false)
        }
        if isContactsOperation(operation) {
            return try executeContactsOperation(operation: operation, params: params, manage: params["manage_window"] as? Bool ?? false)
        }
        guard let recipient=params["recipient"] as? String,!recipient.isEmpty else { throw Failure.invalid("invalid_request") }
        // Exact match against the contact's configured name and aliases (OCR may drop emoji/symbols).
        let names=(params["accepted_names"] as? [String]) ?? [recipient]
        guard (1...20).contains(names.count), names.allSatisfy({ !$0.isEmpty && $0.count<=64 }) else { throw Failure.invalid("invalid_accepted_names") }
        let accepted=Set(names.map(cleanTitle))
        let manage=params["manage_window"] as? Bool ?? false  // Absent (older client): check only.
        groupTitles = params["group_title"] as? Bool ?? false
        if operation == "capture" { return try capture(recipient,accepted:accepted,manage:manage) }
        if operation == "prepare_quote" {
            guard let source=params["target"] as? [String:Any],
                  let snapshot=params["snapshot_id"] as? String,
                  let id=params["window_id"] as? UInt32,
                  let app=NSWorkspace.shared.frontmostApplication,
                  ["com.tencent.xinWeChat","com.tencent.WeChat"].contains(app.bundleIdentifier ?? "")
                  else { throw Failure.invalid("missing_quote_identity") }
            let frame=try capture(recipient,accepted:accepted,manage:false)
            guard frame["window_id"] as? UInt32 == id, frame["snapshot_id"] as? String == snapshot,
                  let rows=frame["bubbles"] as? [[String:Any]],
                  let box=verifiedQuoteBox(source, rows:rows)
                  else { throw Failure.invalid("quote_source_changed") }
            let window=try readyWindow(manage:false).window
            guard let x=window["x"] as? Double, let y=window["y"] as? Double else { throw Failure.invalid("invalid_window_bounds") }
            let region=try layoutRegion(try currentLayout(),"chat_content")
            let hit=CGRect(x:x+region.minX+box.midX-5,y:y+region.minY+box.midY-5,width:10,height:10)
            try chooseContextMenu(hit,menu:"quote",app:app) {
                let latest=try readyWindow(manage:false).window
                try screenGate(latest)
                guard app.isActive, latest["window_id"] as? UInt32 == id,
                      latest["x"] as? Double == x, latest["y"] as? Double == y,
                      latest["pid"] as? Int == Int(app.processIdentifier)
                      else { throw Failure.invalid("quote_before_press_changed") }
                if try self.watch.panelDigest(normalizedFrame(windowImage(latest),window:latest).image,window:latest) != snapshot {
                    // Moving the pointer may reveal a scrollbar. Re-read the
                    // title and require the entire source and position unchanged.
                    let again=try self.capture(recipient,accepted:accepted,manage:false)
                    guard again["window_id"] as? UInt32 == id,
                          let current=again["bubbles"] as? [[String:Any]],
                          verifiedQuoteBox(source,rows:current) == box
                    else { throw Failure.invalid("quote_source_moved") }
                }
            }
            pauseUI(0.14)
            let after=try capture(recipient,accepted:accepted,manage:false)
            guard app.isActive, after["window_id"] as? UInt32 == id else { throw Failure.invalid("quote_window_changed") }
            // The gateway reads the actual quote under the editor again before Return.
            return ["verified":true]
        }
        if operation == "scroll_chat" {
            guard let direction=params["direction"] as? String, direction=="up" || direction=="down",
                  let pages=params["pages"] as? Int, (1...40).contains(pages) else { throw Failure.invalid("invalid_scroll_request") }
            let window=try readyWindow(manage:manage).window
            try screenGate(window)
            guard titleAccepted(accepted) else { throw Failure.invalid("allowlisted_title_mismatch") }
            guard let wx=window["x"] as? Double,let wy=window["y"] as? Double else { throw Failure.invalid("invalid_window_bounds") }
            let layout = try currentLayout()
            let chatRegion = try layoutRegion(layout, "chat")
            let chat=CGRect(x:wx+chatRegion.minX,y:wy+chatRegion.minY,width:chatRegion.width,height:chatRegion.height)
            let linesPerTick = Int32(layout.scroll.linesPerTick)
            try act { try botActions.scroll(in:chat,lines:direction=="up" ? linesPerTick : -linesPerTick,ticks:pages) }
            pauseUI(0.1)
            pauseUI(0.3)
            return try capture(recipient,accepted:accepted,manage:manage)
        }
        if operation == "open_session" {
            guard let target=params["target"] as? String, !target.isEmpty, target.count<=64 else { throw Failure.invalid("invalid_session_target") }
            let targets=(params["target_names"] as? [String]) ?? [target]
            guard (1...20).contains(targets.count), targets.allSatisfy({ !$0.isEmpty && $0.count<=64 }) else { throw Failure.invalid("invalid_session_target") }
            return try openSessionRow(targets,probe:sessionProbe) {
                let window=try readyWindow(manage:manage).window
                try screenGate(window)
                return (window,try checkedScreen(window, regions: ["session_list"]))
            }
        }
        if operation == "sessions" {
            guard let names=params["names"] as? [String], !names.isEmpty, names.count<=50,
                  names.allSatisfy({ !$0.isEmpty && $0.count<=64 }) else { throw Failure.invalid("invalid_session_names") }
            let began=ProcessInfo.processInfo.systemUptime
            let (window,resized)=try readyWindow(manage:manage)
            try screenGate(window)
            let image=try checkedScreen(window, regions: ["session_list"])
            var result=try sessionProbe.probe(image,names:names,debug:params["debug"] as? Bool == true)
            watch.observedList = sessionProbe.cachedHash
            let layout=try currentLayout()
            let sessionListRect=try layoutRegion(layout, "session_list")
            if params["debug"] as? Bool == true, let list=image.cropping(to:sessionListRect) {
                let id=SHA256.hash(data:try canonicalBytes(list)).map { String(format:"%02x",$0) }.joined()
                try writePNG(list,path:media.appendingPathComponent(id+".png"))
                result["debug_media_id"]=id
            }
            result["capture_seconds"]=ProcessInfo.processInfo.systemUptime-began
            if resized { result["window_resized"]=true }
            return result
        }
        // Dev-only: capture each save step under ~/.wechat-rpa/debug-save/ only when this request asks for it.
        saveDebugDirectory = nil
        if params["debug_save"] as? Bool == true {
            saveDebugDirectory = base.appendingPathComponent("debug-save")
            if let directory=saveDebugDirectory {
                try? FileManager.default.removeItem(at:directory)
                try FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true,attributes:[.posixPermissions:0o700])
            }
        }
        if operation == "prepare_file" {
            let maxBytes: Int
            if let raw = params["max_bytes"] {
                guard let val = raw as? Int, val > 0 && val <= 200*1024*1024 else { throw Failure.invalid("invalid_max_bytes") }
                maxBytes = val
            } else {
                maxBytes = 50*1024*1024
            }
            let window=try readyWindow(manage:manage).window
            try screenGate(window)
            guard let id=params["media_id"] as? String,let snapshot=params["snapshot_id"] as? String else { throw Failure.invalid("missing_file_identity") }
            let frame=try capture(recipient,accepted:accepted,manage:manage)
            guard frame["snapshot_id"] as? String==snapshot,
                  let item=(frame["bubbles"] as? [[String:Any]])?.first(where:{ $0["media_id"] as? String==id && $0["kind"] as? String=="file" }),
                  let name=item["filename"] as? String else { throw Failure.invalid("file_snapshot_changed") }
            let ext=URL(fileURLWithPath:name).pathExtension.lowercased()
            guard ["pdf","txt","md","csv","json","docx","xlsx","xls","png","jpg","jpeg"].contains(ext) else { throw Failure.invalid("unsupported_file_type") }
            let directory=media.appendingPathComponent(id)
            try FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true,attributes:[.posixPermissions:0o700])
            try checkPrivate(directory,type:.typeDirectory,mode:0o700)
            let destination=directory.appendingPathComponent("incoming."+ext)
            if !FileManager.default.fileExists(atPath:destination.path) {
                guard !fileAttempts.contains(id) else { throw Failure.invalid("previous_download_outcome_unknown") }
                fileAttempts.insert(id)
                try closingDialogsOnFailure { try saveAttachment(item,window:cachedWindow,destination:destination,maxBytes:maxBytes) }
                try ensureWechatFrontmost()
                if let app=wechatApplication() { closeDownloadWindows(app) }
            }
            try FileManager.default.setAttributes([.posixPermissions:0o600],ofItemAtPath:destination.path)
            try checkPrivate(destination,type:.typeRegular,mode:0o600)
            let size=(try FileManager.default.attributesOfItem(atPath:destination.path)[.size] as? NSNumber)?.intValue ?? 0
            guard size>0 && size<=maxBytes else { throw Failure.invalid("file_size_limit") }
            files[id]=destination
            var result:[String:Any]=["media_id":id,"filename":name,"extension":ext,"size":size,"original_bytes":true]
            if ext=="pdf" { result["extraction"]=try pdfContents(destination) }
            return result
        }
        if operation == "transcribe_voice" {
            // Observed 2026-11-09: an unconverted voice shows a 「转文字」 button right of the bubble;
            // one click adds the transcript bubble just below it (folded into the voice by capture).
            guard let id=params["media_id"] as? String,let snapshot=params["snapshot_id"] as? String else { throw Failure.invalid("missing_voice_identity") }
            // Voices of the same duration have identical pixels (same media_id): pick the one nearest the
            // given y, then follow it by its rank from the bottom among those twins (new messages below
            // and transcripts inserted above shift y, not that rank).
            func twins(_ frame:[String:Any]) -> [[String:Any]] {
                (frame["bubbles"] as? [[String:Any]] ?? []).filter { $0["media_id"] as? String==id && $0["kind"] as? String=="voice" }
            }
            let frame=try capture(recipient,accepted:accepted,manage:manage)
            let first=twins(frame)
            guard frame["snapshot_id"] as? String==snapshot, !first.isEmpty else { throw Failure.invalid("voice_snapshot_changed") }
            let targetY=params["y"] as? Int ?? (first.last!["y"] as? Int ?? 0)
            guard let chosen=first.indices.min(by:{ abs((first[$0]["y"] as? Int ?? 0)-targetY) < abs((first[$1]["y"] as? Int ?? 0)-targetY) }),
                  abs((first[chosen]["y"] as? Int ?? 0)-targetY) <= 60 else { throw Failure.invalid("voice_position_unknown") }
            let rank=first.count-1-chosen
            func voice(_ frame:[String:Any]) -> [String:Any]? {
                let all=twins(frame)
                return all.count > rank ? all[all.count-1-rank] : nil
            }
            let item=first[chosen]
            _ = item  // an existing transcript may still be loading: settled below, never clicked again
            // Several voices in a row: converting the first converts the following ones by itself
            // (user, 2026-11-10). After an earlier voice of this batch, wait read-only before clicking.
            let awaitSeconds=min(20.0,max(0.0,params["await_seconds"] as? Double ?? Double(params["await_seconds"] as? Int ?? 0)))
            // WeChat first shows a loading glyph in the transcript bubble (OCR read it as "Q"), then the
            // text: a transcript counts only once it has stayed the same for 2 seconds.
            func settledTranscript(within seconds: Double) throws -> String? {
                var last="", since=0.0, waited=0.0
                while waited < seconds {
                    pauseUI(0.5); waited += 0.5
                    let text=(voice(try capture(recipient,accepted:accepted,manage:manage))?["transcript"] as? String ?? "")
                        .trimmingCharacters(in:.whitespacesAndNewlines)
                    if text != last { last=text; since=waited; continue }
                    if !text.isEmpty && waited-since >= 2.0 { return text }
                }
                return nil
            }
            if awaitSeconds > 0, let text=try settledTranscript(within:awaitSeconds+2) {
                return ["transcript":text,"converted_by":"chain"]
            }
            // Re-read the position: an earlier transcript may have moved this voice.
            guard let current=voice(try capture(recipient,accepted:accepted,manage:manage)) else { throw Failure.invalid("voice_snapshot_changed") }
            if let text=current["transcript"] as? String, !text.isEmpty {
                // Already converting or converted: never click again, wait for the settled text.
                if let settled=try settledTranscript(within:20) { return ["transcript":settled,"converted_by":"chain"] }
                throw Failure.invalid("voice_transcript_timeout")
            }
            guard let bx=current["x"] as? Int,let by=current["y"] as? Int,let bw=current["width"] as? Int,let bh=current["height"] as? Int else { throw Failure.invalid("voice_geometry_missing") }
            let window=try readyWindow(manage:manage).window
            try screenGate(window)
            let content=try currentLayout().region("chat_content")
            let image=try normalizedFrame(windowImage(window),window:window).image
            let area=CGRect(x:content.x+Double(bx+bw),y:content.y+Double(by)-4,width:140,height:Double(bh)+8)
            guard let wx=window["x"] as? Double,let wy=window["y"] as? Double else { throw Failure.invalid("voice_transcribe_coordinates") }
            if let button=try voiceTranscribeButton(image,area), area.contains(CGPoint(x:button.midX,y:button.midY)) {
                try act { try botActions.click(CGRect(x:wx+button.midX-2,y:wy+button.midY-2,width:4,height:4)) }
            } else {
                // WeChat shows the inline button only on some voices (several in a row: later ones have
                // none); the bubble's context menu always offers 转文字.
                guard let app=NSWorkspace.shared.frontmostApplication,
                      ["com.tencent.xinWeChat","com.tencent.WeChat"].contains(app.bundleIdentifier ?? "") else { throw Failure.invalid("wechat_not_foreground") }
                let chat=try layoutRegion(try currentLayout(),"chat")
                let bubble=CGRect(x:wx+chat.minX+Double(bx),y:wy+chat.minY+Double(by),width:Double(bw),height:Double(bh))
                try chooseContextMenu(bubble,menu:"transcribe",app:app)
            }
            // Transcription takes a moment; poll read-only until the transcript settles.
            if let text=try settledTranscript(within:20) { return ["transcript":text] }
            throw Failure.invalid("voice_transcript_timeout")
        }
        if operation == "prepare_image" {
            let maxBytes: Int
            if let raw = params["max_bytes"] {
                guard let val = raw as? Int, val > 0 && val <= 200*1024*1024 else { throw Failure.invalid("invalid_max_bytes") }
                maxBytes = val
            } else {
                maxBytes = 50*1024*1024
            }
            let window=try readyWindow(manage:manage).window
            try screenGate(window)
            guard let id=params["media_id"] as? String,let snapshot=params["snapshot_id"] as? String else { throw Failure.invalid("missing_image_identity") }
            // The caller's snapshot can legitimately move between the turn frame and this call (a tall
            // consecutive image scrolls the viewport; device 2026-11-10 23:37). Bubble identity is the
            // media id (the image's own pixel digest), so a fresh frame that still shows this image is
            // enough; only a missing bubble is an error.
            let frame=try capture(recipient,accepted:accepted,manage:manage)
            guard let item=(frame["bubbles"] as? [[String:Any]])?.first(where:{ $0["media_id"] as? String==id && $0["kind"] as? String=="image" })
            else { throw Failure.invalid("image_snapshot_changed") }
            _ = snapshot
            let directory=media.appendingPathComponent(id)
            try FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true,attributes:[.posixPermissions:0o700])
            try checkPrivate(directory,type:.typeDirectory,mode:0o700)
            // WeChat suggests a .jpg name for chat images; the real type is read from the bytes below.
            let saved=directory.appendingPathComponent("original.jpg")
            if !FileManager.default.fileExists(atPath:saved.path) {
                guard !fileAttempts.contains(id) else { throw Failure.invalid("previous_download_outcome_unknown") }
                fileAttempts.insert(id)
                try closingDialogsOnFailure { try saveAttachment(item,window:cachedWindow,destination:saved,checkSize:false,maxBytes:maxBytes) }
                try ensureWechatFrontmost()
                if let app=wechatApplication() { closeDownloadWindows(app) }
            }
            let head=try Data(contentsOf:saved).prefix(8)
            let ext = head.starts(with:[0x89,0x50,0x4E,0x47]) ? "png" : head.starts(with:[0xFF,0xD8,0xFF]) ? "jpg" : ""
            guard !ext.isEmpty else { throw Failure.invalid("unsupported_image_bytes") }
            var final=saved
            if ext=="png" {
                final=directory.appendingPathComponent("original.png")
                if !FileManager.default.fileExists(atPath:final.path) { try FileManager.default.moveItem(at:saved,to:final) }
            }
            try FileManager.default.setAttributes([.posixPermissions:0o600],ofItemAtPath:final.path)
            try checkPrivate(final,type:.typeRegular,mode:0o600)
            let size=(try FileManager.default.attributesOfItem(atPath:final.path)[.size] as? NSNumber)?.intValue ?? 0
            guard size>0 && size<=maxBytes else { throw Failure.invalid("media_too_large") }
            files[id]=final
            payloads.removeValue(forKey:id)  // a cached thumbnail must not be served as the original
            return ["media_id":id,"extension":ext,"size":size,"original_bytes":true]
        }
        if operation == "read_media" {
            let maxBytes: Int
            if let raw = params["max_bytes"] {
                guard let val = raw as? Int, val > 0 && val <= 200*1024*1024 else { throw Failure.invalid("invalid_max_bytes") }
                maxBytes = val
            } else {
                maxBytes = 50*1024*1024
            }
            guard let id=params["media_id"] as? String,id.count==64,id.allSatisfy({ $0.isHexDigit }),
                  let offset=params["offset"] as? Int, offset>=0 else { throw Failure.invalid("invalid_media_request") }
            // The same current snapshot must still belong to the allowlisted contact.
            guard titleAccepted(accepted) else { throw Failure.invalid("media_contact_mismatch") }
            let file=files[id] ?? media.appendingPathComponent(id+".png")
            try checkPrivate(file,type:.typeRegular,mode:0o600)
            if payloads[id]==nil {
                let bytes=try Data(contentsOf:file)
                guard bytes.count<=maxBytes else { throw Failure.invalid("media_too_large") }
                let maxTotal = 2 * maxBytes
                var totalBytes = payloads.values.reduce(0) { $0 + $1.0.count }
                while payloads.count >= 8 || (!payloads.isEmpty && totalBytes + bytes.count > maxTotal) {
                    if let oldest = payloads.keys.first {
                        if let removed = payloads.removeValue(forKey: oldest) {
                            totalBytes -= removed.0.count
                        }
                    } else {
                        break
                    }
                }
                payloads[id]=(bytes,SHA256.hash(data:bytes).map { String(format:"%02x",$0) }.joined())
            }
            let (data,digest)=payloads[id]!
            guard data.count<=maxBytes,offset<=data.count else { throw Failure.invalid("media_too_large_or_offset_invalid") }
            let chunk=data.subdata(in:offset..<min(offset+65536,data.count))
            return ["bytes":chunk.base64EncodedString(),"offset":offset,"size":data.count,"extension":file.pathExtension,"eof":offset+chunk.count==data.count,
                    "sha256":digest]
        }
        throw Failure.invalid("unsupported_operation")
    }
}

/// A failed save must not leave a menu, save panel or "replace?" alert covering the chat.
func closingDialogsOnFailure(_ body: () throws -> Void) throws {
    do { try body() } catch {
        try? key(53);pauseUI(0.2);try? key(53);pauseUI(0.2)
        throw error
    }
}

/// A save sheet that outlives the save attempt blocks every later capture with screen_not_main
/// (device 2026-11-10 23:51: a panel stayed two minutes after the images were saved). Bounded:
/// press Escape a few times, then fail with a name the core can act on instead of staying stuck.
func ensureWechatFrontmost() throws {
    let ids = ["com.tencent.xinWeChat", "com.tencent.WeChat"]
    func wechatFrontmost() -> Bool {
        guard let app = NSWorkspace.shared.frontmostApplication else { return false }
        return ids.contains(app.bundleIdentifier ?? "")
    }
    if wechatFrontmost() { return }
    for _ in 0..<3 {
        try? key(53)
        pauseUI(0.25)
        if wechatFrontmost() { return }
    }
    throw Failure.invalid("save_panel_stuck")
}

func wechatApplication() -> NSRunningApplication? {
    let ids = ["com.tencent.xinWeChat", "com.tencent.WeChat"]
    return NSWorkspace.shared.runningApplications.first { ids.contains($0.bundleIdentifier ?? "") }
}

/// A file download leaves a small WeChat-owned window (about 360x124) that never closes itself and
/// makes every later capture fail with screen_not_main:other_wechat_window (observed 2026-11-06 and
/// again 2026-11-11). Close it by its own close button; the main window is much larger.
func closeDownloadWindows(_ app: NSRunningApplication) {
    let root = AXUIElementCreateApplication(app.processIdentifier)
    let windows = attribute(root, kAXWindowsAttribute as String) as? [AXUIElement] ?? []
    for window in windows {
        guard let size = axValue(window, kAXSizeAttribute as String, .cgSize, CGSize.zero) else { continue }
        guard size.width >= 200, size.width <= 460, size.height >= 80, size.height <= 200 else { continue }
        if let close = axElement(window, kAXCloseButtonAttribute as String) {
            AXUIElementPerformAction(close, kAXPressAction as CFString)
            pauseUI(0.2)
        }
    }
}

func address(_ path: String) throws -> sockaddr_un {
    var value=sockaddr_un(); value.sun_family=sa_family_t(AF_UNIX);value.sun_len=UInt8(MemoryLayout<sockaddr_un>.size)
    let bytes=Array(path.utf8)+[0]
    guard bytes.count<=MemoryLayout.size(ofValue:value.sun_path) else { throw Failure.invalid("socket_path_too_long") }
    withUnsafeMutableBytes(of:&value.sun_path) { $0.copyBytes(from:bytes) }
    return value
}

/// 通讯录初始化期间的独占租约：持有桌面锁直到结束（用户 2026-11-08：先停对话监控、整个过程独占微信，
/// 别的进程不能在两次操作之间插进来）。进程退出时系统自动释放 flock。
var desktopLeaseFD: Int32 = -1

func handleDesktopLease(_ operation: String) throws -> [String:Any] {
    if operation == "contacts_lease_begin" {
        if desktopLeaseFD >= 0 { return ["leased": true] }
        let directory=FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/message-gateway")
        try FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true,attributes:[.posixPermissions:0o700])
        let fd=open(directory.appendingPathComponent("desktop.lock").path,O_CREAT|O_RDWR,0o600)
        guard fd>=0 else { throw Failure.invalid("desktop_lock_unavailable") }
        let end=Date().addingTimeInterval(30)
        while flock(fd,LOCK_EX|LOCK_NB) != 0 {
            guard errno==EWOULDBLOCK && Date()<end else { close(fd); throw Failure.invalid("desktop_busy") }
            Thread.sleep(forTimeInterval:0.05)
        }
        desktopLeaseFD = fd
        return ["leased": true]
    }
    // contacts_lease_end
    if desktopLeaseFD >= 0 {
        flock(desktopLeaseFD, LOCK_UN)
        close(desktopLeaseFD)
        desktopLeaseFD = -1
    }
    return ["leased": false]
}

func withDesktop<T>(wait: Bool = true, _ operation: () throws -> T) throws -> T {
    // 持有独占租约时本进程已拿着桌面锁：不再另开 fd 加锁（同进程不同 fd 的 flock 会互相阻塞）
    if desktopLeaseFD >= 0 { return try operation() }
    let directory=FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/message-gateway")
    try FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true,attributes:[.posixPermissions:0o700])
    let fd=open(directory.appendingPathComponent("desktop.lock").path,O_CREAT|O_RDWR,0o600)
    guard fd>=0 else { throw Failure.invalid("desktop_lock_unavailable") }
    defer { close(fd) }
    let end=Date().addingTimeInterval(15)
    while flock(fd,LOCK_EX|LOCK_NB) != 0 {
        guard wait && errno==EWOULDBLOCK && Date()<end else { throw Failure.invalid("desktop_busy") }
        Thread.sleep(forTimeInterval:0.05)
    }
    defer { flock(fd,LOCK_UN) }
    return try operation()
}

@main
struct BotWorkerMain {
    static func main() {
        var boundSocketPath: String? = nil
        do {
            try checkPrivate(base,type:.typeDirectory,mode:0o700)
            try checkPrivate(base.appendingPathComponent("bot-worker.enabled"),type:.typeRegular,mode:0o600)
            let ownerLock=open(base.appendingPathComponent("bot-worker.lock").path,O_CREAT|O_RDWR,0o600)
            guard ownerLock>=0 else { throw Failure.invalid("worker_lock_failed") }
            defer { close(ownerLock) }
            if flock(ownerLock,LOCK_EX|LOCK_NB) != 0 {
                if errno==EWOULDBLOCK { return }
                throw Failure.invalid("worker_lock_failed")
            }
            warmUpRecognizer()  // Before listening, so the first capture is not a cold model load.
            let path=base.appendingPathComponent("bot-worker.sock").path
            var addr=try address(path)
            if FileManager.default.fileExists(atPath:path) {
                try checkPrivate(URL(fileURLWithPath:path),type:.typeSocket,mode:0o600)
                let probe=socket(AF_UNIX,SOCK_STREAM,0)
                let live=withUnsafePointer(to:&addr) { $0.withMemoryRebound(to:sockaddr.self,capacity:1) { connect(probe,$0,socklen_t(MemoryLayout<sockaddr_un>.size)) } }
                let reason=errno; close(probe)
                if live==0 { return }
                guard reason==ECONNREFUSED || reason==ENOENT else { throw Failure.invalid("existing_socket_unavailable") }
                try FileManager.default.removeItem(atPath:path)
            }
            let fd=socket(AF_UNIX,SOCK_STREAM,0)
            guard fd>=0 else { throw Failure.invalid("socket_failed") }
            defer { close(fd); try? FileManager.default.removeItem(atPath:path) }
            let bound=withUnsafePointer(to:&addr) { $0.withMemoryRebound(to:sockaddr.self,capacity:1) { bind(fd,$0,socklen_t(MemoryLayout<sockaddr_un>.size)) } }
            guard bound==0 else { throw Failure.invalid("socket_bind_failed") }
            boundSocketPath = path
            try FileManager.default.setAttributes([.posixPermissions:0o600],ofItemAtPath:path)
            guard listen(fd,1)==0 else { throw Failure.invalid("socket_listen_failed") }
            let worker=try CaptureWorker()
            // One control connection; inactivity bounds an orphan worker's lifetime.
            var waiting=pollfd(fd:fd,events:Int16(POLLIN),revents:0)
            guard poll(&waiting,1,30000)>0 else { return }
            let client=accept(fd,nil,nil)
            guard client>=0 else { throw Failure.invalid("socket_accept_failed") }
            defer { close(client) }
            var uid:uid_t=0,gid:gid_t=0
            guard getpeereid(client,&uid,&gid)==0,uid==getuid() else { throw Failure.invalid("peer_uid_mismatch") }
            let handle=FileHandle(fileDescriptor:client,closeOnDealloc:false)
            var buffer=Data()
            while true {
                var descriptor=pollfd(fd:client,events:Int16(POLLIN),revents:0)
                guard poll(&descriptor,1,600000)>0 else { return }
                let chunk=handle.availableData
                if chunk.isEmpty { return }
                buffer.append(chunk)
                guard buffer.count<=65536 else { throw Failure.invalid("request_too_large") }
                while let newline=buffer.firstIndex(of:10) {
                    let line=buffer.prefix(upTo:newline);buffer.removeSubrange(...newline)
                    var id:Any=0
                    var response:[String:Any]
                    do {
                        guard let request=try JSONSerialization.jsonObject(with:Data(line)) as? [String:Any] else { throw Failure.invalid("invalid_json") }
                        id=request["id"] ?? 0
                        resetOCRReport()
                        let op=request["operation"] as? String ?? ""
                        let result: [String:Any]
                        if op == "contacts_lease_begin" || op == "contacts_lease_end" {
                            result = try handleDesktopLease(op)
                        } else {
                            result = try withDesktop(wait: op != "watch_changes") { try worker.request(request) }
                        }
                        response=["id":id,"protocol_version":1,"ok":true,"result":result,"ocr":ocrReport]
                    } catch { response=["id":id,"protocol_version":1,"ok":false,"error":String(describing:error),"ocr":ocrReport] }
                    let data: Data
                    do {
                        data = try JSONSerialization.data(withJSONObject:response,options:.sortedKeys)
                    } catch {
                        let fallback: [String: Any] = ["id": id, "protocol_version": 1, "ok": false, "error": "response_encode_failed: \(error)", "ocr": ocrReport]
                        data = try JSONSerialization.data(withJSONObject:fallback,options:.sortedKeys)
                    }
                    var lineData = data; lineData.append(10)
                    handle.write(lineData)
                }
            }
        } catch {
            if let bound = boundSocketPath { try? FileManager.default.removeItem(atPath: bound) }
            fputs("wechat_bot_worker: \(error)\n",stderr); exit(1)
        }
    }
}
