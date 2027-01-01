import CoreGraphics
import CryptoKit
import Foundation

func canonicalBytes(_ image: CGImage) throws -> Data {
    var result = Data(count:image.width*image.height*4)
    let ok = result.withUnsafeMutableBytes { pointer -> Bool in
        guard let context = CGContext(data:pointer.baseAddress,width:image.width,height:image.height,
            bitsPerComponent:8,bytesPerRow:image.width*4,space:CGColorSpaceCreateDeviceRGB(),
            bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue) else { return false }
        context.draw(image,in:CGRect(x:0,y:0,width:image.width,height:image.height)); return true
    }
    guard ok else { throw Failure.invalid("bitmap_failed") }
    return result
}

final class MessageWatch {
    var observedList = ""
    private var lastWake: String?

    func panelDigest(_ image: CGImage, window: [String:Any]) throws -> String {
        guard let panel = image.cropping(to:CGRect(x:300,y:0,width:570,height:496)) else { throw Failure.invalid("window_capture_failed") }
        var hashInput = try canonicalBytes(panel)
        hashInput.append(try JSONSerialization.data(withJSONObject:window,options:.sortedKeys))
        return SHA256.hash(data:hashInput).map { String(format:"%02x",$0) }.joined()
    }

    // Read pixels only. Never populate the OCR caches or activate/restore a window.
    func changes(_ image: CGImage, window: [String:Any], listRect: CGRect, cachedID: String) throws -> [String:Any] {
        guard let list = image.cropping(to: listRect) else { throw Failure.invalid("window_capture_failed") }
        let listID = SHA256.hash(data: try canonicalBytes(list)).map { String(format:"%02x",$0) }.joined()
        let chatID = try panelDigest(image, window: window)
        let listChanged = !observedList.isEmpty && observedList != listID
        let chatChanged = !cachedID.isEmpty && cachedID != chatID
        let signature = listID + chatID
        let wake = (listChanged || chatChanged) && lastWake != signature
        lastWake = (listChanged || chatChanged) ? signature : nil
        return ["changed":wake, "list_changed":listChanged, "chat_changed":chatChanged]
    }
}
