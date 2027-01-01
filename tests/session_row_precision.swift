// Build with the worker sources and omit BotWorkerMain. No desktop access.
import Foundation
import CoreGraphics

@main
struct SessionPrecisionChecks {
    static func main() throws {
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
        let list = CGRect(x:214, y:177, width:240, height:580)
        let target = try rowHitBox(original, in:list)
        precondition(target.midX == 291 && target.midY == 191)
        precondition(target.width <= 4 && target.height <= 4)
        let rows = groupSessionRows([Text(body:"测试乙",x:77,y:14), Text(body:"测试甲",x:77,y:35)],width:240)
        precondition(!matches(rows))
        print("session row precision passed")
    }
}
