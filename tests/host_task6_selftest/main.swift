import Foundation
import AppKit

func run() -> Int32 {
    let args = CommandLine.arguments
    guard args.count >= 3 else {
        fputs("usage: host_task6_selftest <command> <json>\n", stderr)
        return 1
    }

    let command = args[1]
    let jsonArg = args[2]

    guard let jsonData = jsonArg.data(using: .utf8) else {
        fputs("error: invalid json argument\n", stderr)
        return 1
    }

    do {
        let jsonObj = try JSONSerialization.jsonObject(with: jsonData, options: [])
        guard let dict = jsonObj as? [String: Any] else {
            fputs("error: payload must be a json object\n", stderr)
            return 1
        }

        if command == "config_check_result" {
            let output = (dict["output"] as? String ?? "").data(using: .utf8)!
            let result = ConfigFormLogic.configCheckResult(ControlRun(
                status: Int32(dict["status"] as? Int ?? 0), output: output,
                timedOut: dict["timed_out"] as? Bool ?? false))
            let data = try JSONSerialization.data(withJSONObject: ["ok": result.ok, "error": result.error ?? ""])
            print(String(data: data, encoding: .utf8)!)
            return 0
        }
        if command == "run_control" {
            let exe = dict["executable"] as? String ?? "/bin/sh"
            let cmdArgs = dict["args"] as? [String] ?? []
            let timeout = dict["timeout"] as? Double ?? 10
            let began = Date()
            let r = runControlCommand(executable: exe, arguments: cmdArgs, timeout: timeout)
            let out: [String: Any] = ["status": Int(r.status), "bytes": r.output.count, "timed_out": r.timedOut,
                                      "seconds": Date().timeIntervalSince(began)]
            let data = try JSONSerialization.data(withJSONObject: out)
            print(String(data: data, encoding: .utf8)!)
            return 0
        }
        if command == "apply_handling" {
            let config = dict["config"] as? [String: Any] ?? [:]
            let name = dict["name"] as? String ?? ""
            let kind = dict["kind"] as? String ?? "private"
            let category = dict["category"] as? String ?? "personal"
            let handlingStr = dict["handling"] as? String ?? "record_only"

            let handling: Handling
            switch handlingStr {
            case "auto_reply": handling = .autoReply
            case "ignored": handling = .ignored
            case "unignore": handling = .unignore
            default: handling = .recordOnly
            }

            let res = ContactsPageLogic.applyHandling(
                config: config,
                name: name,
                kind: kind,
                category: category,
                handling: handling
            )

            switch res {
            case .success(let updated):
                let resp: [String: Any] = ["ok": true, "updated": updated]
                let outData = try JSONSerialization.data(withJSONObject: resp, options: [.sortedKeys])
                print(String(data: outData, encoding: .utf8)!)
                return 0
            case .failure(let err):
                let resp: [String: Any] = ["ok": false, "error": err.message]
                let outData = try JSONSerialization.data(withJSONObject: resp, options: [.sortedKeys])
                print(String(data: outData, encoding: .utf8)!)
                return 0
            }
        } else if command == "parse_contacts_list" {
            let jsonStr = dict["json_str"] as? String ?? ""
            let (payload, counts) = try ContactsPageLogic.parseContactsPayload(json: jsonStr)
            let countsDict: [String: Any] = [
                "personal": counts.personal,
                "work": counts.work,
                "group": counts.group,
                "official": counts.official,
                "ignored": counts.ignored
            ]
            let resp: [String: Any] = [
                "ok": true,
                "counts": countsDict,
                "contact_count": payload.contacts.count,
                "list_wechat": payload.contacts.map { ContactsPageLogic.listWechatText($0) },
                "detail_wechat": payload.contacts.map { ContactsPageLogic.detailWechatText($0) },
                "titles": ["personal", "work", "group", "official"].map { ContactsPageLogic.categoryTitle($0) }
            ]
            let outData = try JSONSerialization.data(withJSONObject: resp, options: [.sortedKeys])
            print(String(data: outData, encoding: .utf8)!)
            return 0
        } else if command == "contacts_layout_760" {
            let sampleJson = """
            {
                "account_id": "test_account",
                "sync": {
                    "finished_at_ms": 1794115000000,
                    "complete": false,
                    "per_category": [
                        {"category": "personal", "expected": 223, "synced": 137},
                        {"category": "work", "expected": 56, "synced": 48}
                    ],
                    "unreadable_rows": 1,
                    "needs_review": 2,
                    "incomplete_reasons": ["企业微信联系人 (work) 48/56", "联系人 (personal) 137/223"]
                },
                "reviews": [
                    {"id": 1, "name": "张伟", "reason": "duplicate", "candidates": ["张伟 (财务)", "张伟 (技术)"]},
                    {"id": 2, "name": "王伟", "reason": "duplicate", "candidates": ["王伟 (销售)", "王伟 (客服)"]}
                ],
                "contacts": [
                    {
                        "contact_id": "c_1",
                        "category": "personal",
                        "display_name": "这是一个拥有非常非常非常长长长名字的好友用于测试自动省略与截断",
                        "nickname": "长名字",
                        "remark": "备注名称",
                        "wechat_id": "wxid_longname12345",
                        "handling": "auto_reply",
                        "message_count": 42
                    },
                    {
                        "contact_id": "c_2",
                        "category": "work",
                        "display_name": "企业微信商务经理赵六",
                        "nickname": "赵六",
                        "handling": "record_only",
                        "message_count": 8
                    },
                    {
                        "contact_id": "c_3",
                        "category": "personal",
                        "display_name": "来自授权名单但尚未同步的预置好友",
                        "handling": "record_only"
                    }
                ]
            }
            """

            let dummyContext = StatusPanelController(worker: SocketWorker())
            let ctrl = ContactsPageController(context: dummyContext)
            let view = ctrl.view

            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 760, height: 640),
                styleMask: [.titled, .closable],
                backing: .buffered,
                defer: false
            )
            window.contentView = view
            view.frame = NSRect(x: 0, y: 0, width: 760, height: 640)
            try ctrl.applyMockPayload(json: sampleJson)
            ctrl.viewDidLayout()
            view.layoutSubtreeIfNeeded()

            let frames = ctrl.checkLayoutWithinWidth(760)
            var allWithin = true
            var frameDict: [String: Double] = [:]
            for (key, maxX) in frames {
                frameDict[key] = Double(maxX)
                if maxX > 760.0 {
                    allWithin = false
                }
            }

            // 同时支持截图导出 (900x640 和 1280x800)
            func renderPNG(width: CGFloat, height: CGFloat, path: String) {
                let win = NSWindow(
                    contentRect: NSRect(x: 0, y: 0, width: width, height: height),
                    styleMask: [.titled, .closable],
                    backing: .buffered,
                    defer: false
                )
                let c = ContactsPageController(context: dummyContext)
                win.contentView = c.view
                c.view.frame = NSRect(x: 0, y: 0, width: width, height: height)
                try? c.applyMockPayload(json: sampleJson)
                c.viewDidLayout()
                c.view.layoutSubtreeIfNeeded()
                win.display()

                guard let rep = NSBitmapImageRep(
                    bitmapDataPlanes: nil,
                    pixelsWide: Int(width),
                    pixelsHigh: Int(height),
                    bitsPerSample: 8,
                    samplesPerPixel: 4,
                    hasAlpha: true,
                    isPlanar: false,
                    colorSpaceName: .deviceRGB,
                    bytesPerRow: 0,
                    bitsPerPixel: 0
                ) else { return }

                NSGraphicsContext.saveGraphicsState()
                if let ctx = NSGraphicsContext(bitmapImageRep: rep) {
                    NSGraphicsContext.current = ctx
                    c.view.cacheDisplay(in: NSRect(x: 0, y: 0, width: width, height: height), to: rep)
                    ctx.flushGraphics()
                }
                NSGraphicsContext.restoreGraphicsState()

                if let data = rep.representation(using: .png, properties: [:]) {
                    try? data.write(to: URL(fileURLWithPath: path))
                }
            }

            renderPNG(width: 900, height: 640, path: "/tmp/contacts_900x640.png")
            renderPNG(width: 1280, height: 800, path: "/tmp/contacts_1280x800.png")

            let resp: [String: Any] = [
                "ok": true,
                "all_within_760": allWithin,
                "max_x": frameDict,
                "screenshots": ["/tmp/contacts_900x640.png", "/tmp/contacts_1280x800.png"]
            ]
            let outData = try JSONSerialization.data(withJSONObject: resp, options: [.sortedKeys])
            print(String(data: outData, encoding: .utf8)!)
            return 0
        } else if command == "mcp_open_api_enabled" {
            let config = dict["config"] as? [String: Any] ?? [:]
            let enabled = dict["enabled"] as? Bool ?? false
            let updated = McpPageLogic.updateOpenApiEnabled(config: config, enabled: enabled)
            let outData = try JSONSerialization.data(withJSONObject: ["ok": true, "updated": updated], options: [.sortedKeys])
            print(String(data: outData, encoding: .utf8)!)
            return 0
        } else if command == "mcp_brain_settings" {
            let config = dict["config"] as? [String: Any] ?? [:]
            let timeoutSeconds = dict["timeout_seconds"] as? Int ?? 120
            let timeoutAction = dict["timeout_action"] as? String ?? "skip"
            let queueMinutes = dict["queue_minutes"] as? Int ?? 30

            let res = McpPageLogic.updateBrainSettings(
                config: config,
                timeoutSeconds: timeoutSeconds,
                timeoutAction: timeoutAction,
                queueMinutes: queueMinutes
            )

            switch res {
            case .success(let updated):
                let resp: [String: Any] = ["ok": true, "updated": updated]
                let outData = try JSONSerialization.data(withJSONObject: resp, options: [.sortedKeys])
                print(String(data: outData, encoding: .utf8)!)
                return 0
            case .failure(let err):
                let resp: [String: Any] = ["ok": false, "error": err.message]
                let outData = try JSONSerialization.data(withJSONObject: resp, options: [.sortedKeys])
                print(String(data: outData, encoding: .utf8)!)
                return 0
            }
        }

        fputs("unknown command: \(command)\n", stderr)
        return 1
    } catch {
        fputs("error: \(error.localizedDescription)\n", stderr)
        return 1
    }
}

exit(run())
