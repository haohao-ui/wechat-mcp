// Build with the worker sources and omit BotWorkerMain. No desktop access.
import Foundation
import CoreGraphics

func dummySessionImage() -> CGImage {
    let context = CGContext(data:nil, width:1, height:1, bitsPerComponent:8, bytesPerRow:0,
                            space:CGColorSpaceCreateDeviceRGB(),
                            bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue)!
    return context.makeImage()!
}

/// Deterministic fake desktop for openSessionRow: no WindowServer, CGEvent or OCR access.
final class FakeSessionEnv {
    var clock = 0.0
    var windowId: UInt32 = 101
    var pid: Int32 = 500
    var frame = CGRect(x:100, y:50, width:880, height:640)
    var frontmost: Int32? = 500
    var topWindowOverride: ((CGPoint) -> [String:Any]?)? = nil
    var activationFailuresRemaining = 0
    var title = "别的会话"
    var rows: [SessionRow] = []
    var pages: [[SessionRow]]? = nil
    var page = 0
    var pendingTitle: String? = nil
    var pendingTitleAt: Double = 0
    var pressCount = 0
    var activates = 0
    var captures = 0
    var titleReads = 0
    var rowReads = 0
    var scrollCalls: [(lines: Int32, ticks: Int)] = []
    var clickCalls: [(rect: CGRect, point: CGPoint)] = []
    var beforeSafety: ((FakeSessionEnv, CGPoint) -> Void)? = nil
    var afterPress: ((FakeSessionEnv, CGPoint) -> Void)? = nil
    var onCapture: ((FakeSessionEnv) -> Void)? = nil

    var windowRaw: [String:Any] {
        ["window_id": windowId, "pid": pid,
         "x": Double(frame.minX), "y": Double(frame.minY),
         "width": Double(frame.width), "height": Double(frame.height)]
    }
    var currentRows: [SessionRow] {
        if let pages = pages { return pages[max(0, min(page, pages.count - 1))] }
        return rows
    }
    var listRect: CGRect {
        CGRect(x: frame.minX + 60, y: frame.minY + 60, width: 240, height: 580)
    }

    func makeIO() -> SessionOpenIO {
        SessionOpenIO(
            trusted: { true },
            capture: { [unowned self] in
                self.captures += 1
                if let pending = self.pendingTitle, self.clock >= self.pendingTitleAt {
                    self.title = pending
                    self.pendingTitle = nil
                }
                self.onCapture?(self)
                return (self.windowRaw, dummySessionImage())
            },
            titleNames: { [unowned self] _ in
                self.titleReads += 1
                return [self.title]
            },
            readRows: { [unowned self] _, _ in
                self.rowReads += 1
                return self.currentRows
            },
            sessionListRect: { CGRect(x:60, y:60, width:240, height:580) },
            rowHeight: { 64 },
            scrollLinesPerTick: { 10 },
            topWindowAt: { [unowned self] point in
                if let override = self.topWindowOverride { return override(point) }
                guard self.frame.contains(point) else { return nil }
                return ["window_id": self.windowId, "pid": self.pid]
            },
            windowFrame: { [unowned self] id in id == self.windowId ? self.frame : nil },
            frontmostPID: { [unowned self] in self.frontmost },
            activate: { [unowned self] pid in
                self.activates += 1
                if self.activationFailuresRemaining > 0 {
                    self.activationFailuresRemaining -= 1
                    return
                }
                self.frontmost = pid
            },
            click: { [unowned self] rect, container, safety in
                let point = CGPoint(x: rect.midX, y: rect.midY)
                self.clickCalls.append((rect, point))
                let readsAtStart = self.rowReads
                self.beforeSafety?(self, point)
                try safety(point)
                // The pre-press safety gate must not OCR/re-read the row list.
                precondition(self.rowReads == readsAtStart, "beforePress must not perform OCR")
                guard container.contains(point) else { throw Failure.invalid("target_not_reached") }
                self.pressCount += 1
                self.afterPress?(self, point)
                return point
            },
            scroll: { [unowned self] _, lines, ticks in
                self.scrollCalls.append((lines, ticks))
                if let pages = self.pages {
                    if lines > 0 { self.page = max(0, self.page - 1) }
                    else { self.page = min(pages.count - 1, self.page + 1) }
                }
            },
            sleep: { [unowned self] seconds in self.clock += max(seconds, 0) },
            now: { [unowned self] in self.clock }
        )
    }
}

func failureCode(_ body: () throws -> Void) -> String? {
    do { try body(); return nil } catch let failure as Failure {
        if case .invalid(let code) = failure { return code }
        return "failure"
    } catch { return String(describing: error) }
}

@main
struct SessionPrecisionChecks {
    static func targetRows(_ name: String = "测试甲") -> [SessionRow] {
        [SessionRow(name: name, x:77, y:100), SessionRow(name:"测试乙", x:77, y:180)]
    }

    static func main() throws {
        // --- verifiedRow: OCR identity and ordering ---
        let original = SessionRow(name:"测试甲", x:77, y:14)
        let other = SessionRow(name:"测试乙", x:77, y:79)
        let accepted: Set<String> = ["测试甲"]
        func matches(_ rows: [SessionRow]) -> Bool {
            verifiedRow(rows, accepted:accepted, original:original)
        }
        precondition(matches([original, other]))
        precondition(!matches([other]))
        precondition(!matches([original, original]))
        precondition(!matches([SessionRow(name:"测试甲", x:77, y:79)]))
        precondition(!matches([SessionRow(name:"测试甲", x:110, y:14)]))
        precondition(!matches([SessionRow(name:"测试甲2", x:77, y:14)]))

        // --- rowHitBox: whole-row band, not a 4x4 point around the name ---
        let list = CGRect(x:214, y:177, width:240, height:580)
        let band = try rowHitBox(original, in:list)
        precondition(band.width >= 200, "band must cover the whole row, got \(band)")
        precondition(band.height >= 40, "band must cover the row height, got \(band)")
        precondition(band.minX <= list.minX + 8, "band must cover the avatar column: \(band)")
        precondition(band.maxX >= list.minX + list.width * 0.75, "band must cover the name area: \(band)")
        precondition(band.maxX <= list.maxX - 4, "band must stay clear of the scrollbar/list edge: \(band)")
        let namePoint = CGPoint(x:list.minX + original.x, y:list.minY + original.y)
        let avatarPoint = CGPoint(x:list.minX + 24, y:list.minY + original.y)
        precondition(band.contains(namePoint), "name centre must be inside the band")
        precondition(band.contains(avatarPoint), "avatar area must be inside the band")
        let middle = try rowHitBox(SessionRow(name:"测试甲", x:77, y:200), in:list)
        precondition(middle.height >= 56, "a full visible row gets a full-height band: \(middle)")
        let out1 = failureCode { _ = try rowHitBox(SessionRow(name:"x", x:10, y:100), in:list) }
        precondition(out1 == "session_row_out_of_bounds", "avatar-column text must not be clicked: \(String(describing: out1))")
        let out2 = failureCode { _ = try rowHitBox(SessionRow(name:"x", x:200, y:100), in:list) }
        precondition(out2 == "session_row_out_of_bounds", "right-side text must not be clicked: \(String(describing: out2))")

        // --- grouping still keeps nearby OCR lines on one row ---
        let grouped = groupSessionRows([Text(body:"测试乙",x:77,y:14), Text(body:"测试甲",x:77,y:35)], width:240)
        precondition(!matches(grouped))

        // --- pre-press OCR change must not cancel the click ---
        do {
            let env = FakeSessionEnv()
            env.rows = targetRows()
            env.beforeSafety = { env, _ in
                // The list text/order changes while the pointer is moving. The safety gate
                // checks only the window, so the press still happens.
                env.rows = [SessionRow(name:"测试乙", x:77, y:100), SessionRow(name:"测试甲", x:77, y:180)]
            }
            env.afterPress = { env, _ in env.title = "测试甲" }
            let result = try openSessionRow(["测试甲"], io: env.makeIO())
            precondition(result["opened"] as? Bool == true && result["clicked"] as? Bool == true)
            precondition(env.pressCount == 1, "OCR change before press must not skip the click: \(env.pressCount)")
            precondition(env.clickCalls.count == 1)
        }

        // --- row uniqueness jitter is retried from a fresh capture ---
        do {
            let env = FakeSessionEnv()
            env.rows = [SessionRow(name:"测试甲", x:77, y:100), SessionRow(name:"测试甲", x:77, y:180), SessionRow(name:"测试乙", x:77, y:260)]
            env.onCapture = { env in
                if env.captures >= 2 {
                    env.rows = targetRows()
                }
            }
            env.afterPress = { env, _ in env.title = "测试甲" }
            let result = try openSessionRow(["测试甲"], io: env.makeIO())
            precondition(result["opened"] as? Bool == true)
            precondition(env.captures >= 2, "a duplicate row is retried on a fresh capture")
            precondition(env.pressCount == 1)
        }

        // --- delayed title switch succeeds inside the ~4s verification window ---
        do {
            let env = FakeSessionEnv()
            env.rows = targetRows()
            env.afterPress = { env, _ in
                env.pendingTitle = "测试甲"
                env.pendingTitleAt = env.clock + 2.0
            }
            let result = try openSessionRow(["测试甲"], io: env.makeIO())
            precondition(result["opened"] as? Bool == true && result["clicked"] as? Bool == true)
            precondition(env.pressCount == 1, "a delayed but eventual switch needs no supplementary press")
            precondition(env.clock < 4.0, "title verification finished after the delayed switch: \(env.clock)")
        }

        // --- list reordered before the press: supplementary press re-locates the row ---
        do {
            let env = FakeSessionEnv()
            env.rows = [SessionRow(name:"测试甲", x:77, y:100), SessionRow(name:"测试乙", x:77, y:180)]
            env.beforeSafety = { env, _ in
                env.rows = [SessionRow(name:"测试乙", x:77, y:100), SessionRow(name:"测试甲", x:77, y:180)]
            }
            env.afterPress = { env, _ in
                if env.pressCount >= 2 { env.title = "测试甲" }
            }
            let result = try openSessionRow(["测试甲"], io: env.makeIO())
            precondition(result["opened"] as? Bool == true && result["clicked"] as? Bool == true)
            precondition(env.clickCalls.count == 2, "reordered row is re-measured and pressed once more: \(env.clickCalls)")
            precondition(env.clickCalls[1].point.y > env.clickCalls[0].point.y + 40,
                         "second press must use the freshly measured row position: \(env.clickCalls)")
            precondition(env.pressCount == 2)
        }

        // --- safety failure is retried, and a later attempt clicks once ---
        do {
            let env = FakeSessionEnv()
            env.rows = targetRows()
            env.frontmost = 777
            env.activationFailuresRemaining = 1
            env.afterPress = { env, _ in env.title = "测试甲" }
            let result = try openSessionRow(["测试甲"], io: env.makeIO())
            precondition(result["opened"] as? Bool == true)
            precondition(env.activates == 2, "activation is retried: \(env.activates)")
            precondition(env.pressCount == 1)
        }

        // --- blocked window: retries never press or click another app ---
        do {
            let env = FakeSessionEnv()
            env.rows = targetRows()
            env.frontmost = 777
            env.activationFailuresRemaining = 99
            env.topWindowOverride = { _ in ["window_id": UInt32(999), "pid": 777] }
            env.afterPress = { env, _ in env.title = "测试甲" }
            let code = failureCode { _ = try openSessionRow(["测试甲"], io: env.makeIO()) }
            precondition(code == "wechat_row_not_topmost", "blocked window must report wechat_row_not_topmost: \(String(describing: code))")
            precondition(env.pressCount == 0, "never click while another app/window is in front")
            precondition(env.clickCalls.isEmpty)
            precondition(env.activates == 3, "bounded retries: \(env.activates)")
        }

        // --- from the bottom: scroll to the top first, then scan down screen by screen ---
        do {
            let env = FakeSessionEnv()
            env.pages = [
                [SessionRow(name:"甲", x:77, y:100), SessionRow(name:"乙", x:77, y:180)],
                [SessionRow(name:"测试甲", x:77, y:140), SessionRow(name:"丙", x:77, y:220)],
                [SessionRow(name:"丁", x:77, y:100), SessionRow(name:"戊", x:77, y:180)],
                [SessionRow(name:"己", x:77, y:100), SessionRow(name:"庚", x:77, y:180)],
            ]
            env.page = 3
            env.afterPress = { env, _ in env.title = "测试甲" }
            let result = try openSessionRow(["测试甲"], io: env.makeIO())
            precondition(result["opened"] as? Bool == true && result["clicked"] as? Bool == true)
            let up = env.scrollCalls.prefix { $0.lines > 0 }.count
            let down = env.scrollCalls.filter { $0.lines < 0 }.count
            precondition(up == 4, "must scroll back to the top first (bounded): \(env.scrollCalls)")
            precondition(down == 1, "then scan down until the row appears: \(env.scrollCalls)")
            precondition(env.pressCount == 1)
            precondition(env.clickCalls.first?.point.y == env.listRect.minY + 140,
                         "click uses the row measured on the scanned screen: \(String(describing: env.clickCalls.first))")
        }

        // --- absent after a full bounded scan reports session_row_absent without clicking ---
        do {
            let env = FakeSessionEnv()
            env.pages = [
                [SessionRow(name:"甲", x:77, y:100)],
                [SessionRow(name:"乙", x:77, y:100)],
                [SessionRow(name:"丙", x:77, y:100)],
            ]
            env.page = 2
            env.afterPress = { env, _ in env.title = "测试甲" }
            let code = failureCode { _ = try openSessionRow(["测试甲"], io: env.makeIO()) }
            precondition(code == "session_row_absent", "only a completed scan reports absent: \(String(describing: code))")
            precondition(env.pressCount == 0)
            precondition(env.scrollCalls.contains { $0.lines > 0 }, "must scroll up before scanning down")
            precondition(env.scrollCalls.contains { $0.lines < 0 }, "must scan downward")
        }

        // --- unverified title: one supplementary press per attempt, bounded attempts ---
        do {
            let env = FakeSessionEnv()
            env.rows = targetRows()
            let code = failureCode { _ = try openSessionRow(["测试甲"], io: env.makeIO()) }
            precondition(code == "title_not_verified_after_click", "title failure has a clear code: \(String(describing: code))")
            precondition(env.pressCount == 6, "3 attempts, at most 2 presses each: \(env.pressCount)")
            precondition(env.captures >= 6)
        }

        print("session row precision passed")
    }
}
