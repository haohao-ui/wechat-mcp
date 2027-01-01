// Read-only session-list probe: lets the bot switch chats only when an allowlisted row changes.
import AppKit
import ApplicationServices
import Foundation
import CoreGraphics
import CryptoKit

/// Trims whitespace and zero-width characters only; same rule as Python `clean_title`.
func cleanTitle(_ raw: String) -> String {
    let invisible: Set<Unicode.Scalar> = Set((0x200B...0x200F).compactMap(Unicode.Scalar.init) + [Unicode.Scalar(0x2060)!, Unicode.Scalar(0xFEFF)!])
    let kept = String(String.UnicodeScalarView(raw.unicodeScalars.filter { !invisible.contains($0) }))
    return kept.trimmingCharacters(in:.whitespacesAndNewlines)
}

/// Set per worker request: the open conversation is an allowlisted group.
var groupTitles = false

/// A group title reads "示例群 (3)"; the member count is not part of the name. Private titles are exact.
func titleMatches(_ raw: String, _ accepted: Set<String>) -> Bool {
    let title = cleanTitle(raw)
    if accepted.contains(title) { return true }
    guard groupTitles, let range = title.range(of:#"\s*[(（]\d+[)）]$"#, options:.regularExpression) else { return false }
    return accepted.contains(String(title[..<range.lowerBound]))
}

func isBadgeRed(_ r: Int, _ g: Int, _ b: Int) -> Bool { r >= 200 && g <= 90 && b <= 90 }

/// OCR punctuation flips with the row's selection highlight (〕/]/】, ，/,, …/.); compare letters and digits only.
func stablePreview(_ text: String) -> String {
    String(text.unicodeScalars.filter { CharacterSet.letters.contains($0) || CharacterSet.decimalDigits.contains($0) }
        .map(Character.init))
}

struct SessionRow { var name: String; var x: Double; var y: Double; var time = ""; var preview: [String] = [] }

/// Groups OCR lines into rows: a left-aligned line starts a row; nearby lines are its time/preview.
func groupSessionRows(_ texts: [Text], width: Double) -> [SessionRow] {
    var rows: [SessionRow] = []
    for text in texts.sorted(by:{ $0.y < $1.y }) {
        let body = text.body.trimmingCharacters(in:.whitespaces)
        if body.isEmpty { continue }
        if let index = rows.indices.last, text.y - rows[index].y < 34 {
            if text.x > width*0.75 && abs(text.y - rows[index].y) < 10 && rows[index].time.isEmpty {
                rows[index].time = body
            } else {
                rows[index].preview.append(body)
            }
        } else if text.x <= width*0.75 {
            rows.append(SessionRow(name:body, x:text.x, y:text.y))
        }
    }
    return rows
}

final class SessionProbe {
    var cachedHash = ""
    var cachedRows: [SessionRow] = []

    func probe(_ full: CGImage, names: [String], debug: Bool = false) throws -> [String:Any] {
        let layout = try currentLayout()
        let sessionListRect = try layoutRegion(layout, "session_list")
        guard full.width == Int(layout.window.width), full.height == Int(layout.window.height), let list = full.cropping(to:sessionListRect) else {
            throw Failure.invalid("unsupported_image_geometry")
        }
        let width = list.width, height = list.height
        let pixels = try canonicalBytes(list)
        let hash = SHA256.hash(data:pixels).map { String(format:"%02x",$0) }.joined()
        let reused = hash == cachedHash
        if !reused {
            cachedRows = groupSessionRows(try recognize(list), width:Double(width))
            cachedHash = hash
        }
        func redPixels(top: Int, bottom: Int) -> Int {
            var count = 0
            // Avatar column only: the unread badge sits on the avatar's top-right corner.
            for y in max(0,top)..<min(height,bottom) {
                for x in 0..<min(width,80) {
                    let i = (y*width+x)*4
                    if isBadgeRed(Int(pixels[i]),Int(pixels[i+1]),Int(pixels[i+2])) { count += 1 }
                }
            }
            return count
        }
        let wanted = Set(names.map(cleanTitle))
        var found: [[String:Any]] = []
        for row in cachedRows where wanted.contains(cleanTitle(row.name)) {
            let summary = ([row.time]+row.preview).joined(separator:"\n")
            let digest = SHA256.hash(data:Data(stablePreview(summary).utf8)).map { String(format:"%02x",$0) }.joined()
            // preview_key (letters/digits of the preview only) lets the bot tell a one-letter OCR misread
            // from a new message; the time is returned apart and compared exactly.
            var item: [String:Any] = ["name":row.name, "y":Int(row.y), "preview_digest":digest,
                          "preview_key":stablePreview(row.preview.joined(separator:"\n")), "preview_time":row.time,
                          "red_pixels":redPixels(top:Int(row.y)-30, bottom:Int(row.y)+30)]
            if debug { item["debug_summary"] = summary }
            found.append(item)
        }
        // Only allowlisted rows leave the worker; other contacts' names/previews stay local.
        return ["profile":"wechat-4", "rows":found, "row_count":cachedRows.count,
                "list_digest":hash, "ocr_cached":reused]
    }
}

func titleNames(_ full: CGImage) throws -> [String] {
    let layout = try currentLayout()
    let titleRect = try layoutRegion(layout, "title")
    guard full.width == Int(layout.window.width), full.height == Int(layout.window.height),
          let title = full.cropping(to:titleRect) else {
        throw Failure.invalid("unsupported_image_geometry")
    }
    return try recognize(title).filter { $0.x >= 50 && $0.x < 220 }.map(\.body)
}

// A fresh list may reorder while the pointer moves. Never reuse a row by index.
func verifiedRow(_ rows: [SessionRow], accepted: Set<String>, original: SessionRow) -> Bool {
    let matches = rows.filter { accepted.contains(cleanTitle($0.name)) }
    guard matches.count == 1, let row = matches.first else { return false }
    return cleanTitle(row.name) == cleanTitle(original.name)
        && abs(row.x-original.x) <= 3 && abs(row.y-original.y) <= 3
}

/// Whole-row hit band: covers the avatar/name area of one session row, not a few points
/// around the OCR text. A press anywhere in the band selects the same row, so OCR jitter
/// of the name cannot move the target out from under the pointer.
func rowHitBox(_ row: SessionRow, in list: CGRect, rowHeight: Double = 64) throws -> CGRect {
    // The OCR name must still sit in the name column (not the avatar or the time on the right).
    guard row.x >= list.width * 0.18, row.x <= list.width * 0.75,
          list.width >= 160, list.height >= 48 else {
        throw Failure.invalid("session_row_out_of_bounds")
    }
    let centerY = list.minY + row.y
    let wanted = max(44.0, min(rowHeight - 4.0, 60.0))
    var minY = centerY - wanted / 2
    var maxY = centerY + wanted / 2
    minY = max(minY, list.minY + 2)
    maxY = min(maxY, list.maxY - 2)
    if maxY - minY < 40 {
        if minY > list.minY + 2 {
            minY = max(list.minY + 2, maxY - 40)
        } else {
            maxY = min(list.maxY - 2, minY + 40)
        }
    }
    let minX = list.minX + 4
    let maxX = list.maxX - 10
    guard maxX - minX >= 100, maxY - minY >= 36 else {
        throw Failure.invalid("session_row_out_of_bounds")
    }
    return CGRect(x: minX, y: minY, width: maxX - minX, height: maxY - minY)
}

private extension Failure {
    var code: String {
        switch self {
        case .invalid(let value): return value
        }
    }
}

/// A window snapshot used while opening a session row. Every capture is converted to one of
/// these so retries and scans always use the freshly observed window geometry.
struct SessionWindow {
    let id: UInt32
    let pid: Int32
    let frame: CGRect
}

typealias SessionSafetyCheck = (CGPoint) throws -> Void

/// Injectable side effects for [openSessionRow]. Production passes the AppKit/CGEvent
/// implementations; offline tests pass deterministic fakes (no desktop access).
struct SessionOpenIO {
    var trusted: () -> Bool = { AXIsProcessTrusted() }
    var capture: () throws -> ([String:Any], CGImage)
    var titleNames: (CGImage) throws -> [String] = { try sessionTitleNames($0) }
    var readRows: (CGImage, [String]) throws -> [SessionRow]
    var sessionListRect: () throws -> CGRect = { try layoutRegion(try currentLayout(), "session_list") }
    var rowHeight: () -> Double = { (try? currentLayout().sessionRow.height) ?? 64 }
    var scrollLinesPerTick: () -> Int32 = { Int32((try? currentLayout().scroll.linesPerTick) ?? 10) }
    var topWindowAt: (CGPoint) -> [String:Any]? = { topWindowInfo(at: $0) }
    var windowFrame: (UInt32) -> CGRect? = { windowFrameFor(id: $0) }
    var frontmostPID: () -> Int32? = { NSWorkspace.shared.frontmostApplication?.processIdentifier }
    var activate: (Int32) -> Void = { pid in
        if let app = NSRunningApplication(processIdentifier: pid) { app.activate(options: [.activateIgnoringOtherApps]) }
    }
    var click: (CGRect, CGRect, SessionSafetyCheck) throws -> CGPoint = defaultSessionClick
    var scroll: (CGRect, Int32, Int) throws -> Void = defaultSessionScroll
    var sleep: (Double) -> Void = { pauseUI($0) }
    var now: () -> Double = { ProcessInfo.processInfo.systemUptime }
}

private func sessionTitleNames(_ full: CGImage) throws -> [String] { try titleNames(full) }

private func topWindowInfo(at point: CGPoint) -> [String:Any]? {
    let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements],kCGNullWindowID) as? [[String:Any]] ?? []
    return rows.first { entry in
        guard entry[kCGWindowLayer as String] as? Int == 0,
              let bounds = entry[kCGWindowBounds as String] as? [String:Any],
              let rect = CGRect(dictionaryRepresentation:bounds as CFDictionary) else { return false }
        return rect.contains(point)
    }
}

private func windowFrameFor(id: UInt32) -> CGRect? {
    let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly,.excludeDesktopElements],kCGNullWindowID) as? [[String:Any]] ?? []
    guard let entry = rows.first(where: { $0[kCGWindowNumber as String] as? UInt32 == id }),
          let bounds = entry[kCGWindowBounds as String] as? [String:Any],
          let rect = CGRect(dictionaryRepresentation:bounds as CFDictionary) else { return nil }
    return rect
}

private func defaultSessionClick(_ rect: CGRect, _ container: CGRect, _ safety: SessionSafetyCheck) throws -> CGPoint {
    var point = CGPoint.zero
    try act { point = try botActions.click(rect, within: container, beforePress: safety) }
    return point
}

private func defaultSessionScroll(_ rect: CGRect, _ lines: Int32, _ ticks: Int) throws {
    try act { try botActions.scroll(in: rect, lines: lines, ticks: ticks) }
}

private func int32Value(_ value: Any?) -> Int32? {
    if let number = value as? NSNumber { return number.int32Value }
    if let value = value as? Int { return Int32(value) }
    if let value = value as? Int32 { return value }
    return nil
}

private func uint32Value(_ value: Any?) -> UInt32? {
    if let number = value as? NSNumber { return number.uint32Value }
    if let value = value as? UInt32 { return value }
    if let value = value as? Int { return UInt32(value) }
    return nil
}

private func parseSessionWindow(_ raw: [String:Any]) throws -> SessionWindow {
    guard let id = uint32Value(raw["window_id"]),
          let pid = int32Value(raw["pid"]),
          let x = raw["x"] as? Double, let y = raw["y"] as? Double,
          let width = raw["width"] as? Double, let height = raw["height"] as? Double,
          width > 0, height > 0 else {
        throw Failure.invalid("target_not_reached")
    }
    return SessionWindow(id: id, pid: pid, frame: CGRect(x: x, y: y, width: width, height: height))
}

private func windowMatches(_ entry: [String:Any], _ window: SessionWindow) -> Bool {
    guard uint32Value(entry[kCGWindowNumber as String] ?? entry["window_id"]) == window.id else { return false }
    if let pid = int32Value(entry[kCGWindowOwnerPID as String] ?? entry["pid"]) {
        return pid == window.pid
    }
    return true
}

private func sessionRowsDigest(_ rows: [SessionRow]) -> String {
    rows.map { "\(cleanTitle($0.name))@\(Int($0.y.rounded()))" }.joined(separator: "|")
}

private func sessionRowRetryable(_ code: String) -> Bool {
    code == "wechat_row_not_topmost"
        || code == "session_row_not_unique_or_missing"
        || code == "title_not_verified_after_click"
        || code == "target_not_reached"
        || code == "screen_not_main"
        || code.hasPrefix("screen_not_main:")
}

private func transientTitleCaptureError(_ code: String) -> Bool {
    code == "wechat_row_not_topmost"
        || code == "target_not_reached"
        || code == "screen_not_main"
        || code.hasPrefix("screen_not_main:")
        || code == "window_capture_failed"
        || code == "wechat_not_visible"
        || code == "vision_timeout"
        || code == "desktop_busy"
}

/// Opens an allowlisted chat by clicking its session-list row, then verifies the exact title.
/// Any doubt throws a specific error code and the coordinator waits/retries; the caller falls
/// back to the slower exact-name MCP navigation only for a confirmed [session_row_absent].
func openSessionRow(_ targets: [String], probe: SessionProbe, capture: @escaping () throws -> ([String:Any], CGImage)) throws -> [String:Any] {
    let io = SessionOpenIO(
        capture: capture,
        titleNames: { try titleNames($0) },
        readRows: { image, names in
            _ = try probe.probe(image, names: names)
            return probe.cachedRows
        },
        sessionListRect: { try layoutRegion(try currentLayout(), "session_list") },
        rowHeight: { (try? currentLayout().sessionRow.height) ?? 64 },
        scrollLinesPerTick: { Int32((try? currentLayout().scroll.linesPerTick) ?? 10) },
        topWindowAt: { topWindowInfo(at: $0) },
        windowFrame: { windowFrameFor(id: $0) },
        frontmostPID: { NSWorkspace.shared.frontmostApplication?.processIdentifier },
        activate: { pid in
            if let app = NSRunningApplication(processIdentifier: pid) { app.activate(options: [.activateIgnoringOtherApps]) }
        },
        click: { rect, container, safety in try defaultSessionClick(rect, container, safety) },
        scroll: { rect, lines, ticks in try defaultSessionScroll(rect, lines, ticks) },
        sleep: { pauseUI($0) },
        now: { ProcessInfo.processInfo.systemUptime }
    )
    return try openSessionRow(targets, io: io)
}

private let sessionOpenMaxAttempts = 3
private let sessionOpenBackoffStep = 0.2
private let sessionTitleVerifySeconds = 4.0
private let sessionMaxUpScrollSteps = 10
private let sessionMaxDownScrollSteps = 12
private let sessionScrollSettleSeconds = 0.2
private let sessionScrollTicks = 5

/// Testable core of [openSessionRow]. Up to three attempts with a short backoff for safety
/// failures, row-uniqueness jitter and an unverified title. Each attempt re-captures the
/// screen and recomputes the window and row geometry; old coordinates are never reused.
func openSessionRow(_ targets: [String], io: SessionOpenIO) throws -> [String:Any] {
    let accepted = Set(targets.map(cleanTitle))
    func isTarget(_ titles: [String]) -> Bool { titles.count == 1 && titleMatches(titles[0], accepted) }
    let began = io.now()
    guard io.trusted() else { throw Failure.invalid("post_event_not_allowed") }
    var lastError: Failure?
    for attempt in 0..<sessionOpenMaxAttempts {
        if attempt > 0 { io.sleep(sessionOpenBackoffStep * Double(attempt)) }
        do {
            return try openSessionAttempt(targets, accepted: accepted, isTarget: isTarget, io: io, began: began)
        } catch let failure as Failure {
            guard sessionRowRetryable(failure.code) else { throw failure }
            lastError = failure
        }
    }
    throw lastError ?? Failure.invalid("target_not_reached")
}

private struct LocatedSessionRow {
    let row: SessionRow
    let window: SessionWindow
    let list: CGRect
}

private func listRect(for window: SessionWindow, io: SessionOpenIO) throws -> CGRect {
    try io.sessionListRect().offsetBy(dx: window.frame.minX, dy: window.frame.minY)
}

private func openSessionAttempt(_ targets: [String], accepted: Set<String>,
                                isTarget: ([String]) -> Bool, io: SessionOpenIO, began: Double) throws -> [String:Any] {
    let (firstRaw, firstImage) = try io.capture()
    let firstWindow = try parseSessionWindow(firstRaw)
    if isTarget(try io.titleNames(firstImage)) {
        return ["opened":true, "clicked":false, "seconds": io.now() - began]
    }
    let located = try locateSessionRow(targets, accepted: accepted, window: firstWindow, image: firstImage, io: io)
    let target = try rowHitBox(located.row, in: located.list, rowHeight: io.rowHeight())
    let point = CGPoint(x: target.midX, y: target.midY)
    try verifyCurrentWindow(located.window, io: io)
    try activateAndConfirmTopmost(window: located.window, at: point, io: io)
    _ = try clickRow(target: target, list: located.list, window: located.window, io: io)
    if try awaitTargetTitle(isTarget, window: located.window, io: io) {
        return ["opened":true, "clicked":true, "seconds": io.now() - began]
    }
    // The press landed inside the target row but the chat did not switch (the list may
    // have reordered while the pointer moved). Re-measure the fresh screen and, only when
    // the row is still uniquely present, allow one supplementary press.
    let relocated: LocatedSessionRow
    do {
        relocated = try locateSessionRow(targets, accepted: accepted, io: io)
    } catch let failure as Failure {
        if failure.code == "session_row_absent" {
            throw Failure.invalid("title_not_verified_after_click")
        }
        throw failure
    }
    let target2 = try rowHitBox(relocated.row, in: relocated.list, rowHeight: io.rowHeight())
    let point2 = CGPoint(x: target2.midX, y: target2.midY)
    try verifyCurrentWindow(relocated.window, io: io)
    try activateAndConfirmTopmost(window: relocated.window, at: point2, io: io)
    _ = try clickRow(target: target2, list: relocated.list, window: relocated.window, io: io)
    if try awaitTargetTitle(isTarget, window: relocated.window, io: io) {
        return ["opened":true, "clicked":true, "seconds": io.now() - began]
    }
    throw Failure.invalid("title_not_verified_after_click")
}

private func verifyCurrentWindow(_ window: SessionWindow, io: SessionOpenIO) throws {
    guard let frame = io.windowFrame(window.id),
          abs(frame.minX - window.frame.minX) <= 1, abs(frame.minY - window.frame.minY) <= 1,
          abs(frame.width - window.frame.width) <= 1, abs(frame.height - window.frame.height) <= 1 else {
        throw Failure.invalid("target_not_reached")
    }
}

private func activateAndConfirmTopmost(window: SessionWindow, at point: CGPoint, io: SessionOpenIO) throws {
    for attempt in 0..<3 {
        if io.frontmostPID() == window.pid,
           let top = io.topWindowAt(point), windowMatches(top, window) {
            return
        }
        if attempt == 0 { io.activate(window.pid) }
        io.sleep(0.1)
    }
    if io.frontmostPID() == window.pid,
       let top = io.topWindowAt(point), windowMatches(top, window) {
        return
    }
    throw Failure.invalid("wechat_row_not_topmost")
}

private func clickRow(target: CGRect, list: CGRect, window: SessionWindow, io: SessionOpenIO) throws -> CGPoint {
    var landing = CGPoint.zero
    do {
        landing = try io.click(target, list) { point in
            // Safety only: no OCR/capture here. Never press when another window/app is in front.
            guard list.contains(point) else { throw Failure.invalid("target_not_reached") }
            guard io.frontmostPID() == window.pid else { throw Failure.invalid("wechat_row_not_topmost") }
            guard let top = io.topWindowAt(point), windowMatches(top, window) else {
                throw Failure.invalid("wechat_row_not_topmost")
            }
            guard let frame = io.windowFrame(window.id),
                  abs(frame.minX - window.frame.minX) <= 1, abs(frame.minY - window.frame.minY) <= 1,
                  abs(frame.width - window.frame.width) <= 1, abs(frame.height - window.frame.height) <= 1 else {
                throw Failure.invalid("target_not_reached")
            }
        }
    } catch let failure as Failure {
        throw failure
    } catch let error as ActionError {
        throw Failure.invalid(error.description)
    }
    guard target.contains(landing) else { throw Failure.invalid("target_not_reached") }
    return landing
}

private func awaitTargetTitle(_ isTarget: ([String]) -> Bool, window: SessionWindow, io: SessionOpenIO) throws -> Bool {
    let deadline = io.now() + sessionTitleVerifySeconds
    while io.now() < deadline {
        io.sleep(0.15)
        do {
            let (raw, after) = try io.capture()
            let current = try parseSessionWindow(raw)
            guard current.id == window.id else { throw Failure.invalid("target_not_reached") }
            if isTarget(try io.titleNames(after)) { return true }
        } catch let failure as Failure where transientTitleCaptureError(failure.code) {
            continue
        }
    }
    return false
}

/// Finds the unique matching row on a fresh capture. When the row is not on the current
/// screen, scrolls upward a bounded number of steps to the top, then scans downward one
/// screen at a time. Only a complete bounded scan that still finds nothing reports
/// [session_row_absent].
private func locateSessionRow(_ targets: [String], accepted: Set<String>,
                              window: SessionWindow? = nil, image: CGImage? = nil,
                              io: SessionOpenIO) throws -> LocatedSessionRow {
    var currentWindow: SessionWindow
    var currentImage: CGImage
    if let window = window, let image = image {
        currentWindow = window
        currentImage = image
    } else {
        let (raw, shot) = try io.capture()
        currentWindow = try parseSessionWindow(raw)
        currentImage = shot
    }
    var list = try listRect(for: currentWindow, io: io)
    var rows = try io.readRows(currentImage, targets)
    func matching(_ rows: [SessionRow]) -> [SessionRow] {
        rows.filter { accepted.contains(cleanTitle($0.name)) }
    }
    func freshProbe() throws {
        let (raw, shot) = try io.capture()
        let next = try parseSessionWindow(raw)
        guard next.id == currentWindow.id else { throw Failure.invalid("target_not_reached") }
        currentWindow = next
        currentImage = shot
        list = try listRect(for: next, io: io)
        rows = try io.readRows(shot, targets)
    }
    var matches = matching(rows)
    if matches.count > 1 { throw Failure.invalid("session_row_not_unique_or_missing") }
    if matches.isEmpty {
        // Bounded scroll back to the top first (the list may have been left at the bottom).
        var digest = sessionRowsDigest(rows)
        for _ in 0..<sessionMaxUpScrollSteps {
            try prepareForScroll(window: currentWindow, list: list, io: io)
            try io.scroll(list, io.scrollLinesPerTick(), sessionScrollTicks)
            io.sleep(sessionScrollSettleSeconds)
            try freshProbe()
            let next = sessionRowsDigest(rows)
            if next == digest { break }
            digest = next
        }
        // Then scan downward screen by screen until the row appears or the bottom is reached.
        matches = matching(rows)
        if matches.count > 1 { throw Failure.invalid("session_row_not_unique_or_missing") }
        var before = sessionRowsDigest(rows)
        var step = 0
        while matches.isEmpty && step < sessionMaxDownScrollSteps {
            step += 1
            try prepareForScroll(window: currentWindow, list: list, io: io)
            try io.scroll(list, -io.scrollLinesPerTick(), sessionScrollTicks)
            io.sleep(sessionScrollSettleSeconds)
            try freshProbe()
            matches = matching(rows)
            if matches.count > 1 { throw Failure.invalid("session_row_not_unique_or_missing") }
            let after = sessionRowsDigest(rows)
            if after == before { break }
            before = after
        }
        if matches.isEmpty { throw Failure.invalid("session_row_absent") }
    }
    guard matches.count == 1, let row = matches.first else {
        throw Failure.invalid("session_row_not_unique_or_missing")
    }
    return LocatedSessionRow(row: row, window: currentWindow, list: list)
}

private func prepareForScroll(window: SessionWindow, list: CGRect, io: SessionOpenIO) throws {
    let center = CGPoint(x: list.midX, y: list.midY)
    try verifyCurrentWindow(window, io: io)
    try activateAndConfirmTopmost(window: window, at: center, io: io)
}
