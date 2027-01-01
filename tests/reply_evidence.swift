import Foundation
@main struct EvidenceTests {
    static func main() {
        // Anonymized occupied columns from the 1x group capture. Vision gave
        // both "@示例甲你好" and "@示例甲 你好" for the same six glyphs.
        let projection = "..................XXXXXXXXXXX.XXXXXXXXXXXXX.XXXXXXXXXXXXX.XXXXXXXXXXXXXX.......XXXXXXXXXXXXXX.XXXXXXXXXXXXX..........."
        let ink = projection.map { $0 == "X" }
        let compact = "@示例甲你好"
        precondition(restoreMentionSpace(compact, ink: ink) == "@示例甲 你好")
        precondition(restoreMentionSpace("@示例甲 你好", ink: ink) == "@示例甲 你好")
        let longerName = "XXXXXXXXXXX.XXXXXXXXXXXXX.XXXXXXXXXXXXX.XXXXXXXXXXXXXX.XXXXXXXXXXXXX.......XXXXXXXXXXXXX"
        precondition(restoreMentionSpace("@示例甲乙好", ink: longerName.map { $0 == "X" }) == "@示例甲乙 好")
        let tight = "XXXXXXXXXXX.XXXXXXXXXXXXX.XXXXXXXXXXXXX.XXXXXXXXXXXXXX.XXXXXXXXXXXXXX.XXXXXXXXXXXXX".map { $0 == "X" }
        precondition(restoreMentionSpace("@示例甲乙好", ink: tight) == "@示例甲乙好")
        precondition(restoreMentionSpace(compact, ink: []) == compact)
        precondition(restoreMentionSpace("普通的群消息", ink: ink) == "普通的群消息")
        let row:[String:Any]=["kind":"text","direction":"inbound_visual","digest":"a","text":"乙33","x":50,"y":50,"width":60,"height":35]
        let titles=["引用","Quote","Reply"]
        for label in ["引用","( 引用","（引用","Quote"] {
            precondition(quoteMenuLabel(label,titles:titles))
        }
        for label in ["删除","引用链接","取消引用","问AI","复制引用"] {
            precondition(!quoteMenuLabel(label,titles:titles))
        }
        var moved=row
        moved["y"]=120
        precondition(verifiedQuoteBox(row, rows:[row,moved])?.minY == 50)
        precondition(verifiedQuoteBox(row, rows:[moved]) == nil)
        precondition(verifiedQuoteBox(row, rows:[row,row]) == nil)
        var other=row
        other["sender"]="Other"
        precondition(verifiedQuoteBox(row, rows:[other]) == nil)
        var sequence=[row,row,row]
        sequence[1]["text"]="⅔34"
        sequence[2]["text"]="乙35"
        var mixed=sequence
        mixed[2]["text"]="甲35"
        repairSequenceOCR(&mixed)
        precondition(mixed[1]["text"] as? String=="⅔34")
        repairSequenceOCR(&sequence)
        precondition(sequence[1]["text"] as? String=="乙34")
    }
}
