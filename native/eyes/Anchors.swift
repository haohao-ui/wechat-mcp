// Anchors.swift
// Screen anchor verification and recalibration measurements.
import Foundation
import CoreGraphics

public struct AnchorReport: Codable, Equatable {
    public let passed: Bool
    public let failures: [String]
    public let theme: String?
    public let measured: [String: Double]

    public init(passed: Bool, failures: [String], theme: String?, measured: [String: Double]) {
        self.passed = passed
        self.failures = failures
        self.theme = theme
        self.measured = measured
    }
}

/// Helper to extract RGBA pixel buffer from a CGImage.
private final class PixelBuffer {
    let width: Int
    let height: Int
    var data: [UInt8]

    init?(image: CGImage) {
        self.width = image.width
        self.height = image.height
        self.data = [UInt8](repeating: 0, count: width * height * 4)
        let rendered = data.withUnsafeMutableBytes { buf -> Bool in
            guard let ctx = CGContext(
                data: buf.baseAddress,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
            ) else { return false }
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard rendered else { return nil }
    }

    @inline(__always)
    func rgb(x: Int, y: Int) -> (r: Int, g: Int, b: Int) {
        let idx = (y * width + x) * 4
        return (Int(data[idx]), Int(data[idx + 1]), Int(data[idx + 2]))
    }

    @inline(__always)
    func gray(x: Int, y: Int) -> Double {
        let idx = (y * width + x) * 4
        return (Double(data[idx]) * 299.0 + Double(data[idx + 1]) * 587.0 + Double(data[idx + 2]) * 114.0) / 1000.0
    }
}

func isOwnGreen(_ r: Int, _ g: Int, _ b: Int) -> Bool { g > 110 && g > r+45 && g > b+30 }

/// Detects theme by sampling background pixels in chat_content.
public func detectTheme(_ image: CGImage, scale: Int, layout: WechatLayout) -> String? {
    guard let pixels = PixelBuffer(image: image) else { return nil }
    let chatRect = layout.regions["chat_content"] ?? layout.regions["chat"]
    guard let region = chatRect else { return nil }

    let pxStart = max(0, Int(round(region.x * Double(scale))))
    let pxEnd = min(pixels.width, Int(round((region.x + region.w) * Double(scale))))
    let pyStart = max(0, Int(round(region.y * Double(scale))))
    let pyEnd = min(pixels.height, Int(round((region.y + region.h) * Double(scale))))

    // A coarse 101pt grid gave only 30 votes, easily dominated by a
    // multiline outgoing bubble. Sample the whole rectangle at both scales.
    let step = 12 * max(1, scale)
    guard pxEnd - pxStart >= step, pyEnd - pyStart >= step else { return nil }
    let rows = Array(stride(from: pyStart + step/2, to: pyEnd, by: step))
    var samples: [(r: Int, g: Int, b: Int)] = []
    for y in rows {
        for x in stride(from: pxStart + step/2, to: pxEnd, by: step) {
            samples.append(pixels.rgb(x: x, y: y))
        }
    }
    guard !samples.isEmpty else { return nil }

    let green = samples.filter { isOwnGreen($0.r, $0.g, $0.b) }.count
    for (name, theme) in layout.themes {
        func background(_ p: (r:Int,g:Int,b:Int)) -> Bool {
            if let hi = theme.backgroundMax { return max(p.r,p.g,p.b) < hi }
            if let lo = theme.backgroundMin { return min(p.r,p.g,p.b) >= lo }
            return false
        }
        let matches = samples.filter(background).count
        if matches * 2 > samples.count { return name }
        // Exclude known outgoing green only when multiple clean background
        // columns on both sides independently confirm this theme. A clean column
        // is at least 95% background over the visible rows, so avatar lanes,
        // bubbles, photos and the scrollbar do not qualify; the right edge is
        // also inset past the scrollbar strip. Unknown, dimmed and one-sided
        // overlay frames still fail.
        if theme.own == "green", green * 5 >= samples.count,
           matches * 5 >= samples.count,
           matches * 2 > samples.count - green {
            let clean = cleanBackgroundColumns(
                pixels, rows: rows, pxStart: pxStart, pxEnd: pxEnd, scale: scale,
                background: background)
            if clean.left >= 2, clean.right >= 2, clean.total >= 6 {
                return name
            }
        }
    }
    return nil
}

/// Counts narrow vertical columns that are almost entirely theme background.
/// The scan covers the chat content but stays clear of the scrollbar strip at
/// the right edge. Requiring clean columns in both the left and right quarters
/// accepts a long outgoing bubble only while the background remains visible on
/// both sides; a wide one-sided overlay or unknown background cannot satisfy it.
private func cleanBackgroundColumns(
    _ pixels: PixelBuffer,
    rows: [Int],
    pxStart: Int,
    pxEnd: Int,
    scale: Int,
    background: ((r: Int, g: Int, b: Int)) -> Bool
) -> (left: Int, right: Int, total: Int) {
    guard rows.count >= 12 else { return (0, 0, 0) }
    let colStep = 3 * max(1, scale)
    let scanStart = pxStart + scale
    let scanEnd = pxEnd - 12 * scale
    let leftLimit = pxStart + (pxEnd - pxStart) / 4
    let rightLimit = pxStart + (pxEnd - pxStart) * 3 / 4
    var left = 0, right = 0, total = 0
    var x = scanStart
    while x < scanEnd {
        var matched = 0
        for y in rows {
            if background(pixels.rgb(x: x, y: y)) { matched += 1 }
        }
        if matched * 20 >= rows.count * 19 {
            total += 1
            if x < leftLimit { left += 1 }
            if x > rightLimit { right += 1 }
        }
        x += colStep
    }
    return (left, right, total)
}

/// Locates a single horizontal line spanning >= 70% length of the given rect with stable contrast to both sides.
/// Returns the window point y-coordinate, or nil if not found.
public func locateHorizontalLine(_ image: CGImage, scale: Int, in rect: WindowRect) -> Double? {
    guard let pixels = PixelBuffer(image: image) else { return nil }
    let pxStart = max(0, Int(round(rect.x * Double(scale))))
    let pxEnd = min(pixels.width, Int(round((rect.x + rect.w) * Double(scale))))
    let pyStart = max(0, Int(round(rect.y * Double(scale))))
    let pyEnd = min(pixels.height, Int(round((rect.y + rect.h) * Double(scale))))
    let pw = pxEnd - pxStart
    guard pw > 0 && pyEnd > pyStart else { return nil }

    let step = scale
    var bestY: Double? = nil
    var bestScore: Double = 0

    for py in pyStart..<pyEnd {
        if py - step < 0 || py + step >= pixels.height { continue }

        var validCount = 0
        var totalResponse: Double = 0

        for px in pxStart..<pxEnd {
            let c = pixels.gray(x: px, y: py)
            let top = pixels.gray(x: px, y: py - step)
            let bot = pixels.gray(x: px, y: py + step)

            let ridge = abs(2.0 * c - top - bot)
            let edge = abs(top - bot)
            let resp = max(ridge, edge)

            if resp >= 4.0 {
                validCount += 1
                totalResponse += resp
            }
        }

        let ratio = Double(validCount) / Double(pw)
        if ratio >= 0.70 {
            let avgResp = totalResponse / Double(pw)
            let score = ratio * 100.0 + avgResp
            if score > bestScore {
                bestScore = score
                bestY = Double(py) / Double(scale)
            }
        }
    }

    return bestY
}

/// Locates a single vertical line spanning >= 70% length of the given rect with stable contrast to both sides.
/// Returns the window point x-coordinate, or nil if not found.
public func locateVerticalLine(_ image: CGImage, scale: Int, in rect: WindowRect, minRatio: Double = 0.70) -> Double? {
    guard let pixels = PixelBuffer(image: image) else { return nil }
    let pxStart = max(0, Int(round(rect.x * Double(scale))))
    let pxEnd = min(pixels.width, Int(round((rect.x + rect.w) * Double(scale))))
    let pyStart = max(0, Int(round(rect.y * Double(scale))))
    let pyEnd = min(pixels.height, Int(round((rect.y + rect.h) * Double(scale))))
    let ph = pyEnd - pyStart
    guard ph > 0 && pxEnd > pxStart else { return nil }

    let step = scale
    var bestX: Double? = nil
    var bestScore: Double = 0

    for px in pxStart..<pxEnd {
        if px - step < 0 || px + step >= pixels.width { continue }

        var validCount = 0
        var totalResponse: Double = 0

        for py in pyStart..<pyEnd {
            let c = pixels.gray(x: px, y: py)
            let prev = pixels.gray(x: px - step, y: py)
            let next = pixels.gray(x: px + step, y: py)

            // Step gradient at boundary px vs px-step
            let grad = abs(c - prev)
            // Ridge line response
            let ridge = abs(2.0 * c - prev - next)
            let resp = max(grad, ridge)

            if resp >= 4.0 {
                validCount += 1
                totalResponse += resp
            }
        }

        let ratio = Double(validCount) / Double(ph)
        if ratio >= minRatio {
            let avgResp = totalResponse / Double(ph)
            let score = ratio * 100.0 + avgResp
            if score > bestScore {
                bestScore = score
                bestX = Double(px) / Double(scale)
            }
        }
    }

    return bestX
}

/// Checks whether text is present in the region by thresholding non-background pixels.
public func textPresent(_ image: CGImage, scale: Int, in rect: WindowRect) -> Bool {
    guard let pixels = PixelBuffer(image: image) else { return false }
    let pxStart = max(0, Int(round(rect.x * Double(scale))))
    let pxEnd = min(pixels.width, Int(round((rect.x + rect.w) * Double(scale))))
    let pyStart = max(0, Int(round(rect.y * Double(scale))))
    let pyEnd = min(pixels.height, Int(round((rect.y + rect.h) * Double(scale))))
    let total = (pxEnd - pxStart) * (pyEnd - pyStart)
    guard total > 0 else { return false }

    // Count color frequency in 16-level quantized space to find dominant background
    var hist: [Int: Int] = [:]
    for py in pyStart..<pyEnd {
        for px in pxStart..<pxEnd {
            let c = pixels.rgb(x: px, y: py)
            let key = ((c.r >> 3) << 10) | ((c.g >> 3) << 5) | (c.b >> 3)
            hist[key, default: 0] += 1
        }
    }
    guard let dominant = hist.max(by: { $0.value < $1.value }) else { return false }
    let bgR = ((dominant.key >> 10) & 0x1F) << 3
    let bgG = ((dominant.key >> 5) & 0x1F) << 3
    let bgB = (dominant.key & 0x1F) << 3

    var fgCount = 0
    for py in pyStart..<pyEnd {
        for px in pxStart..<pxEnd {
            let c = pixels.rgb(x: px, y: py)
            let dist = abs(c.r - bgR) + abs(c.g - bgG) + abs(c.b - bgB)
            if dist >= 20 {
                fgCount += 1
            }
        }
    }

    let fgRatio = Double(fgCount) / Double(total)
    // Non-background pixel threshold: >= 0.5% indicates text present
    return fgRatio >= 0.005
}

/// Verifies layout anchors against the normalized window frame.
/// `regions` limits the check to anchors on those regions (the theme is always checked): clicking a
/// session-list row needs only the list to match, which it does even with no chat open.
public func verifyAnchors(_ image: CGImage, scale: Int, layout: WechatLayout, tolerance: Double = 3, regions: Set<String>? = nil) -> AnchorReport {
    var failures: [String] = []
    var measured: [String: Double] = [:]

    // 1. Detect theme
    // A contact card or large photo may cover the chat background. For list
    // operations verify the fixed sidebar, never infer a bubble colour from it.
    var detectedTheme = detectTheme(image, scale: scale, layout: layout)
    if detectedTheme == nil, regions == Set(["session_list"]),
       let list = layout.regions["session_list"], let pixels = PixelBuffer(image: image) {
        var dark = 0, light = 0, total = 0
        for y in stride(from: Int(list.y + 5), to: Int(list.y + list.h - 5), by: 7) {
            for dx in [5, Int(list.w)-8, Int(list.w)-16] {
                let x = (Int(list.x)+dx)*scale
                guard x >= 0, x < pixels.width, y*scale >= 0, y*scale < pixels.height else { continue }
                let (r,g,b) = pixels.rgb(x:x,y:y*scale)
                total += 1
                guard max(r,g,b)-min(r,g,b) <= 12 else { continue }
                if let bound = layout.themes["wechat-4-dark"]?.backgroundMax,
                   max(r,g,b) <= bound+16 { dark += 1 }
                if let bound = layout.themes["wechat-4-light"]?.backgroundMin,
                   min(r,g,b) >= bound-16 { light += 1 }
            }
        }
        if total >= 60 && dark*4 >= total*3 { detectedTheme = "wechat-4-dark" }
        if total >= 60 && light*4 >= total*3 { detectedTheme = "wechat-4-light" }
    }
    if detectedTheme == nil {
        failures.append("theme")
    }

    // 2. Check each anchor
    for anchor in layout.anchors where regions?.contains(anchor.region) ?? true {
        guard let region = layout.regions[anchor.region] else {
            failures.append(anchor.name)
            continue
        }

        switch anchor.kind {
        case "horizontal_line":
            let expectedY: Double
            if anchor.edge == "top" {
                expectedY = region.y
            } else {
                expectedY = region.y + region.h
            }
            // Band of +/- 12 points around the expected edge
            let band = WindowRect(x: region.x, y: expectedY - 12, w: region.w, h: 24)
            if let lineY = locateHorizontalLine(image, scale: scale, in: band) {
                measured[anchor.name] = lineY
                if abs(lineY - expectedY) > tolerance {
                    failures.append(anchor.name)
                }
            } else {
                failures.append(anchor.name)
            }

        case "vertical_line":
            let expectedX: Double
            if anchor.edge == "left" {
                expectedX = region.x
            } else {
                expectedX = region.x + region.w
            }
            // Band of +/- 12 points around the expected edge
            let band = WindowRect(x: expectedX - 12, y: region.y, w: 24, h: region.h)
            if let lineX = locateVerticalLine(image, scale: scale, in: band) {
                measured[anchor.name] = lineX
                if abs(lineX - expectedX) > tolerance {
                    failures.append(anchor.name)
                }
            } else {
                failures.append(anchor.name)
            }

        case "text_present":
            if !textPresent(image, scale: scale, in: region) {
                failures.append(anchor.name)
            }

        default:
            failures.append(anchor.name)
        }
    }

    let passed = failures.isEmpty
    return AnchorReport(passed: passed, failures: failures, theme: detectedTheme, measured: measured)
}

/// Where each line anchor really is, searched widely (re-measuring after a WeChat update, when the map
/// may be far off): horizontal edges from 30% into the region down to 40 points above the window
/// bottom (top edges: window top to 70% into the region); vertical edges from 30% to 180% of the
/// region width (left edges: mirrored). Text anchors have no position and are left out.
public func measureAnchors(_ image: CGImage, scale: Int, layout: WechatLayout) -> [String: Double] {
    let windowW = layout.window.width, windowH = layout.window.height
    var measured: [String: Double] = [:]
    for anchor in layout.anchors {
        guard let region = layout.regions[anchor.region] else { continue }
        switch anchor.kind {
        case "horizontal_line":
            let top = anchor.edge == "top" ? 0 : region.y + region.h * 0.3
            let bottom = anchor.edge == "top" ? region.y + region.h * 0.7 : windowH - 40
            guard bottom > top else { continue }
            if let y = firstFullHorizontalLine(image, scale: scale, in: WindowRect(x: region.x, y: top, w: region.w, h: bottom - top)) {
                measured[anchor.name] = y
            }
        case "vertical_line":
            let left = anchor.edge == "left" ? max(0, region.x - region.w * 0.8) : region.x + region.w * 0.3
            let right = anchor.edge == "left" ? region.x + region.w * 0.7 : min(windowW - 40, region.x + region.w * 1.8)
            guard right > left else { continue }
            if let x = locateVerticalLine(image, scale: scale, in: WindowRect(x: left, y: region.y, w: right - left, h: region.h), minRatio: fullLineRatio) {
                measured[anchor.name] = x
            }
        default:
            continue
        }
    }
    return measured
}

/// A layout boundary spans the whole region (fixtures: 0.96-0.97 of the chat width); bubble, image and
/// toolbar edges stay below 0.8, except lines inside the input box, which lie below the divider.
let fullLineRatio = 0.9

/// The topmost row in `rect` whose step or ridge response covers `fullLineRatio` of the width.
func firstFullHorizontalLine(_ image: CGImage, scale: Int, in rect: WindowRect) -> Double? {
    guard let pixels = PixelBuffer(image: image) else { return nil }
    let pxStart = max(0, Int(round(rect.x * Double(scale))))
    let pxEnd = min(pixels.width, Int(round((rect.x + rect.w) * Double(scale))))
    let pyStart = max(scale, Int(round(rect.y * Double(scale))))
    let pyEnd = min(pixels.height - scale, Int(round((rect.y + rect.h) * Double(scale))))
    let width = pxEnd - pxStart
    guard width > 0 && pyEnd > pyStart else { return nil }
    var runStart: Int? = nil, runEnd: Int? = nil
    for py in pyStart..<pyEnd {
        var covered = 0
        for px in pxStart..<pxEnd {
            let c = pixels.gray(x: px, y: py)
            let top = pixels.gray(x: px, y: py - scale)
            let bottom = pixels.gray(x: px, y: py + scale)
            if max(abs(2.0 * c - top - bottom), abs(top - bottom)) >= 4.0 { covered += 1 }
        }
        if Double(covered) / Double(width) >= fullLineRatio {
            if runStart == nil { runStart = py }
            runEnd = py
        } else if let start = runStart, let end = runEnd {
            // The line and its two edges form a short run of rows (fixtures: 495-498); use its middle.
            return (Double(start + end) / 2 / Double(scale)).rounded(.down)
        }
    }
    if let start = runStart, let end = runEnd { return (Double(start + end) / 2 / Double(scale)).rounded(.down) }
    return nil
}
