// swiftc -parse-as-library native/bot/MessageWatch.swift tests/message_watch.swift -o /tmp/message-watch-test
import Foundation
import CryptoKit
import CoreGraphics

enum Failure: Error { case invalid(String) }

@main
struct WatchTest {
    static func main() throws {
        let watch = MessageWatch()
        let ctx = CGContext(data:nil, width:880, height:640, bitsPerComponent:8, bytesPerRow:0,
                            space:CGColorSpaceCreateDeviceRGB(), bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue)!
        let rect = CGRect(x:60,y:60,width:230,height:560)
        let window: [String:Any] = ["window_id":1]
        let initial = ctx.makeImage()!
        let chat = try watch.panelDigest(initial, window:window)
        watch.observedList = SHA256.hash(data:try canonicalBytes(initial.cropping(to:rect)!))
            .map { String(format:"%02x",$0) }.joined()
        func read(_ image: CGImage) throws -> [String:Bool] {
            try watch.changes(image, window:window, listRect:rect, cachedID:chat) as! [String:Bool]
        }
        let idle = try read(initial)
        precondition(idle["changed"] == false)
        ctx.setFillColor(CGColor(red:1,green:0,blue:0,alpha:1))
        ctx.fill(CGRect(x:70,y:300,width:8,height:8))
        let badge = try read(ctx.makeImage()!)
        precondition(badge["changed"] == true && badge["list_changed"] == true && badge["chat_changed"] == false)
        let same = try read(ctx.makeImage()!)
        precondition(same["changed"] == false)
        ctx.clear(CGRect(x:0,y:0,width:880,height:640))
        ctx.fill(CGRect(x:380,y:300,width:80,height:30))
        let message = try read(ctx.makeImage()!)
        precondition(message["changed"] == true && message["chat_changed"] == true && message["list_changed"] == false)
        ctx.clear(CGRect(x:0,y:0,width:880,height:640))
        ctx.fill(CGRect(x:380,y:20,width:80,height:30))
        let draft = try read(ctx.makeImage()!)
        precondition(draft["changed"] == false)
        print("PASS idle, badge, duplicate, chat, draft")
    }
}
