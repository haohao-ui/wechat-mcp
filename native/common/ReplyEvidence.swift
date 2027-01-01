import Foundation
import CoreGraphics
import AppKit

// Vision may remove the native mention separator when the chat scrolls.
// Work in the calibrated 1x chat image. Only restore a space if the two
// text runs independently fit the ink on the two sides of a unique gap.
func restoreMentionSpace(_ body: String, ink: [Bool]) -> String {
    guard let marker = body.firstIndex(where: { $0 == "@" || $0 == "＠" }),
          let first = ink.firstIndex(of: true), let last = ink.lastIndex(of: true),
          body.count <= 100, last > first else { return body }
    let attributes: [NSAttributedString.Key: Any] = [.font: NSFont.systemFont(ofSize: 14)]
    func advance(_ text: Substring) -> CGFloat {
        (String(text) as NSString).size(withAttributes: attributes).width
    }
    let extra = CGFloat(last - first + 1) - advance(body[...])
    guard (1.5...11).contains(extra) else { return body }
    var gaps: [(Int, Int)] = []
    var previous = first
    for x in first...last where ink[x] {
        if (5...13).contains(x - previous - 1) {
            gaps.append((previous - first + 1, last - x + 1))
        }
        previous = x
    }
    guard !gaps.isEmpty else { return body }
    var split: String.Index?
    for index in body.indices where index > body.index(after: marker) {
        let before = body[body.index(before: index)]
        if before.isWhitespace { break }
        guard before.isLetter || before.isNumber, body[index].isLetter || body[index].isNumber else { continue }
        let left = advance(body[..<index])
        let right = advance(body[index...])
        guard gaps.contains(where: { widths in
            (-2...4).contains(left - CGFloat(widths.0)) &&
            (-2...4).contains(right - CGFloat(widths.1))
        }) else { continue }
        if split != nil { return body }
        split = index
    }
    guard let split else { return body }
    return String(body[..<split]) + " " + body[split...]
}

func verifiedQuoteBox(_ source:[String:Any], rows:[[String:Any]]) -> CGRect? {
    guard let digest=source["digest"] as? String, !digest.isEmpty,
          let text=source["text"] as? String, !text.isEmpty else { return nil }
    let matches=rows.filter { row in
        row["direction"] as? String == "inbound_visual" && row["kind"] as? String == "text"
            && row["digest"] as? String == digest && row["text"] as? String == text
            && row["sender"] as? String == source["sender"] as? String
            && row["quoted_text"] as? String == source["quoted_text"] as? String
            && ["x","y","width","height"].allSatisfy { (row[$0] as? Int) == (source[$0] as? Int) }
    }
    guard matches.count == 1, let x=source["x"] as? Int, let y=source["y"] as? Int,
          let w=source["width"] as? Int, let h=source["height"] as? Int,
          x >= 0, y >= 0, w>=16, h>=16 else { return nil }
    return CGRect(x:x,y:y,width:w,height:h)
}

// A single OCR fraction is not sufficient evidence. Require consecutive
// identifiers on both sides, in the same direction and from the same speaker.
func repairSequenceOCR(_ rows:inout [[String:Any]]) {
    guard rows.count >= 3 else { return }
    for i in 1..<(rows.count-1) {
        guard let body=rows[i]["text"] as? String, let first=body.first,
              "¼½¾⅐⅑⅒⅓⅔⅕⅖⅗⅘⅙⅚⅛⅜⅝⅞".contains(first),
              (2...5).contains(body.count),body.dropFirst().allSatisfy({ $0.isASCII && $0.isNumber }),
              let n=Int(body.dropFirst()), n>0,
              let left=rows[i-1]["text"] as? String, let right=rows[i+1]["text"] as? String,
              let prefix=left.first,prefix.isLetter,
              left == "\(prefix)\(n-1)", right == "\(prefix)\(n+1)",
              (i-1...i+1).allSatisfy({ j in
                  rows[j]["kind"] as? String == "text" && rows[j]["direction"] as? String == "inbound_visual"
                    && rows[j]["sender"] as? String == rows[i]["sender"] as? String
              }) else { continue }
        rows[i]["text"]=String(prefix)+body.dropFirst()
    }
}

// Only the observed leading quote icon may be discarded. Never use
// substring search for an action in a menu that also contains Delete.
func quoteMenuLabel(_ raw:String, titles:[String]) -> Bool {
    let label=raw.trimmingCharacters(in:.whitespacesAndNewlines)
    if titles.contains(label) { return true }
    guard let first=label.first, "(（“❝❛◯Ⓠ".contains(first) else { return false }
    return titles.contains(String(label.dropFirst()).trimmingCharacters(in:.whitespaces))
}
