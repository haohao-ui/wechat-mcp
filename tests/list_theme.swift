// Run with native/common/{Geometry,WechatLayout}.swift and native/eyes/Anchors.swift.
import CoreGraphics
import Foundation

@main enum ListThemeTest {
    static func main() throws {
        let layout = try WechatLayout.load(path:"native/layout/wechat-4.1.15.json")
        let area = try layout.region("session_list")
        for scale in [1,2] {
            for (gray,theme) in [(0.18,"wechat-4-dark"),(0.94,"wechat-4-light"),(0.55,"")] {
                let ctx = CGContext(data:nil,width:880*scale,height:640*scale,bitsPerComponent:8,bytesPerRow:0,
                    space:CGColorSpaceCreateDeviceRGB(),bitmapInfo:CGImageAlphaInfo.premultipliedLast.rawValue)!
                ctx.scaleBy(x:CGFloat(scale),y:CGFloat(scale))
                ctx.setFillColor(gray:0.5,alpha:1)
                ctx.fill(CGRect(x:0,y:0,width:880,height:640))
                ctx.setFillColor(gray:CGFloat(gray),alpha:1)
                ctx.fill(CGRect(x:area.x,y:0,width:area.w,height:640))
                let image=ctx.makeImage()!
                let list=verifyAnchors(image,scale:scale,layout:layout,regions:["session_list"])
                precondition(list.passed == !theme.isEmpty && (list.theme ?? "") == theme)
                precondition(!verifyAnchors(image,scale:scale,layout:layout).passed)
            }
        }
        print("PASS list theme dark, light, unknown and full-chat rejection at 1x/2x")
    }
}
