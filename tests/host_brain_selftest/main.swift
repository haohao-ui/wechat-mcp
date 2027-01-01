// tests/host_brain_selftest/main.swift
// Pure logic and UI fixture tests for BrainPage, SessionsPage provenance, and Shell navigation.
import Foundation
import AppKit


// Synthetic brain-agent control server used to exercise the connector page and wizard UI.
final class ConnectorMockServer {
    private let lock = NSLock()
    var generation: UInt64 = 1
    var connections: [[String: Any]] = []
    var probeGenerations: [UInt64] = []
    var revisionConflicts = 0
    var lastCall: [String: Any]?
    var failNextProbeNames: Set<String> = ["失败网关"]

    private let skills: [[String: Any]] = [[
        "name": "return-guide", "digest": "s2", "body": "", "version": "1.0.0",
        "operation": "knowledge.read", "triggers": ["退货"], "description": "",
    ]]

    private func catalog() -> [String: Any] {
        var cat: [String: Any] = ["generation": generation, "disabled": [], "skills": skills, "connections": connections]
        if let first = connections.first {
            cat["connection"] = ["id": (first["id"] as? String) ?? "", "merchant": (first["merchant"] as? String) ?? "", "endpoint": (first["endpoint"] as? String) ?? ""]
        } else {
            cat["connection"] = NSNull()
        }
        return cat
    }

    private func success() -> (Int32, [String: Any]) {
        (0, ["ok": true, "data": ["account_id": "acct_mock", "catalog": catalog(), "selection": ["skills": [], "connection": NSNull()]]])
    }

    private func error(_ code: String) -> (Int32, [String: Any]) {
        (2, ["ok": false, "error": ["code": code, "message": code]])
    }

    private func checkGeneration(_ request: [String: Any]) -> Bool {
        let gen = (request["generation"] as? NSNumber)?.uint64Value
        if gen == generation { return true }
        revisionConflicts += 1
        return false
    }

    func handle(_ request: [String: Any]) -> (Int32, [String: Any]) {
        lock.lock()
        defer { lock.unlock() }
        let op = request["op"] as? String ?? "list"
        switch op {
        case "list":
            return success()
        case "validate":
            let kindRaw = request["kind"] as? String ?? "readonly_gateway"
            let kind = ConnectorKind(raw: kindRaw)
            let name = (request["name"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let endpoint = (request["endpoint"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let merchant = (request["merchant"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            var errors: [[String: String]] = []
            let nameSource = (name.isEmpty && kind == .readonlyGateway) ? merchant : name
            if !ConnectorLogic.validName(nameSource) { errors.append(["field": "name", "code": "invalid_name"]) }
            if !ConnectorLogic.validEndpoint(endpoint, kind: kind) { errors.append(["field": "endpoint", "code": "invalid_endpoint"]) }
            if kind == .readonlyGateway && !ConnectorLogic.validMerchant(merchant) { errors.append(["field": "merchant", "code": "invalid_merchant"]) }
            if !errors.isEmpty {
                return (0, ["ok": true, "data": ["valid": false, "normalized": NSNull(), "errors": errors]])
            }
            let normalizedEndpoint: String
            if kind == .readonlyGateway && !endpoint.hasSuffix("/") {
                normalizedEndpoint = endpoint + "/"
            } else {
                normalizedEndpoint = endpoint
            }
            var normalized: [String: Any] = ["kind": kindRaw, "name": nameSource, "endpoint": normalizedEndpoint]
            normalized["merchant"] = kind == .readonlyGateway ? merchant : NSNull()
            return (0, ["ok": true, "data": ["valid": true, "normalized": normalized, "errors": errors]])
        case "connect":
            guard checkGeneration(request) else { return error("revision_conflict") }
            let kindRaw = request["kind"] as? String ?? "readonly_gateway"
            let name = request["name"] as? String ?? ""
            let endpoint = request["endpoint"] as? String ?? ""
            let merchant = request["merchant"] as? String ?? ""
            let loopback = endpoint.lowercased().hasPrefix("http://127.0.0.1:")
            let id = "conn-" + String(connections.count + 1)
            let connection: [String: Any] = [
                "id": id, "kind": kindRaw, "name": name, "endpoint": endpoint,
                "merchant": kindRaw == "mcp" ? NSNull() : merchant,
                "auth": loopback ? "none" : "bearer",
                "keychain_service": kindRaw == "mcp" ? "Wbot.MCP" : "Wbot.ReadOnly",
                "status": "unverified", "status_message": "", "last_checked_at": NSNull(),
                "protocol_version": NSNull(), "server_name": NSNull(), "tools": [],
            ]
            connections.append(connection)
            generation += 1
            return success()
        case "update":
            guard checkGeneration(request) else { return error("revision_conflict") }
            let id = request["id"] as? String ?? ""
            let name = (request["name"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard let idx = connections.firstIndex(where: { ($0["id"] as? String) == id }) else { return error("not_found") }
            connections[idx]["name"] = name
            generation += 1
            return success()
        case "set-credential-status":
            guard checkGeneration(request) else { return error("revision_conflict") }
            let id = request["id"] as? String ?? ""
            let configured = request["configured"] as? Bool ?? false
            guard let idx = connections.firstIndex(where: { ($0["id"] as? String) == id }) else { return error("not_found") }
            if configured {
                if (connections[idx]["status"] as? String) == "needs_authorization" {
                    connections[idx]["status"] = "unverified"
                    connections[idx]["status_message"] = ""
                }
            } else {
                connections[idx]["status"] = "needs_authorization"
                connections[idx]["status_message"] = "尚未配置访问令牌"
            }
            generation += 1
            return success()
        case "probe":
            let gen = (request["generation"] as? NSNumber)?.uint64Value ?? 0
            probeGenerations.append(gen)
            guard checkGeneration(request) else { return error("revision_conflict") }
            let id = request["id"] as? String ?? ""
            guard let idx = connections.firstIndex(where: { ($0["id"] as? String) == id }) else { return error("not_found") }
            let name = connections[idx]["name"] as? String ?? ""
            if failNextProbeNames.contains(name) {
                failNextProbeNames.remove(name)
                connections[idx]["status"] = "failed"
                connections[idx]["status_message"] = "connection_failed"
                connections[idx]["last_checked_at"] = 1700000001
                generation += 1
                return error("connection_failed")
            }
            let kindRaw = connections[idx]["kind"] as? String ?? "readonly_gateway"
            connections[idx]["status"] = "connected"
            connections[idx]["status_message"] = ""
            connections[idx]["last_checked_at"] = 1700000002
            if kindRaw == "mcp" {
                connections[idx]["protocol_version"] = "2025-11-25"
                connections[idx]["server_name"] = "demo-mcp"
                connections[idx]["tools"] = [
                    ["name": "orders.read", "title": "查询订单", "description": "按订单引用读取脱敏订单状态", "digest": "d1", "input_schema": ["type": "object", "properties": ["order_ref": ["type": "string"]], "required": ["order_ref"]], "read_only": true, "destructive": false, "status": "pending", "reason": ""],
                    ["name": "orders.cancel", "title": "取消订单", "description": "写操作，可能产生副作用", "digest": "d2", "input_schema": ["type": "object"], "read_only": false, "destructive": true, "status": "pending", "reason": "write"],
                    ["name": "debug.dump", "title": "导出调试信息", "description": "只读但声明破坏性", "digest": "d3", "input_schema": ["type": "object"], "read_only": true, "destructive": true, "status": "pending", "reason": "destructive"],
                ]
            } else {
                connections[idx]["tools"] = []
            }
            generation += 1
            return success()
        case "mcp-approve":
            guard checkGeneration(request) else { return error("revision_conflict") }
            let id = request["id"] as? String ?? ""
            guard let idx = connections.firstIndex(where: { ($0["id"] as? String) == id }) else { return error("not_found") }
            let approve = request["approve"] as? [[String: Any]] ?? []
            var tools = connections[idx]["tools"] as? [[String: Any]] ?? []
            for i in tools.indices {
                let name = tools[i]["name"] as? String ?? ""
                let digest = tools[i]["digest"] as? String ?? ""
                let eligible = (tools[i]["read_only"] as? Bool == true) && (tools[i]["destructive"] as? Bool == false)
                if !eligible {
                    tools[i]["status"] = "unavailable"
                    continue
                }
                if approve.contains(where: { ($0["name"] as? String) == name && ($0["digest"] as? String) == digest }) {
                    tools[i]["status"] = "approved"
                    tools[i]["reason"] = ""
                } else if (tools[i]["status"] as? String) == "approved" {
                    tools[i]["status"] = "pending"
                }
            }
            connections[idx]["tools"] = tools
            generation += 1
            return success()
        case "mcp-call":
            lastCall = request
            let id = request["id"] as? String ?? ""
            let tool = request["tool"] as? String ?? ""
            guard let idx = connections.firstIndex(where: { ($0["id"] as? String) == id }) else { return error("not_found") }
            let tools = connections[idx]["tools"] as? [[String: Any]] ?? []
            guard tools.contains(where: { ($0["name"] as? String) == tool && ($0["status"] as? String) == "approved" }) else {
                return error("tool_not_approved")
            }
            return (0, ["ok": true, "data": ["ok": true, "text": "运单 10286 已到达杭州转运中心", "is_error": false]])
        case "disconnect":
            guard checkGeneration(request) else { return error("revision_conflict") }
            let id = request["id"] as? String ?? ""
            connections.removeAll { ($0["id"] as? String) == id }
            generation += 1
            return success()
        default:
            return error("invalid_arguments")
        }
    }
}

func runTests() -> Int32 {
    NSApplication.shared.setActivationPolicy(.prohibited)
    var passed = 0
    var failed = 0

    func check(_ name: String, _ condition: Bool, _ msg: String = "") {
        if condition {
            passed += 1
            print("PASS: \(name)")
        } else {
            failed += 1
            print("FAIL: \(name) - \(msg)")
        }
    }

    do {
        check("provider_logos", (ModelProvider.catalog.map { $0.logo } + ["codex"]).allSatisfy {
            ProviderLogo.image($0)?.isValid == true
        })
        check("agent_docs_seven_defaults", AgentFile.defaults.count == 7 && AgentFile.defaults.values.allSatisfy { !$0.isEmpty })
        check("agent_generic_defaults", !AgentFile.defaults.values.contains { $0.contains("店铺") } &&
              ![L10nKey.memorySharedTitle, .memorySharedDesc, .memorySharedNote, .memoryFriendsDesc, .agentNone, .agentUnbound]
                  .contains { L10n.t($0).contains("店铺") })
        let migrated = AgentDocuments(persona: "旧版人设", tone: "亲切简短", goals: ["回答咨询"], businessRules: ["赔偿金额转人工"])
        check("agent_docs_migrates_legacy_fields", migrated.files[.soul]?.contains("亲切简短") == true && migrated.files[.identity]?.contains("- 回答咨询") == true && migrated.files[.agents]?.contains("- 赔偿金额转人工") == true)
        let migratedAgain = AgentDocuments(persona: migrated.persona, tone: "亲切简短", goals: ["回答咨询"], businessRules: ["赔偿金额转人工"])
        check("agent_docs_migration_idempotent", migratedAgain == migrated)
        let legacy = "旧的工作指令\n\n---\n# SOUL.md\n\n保留此段"
        var docs = AgentDocuments(persona: legacy)
        check("agent_docs_legacy_identity", docs.files[.identity] == legacy)
        docs.update(.soul, "# 语气\n\n---\n\n----\n不要重复问候 🐬")
        docs.update(.memory, "")
        docs.update(.agents, "## 回复流程\n\n自定义流程")
        check("agent_docs_agents_editable", docs.files[.agents] == "## 回复流程\n\n自定义流程")
        check("agent_docs_markdown_roundtrip", AgentDocuments(persona: docs.persona) == docs)
        let ui = AgentDocumentEditor()
        var edits = 0
        ui.onChange = { edits += 1 }
        ui.bind(docs)
        ui.select(.memory)
        ui.text.insertText("只记店铺约定", replacementRange: NSRange(location: 0, length: 0))
        ui.select(.soul)
        check("agent_docs_tab_preserves_text", ui.text.string == docs.files[.soul] && edits == 1)
        ui.select(.memory)
        check("agent_docs_memory_edited", ui.text.string == "只记店铺约定")
        for file in AgentFile.allCases where !AgentFile.editable.contains(file) {
            ui.select(file)
            check("agent_docs_readonly_" + file.rawValue, !ui.text.isEditable && ui.text.string == AgentFile.defaults[file])
        }
        ui.bind(AgentDocuments())
        check("agent_docs_isolated", ui.text.isEditable && ui.documents == AgentDocuments() && edits == 1)
        check("memory_validation_valid", FriendMemoryLogic.validationMessage(for: "偏好工作日傍晚收货") == nil)
        check("memory_validation_short", FriendMemoryLogic.validationMessage(for: "短") != nil)
        check("memory_validation_sensitive", FriendMemoryLogic.validationMessage(for: "我的密码是12345678901") != nil)
        for (i, text) in ["收货地址是示例市测试区示例路88号2幢305室", "示例路八十八号", "顾客订单号为QA-7826354", "Order ID: XY-123", "订单编号：Ｘ－８９"].enumerated() {
            check("memory_sensitive_\(i)", FriendMemoryLogic.validationMessage(for: text) != nil)
        }
        check("memory_order_preference", FriendMemoryLogic.validationMessage(for: "订单状态有变化请告知") == nil)
        let sampleEntry = FriendMemoryEntry(entryId: "mem_1", contactId: "c1", category: "preference", content: "偏好工作日傍晚收货", origin: "auto", locked: false, confidence: "high", createdAt: 1, updatedAt: 2)
        let sampleDetail = FriendMemoryDetail(contactId: "c1", displayName: "林小满", paused: false, autoSummarize: true, entries: [sampleEntry])
        let previewText = FriendMemoryLogic.previewText(detail: sampleDetail, roleName: "售后助手")
        check("memory_preview_scope", previewText.contains("售后助手") && previewText.contains("林小满") && previewText.contains("偏好工作日傍晚收货"))
        let detailData = try! JSONSerialization.data(withJSONObject: [
            "contact_id": "c1", "display_name": "林小满", "paused": false, "auto_summarize": true,
            "entries": [[
                "entry_id": "mem_1", "contact_id": "c1", "category": "preference", "content": "偏好工作日傍晚收货",
                "origin": "auto", "locked": false, "confidence": "high", "created_at": 1, "updated_at": 2,
                "version": 1, "source_turn_ids": [], "source_message_ids": []
            ]]
        ])
        let decodedDetail = try? JSONDecoder().decode(FriendMemoryDetail.self, from: detailData)
        check("memory_detail_decode", decodedDetail?.entries.first?.entryId == "mem_1" && decodedDetail?.entries.first?.locked == false)
        let newContentData = Data(#"{"name":"新版","persona":"p","tone":"","goals":[],"business_rules":[]}"#.utf8)
        let decodedContent = try? JSONDecoder().decode(BrainHistoryVersionContent.self, from: newContentData)
        check("history_content_business_rules", decodedContent?.rules?.isEmpty == true && decodedContent?.goals?.isEmpty == true)
    }

    // 1b. Connector models, validation, read-only tool review, status mapping and AgentLibrary decoding
    do {
        check("connector_validate_ok_gateway", ConnectorLogic.validate(kind: .readonlyGateway, name: " 华东店订单 ", endpoint: "https://api.example.com", merchant: "east_1").isEmpty)
        check("connector_validate_ok_loopback", ConnectorLogic.validate(kind: .readonlyGateway, name: "本地", endpoint: "http://127.0.0.1:8080", merchant: "east").isEmpty)
        check("connector_validate_rejects_http_remote", !ConnectorLogic.validate(kind: .readonlyGateway, name: "x", endpoint: "http://api.example.com", merchant: "east").isEmpty)
        check("connector_validate_rejects_gateway_path", !ConnectorLogic.validate(kind: .readonlyGateway, name: "x", endpoint: "https://api.example.com/v1", merchant: "east").isEmpty)
        check("connector_validate_allows_mcp_path", ConnectorLogic.validate(kind: .mcp, name: "MCP", endpoint: "https://host.example/mcp", merchant: "").isEmpty)
        check("connector_validate_rejects_query_fragment", !ConnectorLogic.validate(kind: .mcp, name: "MCP", endpoint: "https://host.example/mcp?x=1", merchant: "").isEmpty && !ConnectorLogic.validate(kind: .mcp, name: "MCP", endpoint: "https://host.example/mcp#frag", merchant: "").isEmpty)
        check("connector_validate_rejects_userinfo", !ConnectorLogic.validate(kind: .mcp, name: "MCP", endpoint: "https://user:pw@host.example/mcp", merchant: "").isEmpty)
        check("connector_validate_rejects_loopback_without_port", !ConnectorLogic.validate(kind: .mcp, name: "MCP", endpoint: "http://127.0.0.1/mcp", merchant: "").isEmpty)
        check("connector_validate_rejects_long_name", !ConnectorLogic.validate(kind: .mcp, name: String(repeating: "a", count: 65), endpoint: "https://host.example/mcp", merchant: "").isEmpty)
        check("connector_validate_requires_merchant_for_gateway", ConnectorLogic.validate(kind: .readonlyGateway, name: "店", endpoint: "https://api.example.com", merchant: "").contains { $0.field == "merchant" && $0.code == "invalid_merchant" })
        check("connector_validate_bad_merchant_chars", !ConnectorLogic.validate(kind: .readonlyGateway, name: "店", endpoint: "https://api.example.com", merchant: "east 店").isEmpty)
        let fieldErrors = ConnectorLogic.validate(kind: .mcp, name: "", endpoint: "ftp://x", merchant: "east")
        check("connector_validate_field_codes", fieldErrors.map { $0.field } == ["name", "endpoint"] && fieldErrors.first?.code == "invalid_name")
        check("connector_field_messages", ConnectorLogic.fieldMessage(field: "endpoint", code: "invalid_endpoint", kind: .mcp).contains("HTTPS") && ConnectorLogic.fieldMessage(field: "merchant", code: "invalid_merchant", kind: .readonlyGateway).contains("ASCII"))

        check("connector_error_mapping", ConnectorLogic.errorMessage(code: "credential_required") == "尚未配置访问令牌" &&
              ConnectorLogic.errorMessage(code: "authorization_required") == "授权已失效，请重新配置令牌" &&
              ConnectorLogic.errorMessage(code: "connection_failed") == "无法连接服务，请检查地址与网络" &&
              ConnectorLogic.errorMessage(code: "connection_timeout") == "连接超时，请稍后重试" &&
              ConnectorLogic.errorMessage(code: "protocol_unsupported").contains("协议不受支持") &&
              ConnectorLogic.errorMessage(code: "response_invalid").contains("无法识别") &&
              ConnectorLogic.errorMessage(code: "tool_not_approved").contains("尚未批准") &&
              ConnectorLogic.errorMessage(code: "stale_tool") == "工具定义已变化，请重新审核" &&
              ConnectorLogic.errorMessage(code: "immutable_endpoint").contains("不可修改"))
        check("connector_error_mapping_new_codes", ConnectorLogic.errorMessage(code: "connection_denied").contains("拒绝") && ConnectorLogic.errorMessage(code: "limit_reached").contains("上限") && ConnectorLogic.errorMessage(code: "tool_input_invalid").contains("8KB") && ConnectorLogic.errorMessage(code: "connection_required").contains("连接") && ConnectorLogic.errorMessage(code: "revision_conflict").contains("其他窗口") && ConnectorLogic.errorMessage(code: "not_found").contains("不存在"))
        check("connector_error_unknown_code", ConnectorLogic.errorMessage(code: "mystery").contains("操作失败"))
        check("connector_error_mcp_error", ConnectorLogic.isConnectorErrorCode("mcp_error") && ConnectorLogic.errorMessage(code: "mcp_error") == "无法连接服务，请检查地址与网络" && !ConnectorLogic.errorMessage(code: "mcp_error").contains("mcp_error"))
        check("connector_validate_gateway_name_fallback", ConnectorLogic.validate(kind: .readonlyGateway, name: "  ", endpoint: "https://api.example.com", merchant: "east").isEmpty && ConnectorLogic.validate(kind: .mcp, name: "  ", endpoint: "https://host.example/mcp", merchant: "").contains { $0.field == "name" })

        check("connector_status_mapping", ConnectorStatus(raw: "unverified").title == "未测试" && ConnectorStatus(raw: "connected").title == "已连接" && ConnectorStatus(raw: "failed").title == "连接失败" && ConnectorStatus(raw: "needs_authorization").title == "需重新授权")
        check("connector_status_theme", ConnectorStatus(raw: "unverified").theme == .inactive && ConnectorStatus(raw: "connected").theme == .normal && ConnectorStatus(raw: "failed").theme == .error && ConnectorStatus(raw: "needs_authorization").theme == .warning)
        let statusConnections = [
            ConnectorInstance(id: "c1", kind: "readonly_gateway", name: "网关", endpoint: "https://api.example.com", merchant: "east", auth: "bearer", keychainService: "Wbot.ReadOnly", status: "connected", statusMessage: "", lastCheckedAt: nil, protocolVersion: nil, serverName: nil, tools: [], isLegacy: false),
            ConnectorInstance(id: "c2", kind: "mcp", name: "MCP", endpoint: "https://host.example/mcp", merchant: nil, auth: "bearer", keychainService: "Wbot.MCP", status: "unverified", statusMessage: "", lastCheckedAt: nil, protocolVersion: nil, serverName: nil, tools: [], isLegacy: false),
            ConnectorInstance(id: "c3", kind: "mcp", name: "坏", endpoint: "https://bad.example/mcp", merchant: nil, auth: "bearer", keychainService: "Wbot.MCP", status: "failed", statusMessage: "connection_timeout", lastCheckedAt: nil, protocolVersion: nil, serverName: nil, tools: [], isLegacy: false),
            ConnectorInstance(id: "c4", kind: "mcp", name: "过期", endpoint: "https://exp.example/mcp", merchant: nil, auth: "bearer", keychainService: "Wbot.MCP", status: "needs_authorization", statusMessage: "", lastCheckedAt: nil, protocolVersion: nil, serverName: nil, tools: [], isLegacy: false),
        ]
        check("connector_filter_counts", ConnectorLogic.filter(statusConnections, by: .all).count == 4 &&
              ConnectorLogic.filter(statusConnections, by: .connected).map { $0.id } == ["c1"] &&
              ConnectorLogic.filter(statusConnections, by: .pending).map { $0.id } == ["c2", "c4"] &&
              ConnectorLogic.filter(statusConnections, by: .failed).map { $0.id } == ["c3"])
        check("connector_status_detail", statusConnections[2].statusDetail == "连接超时，请稍后重试" && statusConnections[3].statusDetail == "授权已失效，请重新配置令牌" && statusConnections[0].statusDetail.isEmpty)
        check("connector_gateway_summary", ConnectorLogic.summary(for: statusConnections[0]) == "只读服务能力")
        let fixedConnectorCopyKeys: [L10nKey] = [
            .connectorSubtitle, .connectorEmptyDesc, .connectorKindGatewayFull,
            .connectorKindGatewayDesc, .connectorGatewayOps,
            .connectorConfirmDisconnectBody, .connectorDoneDescGateway,
            .connectorNamePlaceholder
        ]
        let forbiddenConnectorCopy = [
            "订单与物流", "订单查询、物流追踪", "订单查询", "物流追踪", "订单",
            "orders and shipping", "orders & shipping",
            "order status, shipment tracking", "order status or shipment tracking"
        ]
        check("connector_fixed_copy_no_order_or_shipping", AppLanguage.allCases.allSatisfy { language in
            fixedConnectorCopyKeys.allSatisfy { key in
                let text = L10n.text(key, in: language)
                return !forbiddenConnectorCopy.contains { text.contains($0) }
            }
        }, "fixed connector copy still contains order/shipping wording")
        check("connector_fixed_copy_new_wording",
              L10n.text(.connectorKindGatewayFull, in: .zh) == "内置只读网关" &&
              L10n.text(.connectorKindGatewayDesc, in: .zh) == "连接只读服务网关，可用能力由网关或服务端适配器定义。所有请求只读，仅用于已核验的私聊。" &&
              L10n.text(.connectorGatewayOps, in: .zh) == "只读服务能力" &&
              L10n.text(.connectorDoneDescGateway, in: .zh).contains("为需要使用它的技能启用并发布后生效") &&
              L10n.text(.connectorSubtitle, in: .zh) == "连接外部服务，为智能体提供受控的只读能力。支持内置只读网关和远程 MCP 服务。" &&
              !L10n.text(.connectorConfirmDisconnectBody, in: .zh).contains("订单") &&
              !L10n.text(.connectorConfirmDisconnectBody, in: .en).contains("order") &&
              L10n.text(.connectorKindGatewayFull, in: .en) == "Built-in read-only gateway")
        check("connector_mcp_summary_empty", ConnectorLogic.summary(for: statusConnections[1]) == "尚未发现工具")

        let toolsJSON = #"""
        [
          {"name":"orders.read","title":"查询订单","description":"读取订单","digest":"d1","input_schema":{"type":"object","properties":{"order_ref":{"type":"string"}},"required":["order_ref"]},"read_only":true,"destructive":false,"status":"pending","reason":""},
          {"name":"orders.cancel","title":"取消订单","description":"写操作","digest":"d2","input_schema":{"type":"object"},"read_only":false,"destructive":true,"status":"pending","reason":"write"},
          {"name":"debug.exec","title":"执行","description":"副作用","digest":"d3","input_schema":{"type":"object"},"read_only":true,"destructive":true,"status":"unavailable","reason":"unsafe"}
        ]
        """#
        let decodedTools = try! JSONDecoder().decode([ConnectorTool].self, from: Data(toolsJSON.utf8))
        check("connector_tool_decode", decodedTools.count == 3 && decodedTools[0].name == "orders.read" && decodedTools[0].readOnly && !decodedTools[0].destructive && decodedTools[1].destructive && !decodedTools[1].readOnly)
        check("connector_tool_selectable", ConnectorLogic.isSelectableTool(decodedTools[0]) && !ConnectorLogic.isSelectableTool(decodedTools[1]) && !ConnectorLogic.isSelectableTool(decodedTools[2]) && ConnectorLogic.selectableTools(decodedTools).map { $0.name } == ["orders.read"])
        check("connector_tool_params", ConnectorLogic.parameterSummary(decodedTools[0].inputSchema) == "参数：order_ref* (string)" && ConnectorLogic.parameterSummary(AnyCodable(["type": "object"])) == "无需参数")
        check("connector_approval_payload", ConnectorLogic.approvalPayload(tools: decodedTools, selectedDigests: ["d1", "d2", "d3"]).count == 1 && ConnectorLogic.approvalPayload(tools: decodedTools, selectedDigests: ["d1"]).first?["name"] == "orders.read" && ConnectorLogic.approvalPayload(tools: decodedTools, selectedDigests: ["d1"]).first?["digest"] == "d1")
        let changedTools = [ConnectorTool(name: "orders.read", title: "查询订单", description: "读取订单", digest: "d1-new", inputSchema: nil, readOnly: true, destructive: false, status: "pending", reason: "")]
        check("connector_digest_change_stale_selection", ConnectorLogic.staleSelection(tools: changedTools, selectedDigests: ["d1"]) && ConnectorLogic.approvalPayload(tools: changedTools, selectedDigests: ["d1"]).isEmpty)
        var approvedOld = decodedTools
        approvedOld[0] = ConnectorTool(name: "orders.read", title: "查询订单", description: "读取订单", digest: "d1", inputSchema: nil, readOnly: true, destructive: false, status: "approved", reason: "")
        check("connector_digest_change_detected", ConnectorLogic.changedTools(previous: approvedOld, current: changedTools) == ["orders.read"])
        check("connector_digest_unchanged", ConnectorLogic.changedTools(previous: approvedOld, current: approvedOld).isEmpty)
        check("connector_approved_summary", ConnectorLogic.summary(for: ConnectorInstance(id: "c5", kind: "mcp", name: "MCP", endpoint: "https://host.example/mcp", merchant: nil, auth: "bearer", keychainService: "Wbot.MCP", status: "connected", statusMessage: "", lastCheckedAt: nil, protocolVersion: "2025-11-25", serverName: "demo", tools: approvedOld, isLegacy: false)) == "已批准 1 项只读工具")
        check("connector_pending_summary", ConnectorLogic.summary(for: ConnectorInstance(id: "c6", kind: "mcp", name: "MCP", endpoint: "https://host.example/mcp", merchant: nil, auth: "bearer", keychainService: "Wbot.MCP", status: "connected", statusMessage: "", lastCheckedAt: nil, protocolVersion: nil, serverName: nil, tools: decodedTools, isLegacy: false)) == "待审核 2 项工具")

        if case .success(let args) = ConnectorLogic.parseArguments("{\"order_ref\":\"10286\"}") {
            check("connector_args_parse", args["order_ref"] as? String == "10286")
        } else { check("connector_args_parse", false) }
        if case .failure(let err) = ConnectorLogic.parseArguments("[]") { check("connector_args_array_rejected", err == .notObject) } else { check("connector_args_array_rejected", false) }
        if case .failure(let err) = ConnectorLogic.parseArguments("not json") { check("connector_args_invalid_json", err == .invalidJSON) } else { check("connector_args_invalid_json", false) }
        if case .failure(let err) = ConnectorLogic.parseArguments("") { check("connector_args_empty", err == .empty) } else { check("connector_args_empty", false) }
        if case .failure(let err) = ConnectorLogic.parseArguments("{\"x\":\"" + String(repeating: "a", count: 9000) + "\"}") { check("connector_args_too_large", err == .tooLarge) } else { check("connector_args_too_large", false) }
        check("connector_args_messages", ConnectorLogic.argumentErrorMessage(.invalidJSON) == "参数必须是 JSON 对象，例如 {}。" && ConnectorLogic.argumentErrorMessage(.tooLarge) == "参数不能超过 8KB。")
        check("connector_keychain_mapping", ConnectorKind.readonlyGateway.keychainService == "Wbot.ReadOnly" && ConnectorKind.mcp.keychainService == "Wbot.MCP" && KeychainStore.service(for: .mcp) == "Wbot.MCP")
        check("connector_auth_default", ConnectorLogic.defaultAuth(endpoint: "http://127.0.0.1:8080") == "none" && ConnectorLogic.defaultAuth(endpoint: "https://api.example.com") == "bearer")

        let unifiedJSON = #"""
        {"account_id":"acct","selection":{"skills":["s2"],"connection":"conn-mcp"},"catalog":{"generation":7,"disabled":[],"connection":{"id":"conn-gw","merchant":"east","endpoint":"https://api.example.com/"},"connections":[
          {"id":"conn-gw","kind":"readonly_gateway","name":"华东店订单","endpoint":"https://api.example.com/","merchant":"east","auth":"bearer","keychain_service":"Wbot.ReadOnly","status":"connected","status_message":"","last_checked_at":1700000000,"protocol_version":null,"server_name":null,"tools":[]},
          {"id":"conn-mcp","kind":"mcp","name":"物流 MCP","endpoint":"https://mcp.example.com/mcp","merchant":null,"auth":"bearer","keychain_service":"Wbot.MCP","status":"unverified","status_message":"","last_checked_at":null,"protocol_version":"2025-11-25","server_name":"shipping","tools":[{"name":"track","title":"物流追踪","description":"查物流","digest":"s1","input_schema":{"type":"object"},"read_only":true,"destructive":false,"status":"pending","reason":""}]}
        ],"skills":[{"name":"return-guide","digest":"s2","body":"","version":"1.0.0","operation":"knowledge.read","triggers":["退货"],"description":""}]}}
        """#
        if let unified = try? JSONDecoder().decode(AgentLibrary.self, from: Data(unifiedJSON.utf8)) {
            check("connector_catalog_connections", unified.catalog.connections.count == 2 && unified.catalog.connections[0].kind == "readonly_gateway" && unified.catalog.connections[1].kindValue == .mcp && unified.catalog.connections[1].name == "物流 MCP" && unified.catalog.connections[1].statusValue == .unverified)
            check("connector_catalog_compat_connection", unified.catalog.connection?.id == "conn-gw")
            check("connector_catalog_selection", unified.selection.connection == "conn-mcp" && unified.selection.skills == ["s2"])
            check("connector_catalog_tools", unified.catalog.connections[1].tools.first?.readOnly == true && unified.catalog.connections[1].tools.first?.status == "pending")
            check("connector_catalog_server_meta", unified.catalog.connections[1].serverMeta.contains("2025-11-25") && unified.catalog.connections[1].serverMeta.contains("shipping"))
        } else { check("connector_catalog_connections", false, "unified catalog decode failed") }
        let legacyJSON = #"{"account_id":"acct","selection":{"skills":["s2"]},"catalog":{"generation":1,"disabled":[],"connection":{"id":"conn-1","merchant":"east","endpoint":"https://api.example.com/"},"skills":[{"name":"return-guide","digest":"s2","body":"","version":"1.0.0","operation":"knowledge.read","triggers":["退货"],"description":""}]}}"#
        if let legacy = try? JSONDecoder().decode(AgentLibrary.self, from: Data(legacyJSON.utf8)) {
            check("connector_catalog_legacy_decode", legacy.catalog.connections.count == 1 && legacy.catalog.connections[0].id == "conn-1" && legacy.catalog.connections[0].name == "east" && legacy.catalog.connections[0].statusValue == .connected && legacy.catalog.connections[0].isLegacy)
            check("connector_catalog_legacy_selection_default", legacy.selection.connection == nil && legacy.selection.skills == ["s2"])
        } else { check("connector_catalog_legacy_decode", false, "legacy catalog decode failed") }
        let oldShapeJSON = #"{"account_id":"fixture","selection":{"skills":["s2"]},"catalog":{"generation":1,"disabled":[],"skills":[{"name":"return-guide","digest":"s2","body":"","version":"1.0.0","operation":"knowledge.read","triggers":["退货"],"description":""}]}}"#
        if let oldShape = try? JSONDecoder().decode(AgentLibrary.self, from: Data(oldShapeJSON.utf8)) {
            check("connector_catalog_missing_connections", oldShape.catalog.connections.isEmpty && oldShape.selection.skills == ["s2"])
        } else { check("connector_catalog_missing_connections", false) }
    }

    print("=== Running Brain UI & Provenance Selftests ===")

    // 1. Data Model & JSON Roundtrip
    do {
        let budget = BrainContextBudget(maxInputBytes: 49152, knowledgeBytes: 16384, historyBytes: 16384, overflow: "truncate_tail")
        check("budget_defaults", budget.maxInputBytes == 49152 && budget.overflow == "truncate_tail")

        var unreadableMap: [String: String] = [:]
        unreadableMap["unsupported_type"] = "抱歉，暂不支持此类文件"
        let templates = BrainTemplates(
            greeting: "您好！",
            insufficientInformation: "请提供更多信息",
            unreadable: unreadableMap,
            unreadableMissingLabels: nil,
            unreadableManyItems: nil
        )
        check("templates_reasons_coverage", templates.allReasonsCoverage.count == 8)
        check("templates_greeting", templates.greeting == "您好！")
    }

    // 2. Brain List & Role Entry Parsing (Draft vs Active separation)
    do {
        let jsonStr = """
        {
            "generation": 10,
            "execution_mode": "managed",
            "roles": [
                {
                    "role_id": "role_sales",
                    "draft_revision_id": "rev_4",
                    "active_revision_id": "rev_3",
                    "name": "售后助手",
                    "archived": false,
                    "active_binding_count": 1
                },
                {
                    "role_id": "role_migrated",
                    "draft_revision_id": "rev_1",
                    "name": "从旧版迁移",
                    "archived": false,
                    "active_binding_count": 0
                }
            ],
            "active": {
                "default": { "role_id": "role_sales", "revision_id": "rev_3" },
                "overrides": []
            },
            "draft": {
                "default": { "role_id": "role_sales", "revision_id": "rev_4" },
                "overrides": []
            },
            "model_summary": {
                "mode": "external",
                "timeout_seconds": 120
            }
        }
        """
        guard let payload = try? BrainPageLogic.parseBrainList(jsonString: jsonStr) else {
            check("brain_list_parse", false, "Failed to parse brain list JSON")
            return 1
        }
        check("brain_list_parse", payload.generation == 10)
        check("execution_mode_managed", payload.executionMode == "managed")
        check("roles_count", payload.roles.count == 2)
        
        let salesRole = payload.roles[0]
        check("sales_role_draft_rev", salesRole.draftRevisionId == "rev_4")
        check("sales_role_active_rev", salesRole.activeRevisionId == "rev_3")
        check("sales_role_draft_vs_active_different", salesRole.hasDraftChanges == true)
        
        let migratedRole = payload.roles[1]
        check("migrated_role_origin_detect", BrainPageLogic.isMigratedRole(migratedRole))

        // 验证旧结构缺字段时向后兼容：status 默认 unavailable
        check("brain_list_legacy_shape_status", payload.allowlistContactsStatus == "unavailable")
        check("brain_list_legacy_shape_contacts_empty", payload.allowlistContacts.isEmpty)
        check("brain_list_legacy_account_unknown", payload.accountId == nil)

        // 验证新结构包含权威白名单投影：
        let modernListJson = """
        {
            "account_id": "wxid_current_fixture",
            "generation": 11,
            "execution_mode": "managed",
            "roles": [],
            "allowlist_contacts": [
                { "contact_id": "c_zhangsan", "display_name": "张三真实名", "chat_kind": "private" }
            ],
            "allowlist_contacts_status": "ready",
            "allowlist_contacts_error": null
        }
        """
        if let modernPayload = try? BrainPageLogic.parseBrainList(jsonString: modernListJson) {
            check("brain_list_authoritative_account", modernPayload.accountId == "wxid_current_fixture")
            check("brain_list_modern_shape_status", modernPayload.allowlistContactsStatus == "ready")
            check("brain_list_modern_shape_contacts_count", modernPayload.allowlistContacts.count == 1)
            check("brain_list_modern_shape_contact_id", modernPayload.allowlistContacts[0].contactId == "c_zhangsan")
        }
    }

    // 3. CAS Conflict Handling: preserve user input on generation mismatch
    do {
        let localDraft = BrainRoleRevision(
            roleId: "role_sales",
            revisionId: "rev_4",
            name: "售后助手（用户编辑中）",
            persona: "专业认真的售后客服人员",
            goals: ["解决客户退换货问题"],
            tone: "热情、耐心",
            businessRules: ["退货需要提供运单号"],
            modelRef: "config.model_config"
        )
        // 模拟并发冲突响应：expected_generation mismatch
        let conflictResponse = BrainControlResponse<String>(
            ok: false,
            error: BrainControlError(code: "conflict", message: "expected_generation mismatch: expected 10, actual 11", retryable: false)
        )
        let handled = BrainPageLogic.handleSaveConflict(localDraft: localDraft, error: conflictResponse.error!)
        check("cas_conflict_preserves_local_name", handled.preservedDraft.name == "售后助手（用户编辑中）")
        check("cas_conflict_reports_error", handled.errorMessage.contains("expected_generation mismatch"))
    }

    // 4. Role Copy and Archive Validation
    do {
        let original = BrainRoleRevision(
            roleId: "role_source",
            revisionId: "rev_1",
            name: "源角色",
            persona: "源客服",
            goals: [],
            tone: "礼貌",
            businessRules: [],
            modelRef: "config.model_config"
        )
        let copied = BrainPageLogic.prepareRoleCopy(from: original, newRoleId: "role_copy_123", newName: "源角色 (副本)")
        check("copy_role_new_id", copied.roleId == "role_copy_123")
        check("copy_role_parent_rev", copied.parentRevisionId == "rev_1")
        check("copy_role_name", copied.name == "源角色 (副本)")

        // 归档校验：若 active_binding_count > 0，禁止归档
        let inUseEntry = BrainRoleEntry(
            roleId: "role_source",
            draftRevisionId: "rev_1",
            activeRevisionId: "rev_1",
            name: "源角色",
            archived: false,
            activeBindingCount: 1
        )
        let canArchive = BrainPageLogic.canArchiveRole(inUseEntry)
        check("in_use_role_cannot_archive", canArchive == false)
    }

    // 5. Knowledge Management: fixed refs & Markdown text handling
    do {
        let k1 = BrainKnowledgeRevision(
            knowledgeId: "kn_faq",
            revisionId: "rev_k1",
            title: "退换货说明",
            text: "# 退换货指南\n7天无理由退货...",
            sourceLabel: "faq.md",
            contentSha256: "aabbcc112233"
        )
        var role = BrainRoleRevision(
            roleId: "role_1",
            revisionId: "rev_1",
            name: "测试角色",
            persona: "人设",
            goals: [],
            tone: "自然",
            businessRules: [],
            modelRef: "config.model_config"
        )
        check("role_knowledge_empty", role.knowledgeRefs.isEmpty)
        role.addKnowledgeRef(from: k1)
        check("role_knowledge_ref_added", role.knowledgeRefs.count == 1)
        check("role_knowledge_ref_fixed_sha", role.knowledgeRefs[0].contentSha256 == "aabbcc112233")
    }

    // 6. Synthetic Preview (assemble_only): marked as uncalled model, no real message sent
    do {
        let previewJson = """
        {
            "preview_id": "prev_123",
            "snapshot_id": "snap_999",
            "snapshot": {
                "assembly_sha256": "sha_snap_456",
                "system_constraints": "系统约束：不可虚构事实...",
                "persona": "售后助手",
                "knowledge": ["退换货指南"],
                "input_text": "我要退货",
                "budget": {
                    "original_bytes": 1024,
                    "included_bytes": 1024,
                    "truncated": false
                }
            },
            "decision": null,
            "cost": {
                "incurred": false,
                "note": "未调用模型，仅组装预览"
            }
        }
        """
        guard let preview = try? BrainPageLogic.parsePreviewResult(jsonString: previewJson) else {
            check("parse_preview_result", false, "Failed to parse preview json")
            return 1
        }
        check("preview_decision_null", preview.decision == nil)
        check("preview_cost_incurred_false", preview.costIncurred == false)
        check("preview_marked_uncalled_model", preview.costNote.contains("未调用模型"))
        check("preview_budget_not_truncated", preview.budgetTruncated == false)
    }

    // 7. Binding Management: Single source from allowlist
    do {
        let allowlist = [
            ["recipient": "张三", "kind": "private"],
            ["recipient": "技术交流群", "kind": "group"]
        ]
        let bindings = BrainBindingSet(
            defaultRef: BrainRoleRef(roleId: "role_sales", revisionId: "rev_3"),
            overrides: [
                BrainOverride(contactId: "技术交流群", chatKind: "group", roleId: "role_group_helper", revisionId: "rev_1")
            ]
        )
        check("binding_default_role", bindings.defaultRef?.roleId == "role_sales")
        check("binding_override_count", bindings.overrides.count == 1)
        // 校验 Override 的 contactId 是否在 allowlist 中
        let valid = BrainPageLogic.validateOverridesAgainstAllowlist(overrides: bindings.overrides, allowlist: allowlist)
        check("binding_override_allowlist_valid", valid)

        // 7.2 绑定草稿管理与白名单唯一来源校验 (RED 阶段)
        let whiteListContacts = [
            BrainAllowlistContact(contactId: "c_contract", displayName: "契约联系人", chatKind: "private"),
            BrainAllowlistContact(contactId: "c_group_tech", displayName: "技术交流群", chatKind: "group")
        ]
        var draftBindings = bindings
        
        // 变更默认角色
        let updatedDraft = BrainPageLogic.setDefaultRole(in: draftBindings, roleId: "role_group_helper", revisionId: "rev_1")
        check("draft_bindings_update_default", updatedDraft.defaultRef?.roleId == "role_group_helper")

        // 新增覆盖：必须源自白名单，不凭姓名构造ID，不扩allowlist
        let addRes = BrainPageLogic.addOverride(
            to: updatedDraft,
            contact: whiteListContacts[0],
            roleId: "role_sales",
            revisionId: "rev_3",
            allowlist: whiteListContacts
        )
        switch addRes {
        case .success(let b):
            draftBindings = b
            check("draft_bindings_add_override_success", draftBindings.overrides.contains(where: { $0.contactId == "c_contract" }))
        case .failure(let err):
            check("draft_bindings_add_override_success", false, "Failed to add override: \(err)")
        }

        // 重复添加同一 contact_id 必须拒绝
        let dupRes = BrainPageLogic.addOverride(
            to: draftBindings,
            contact: whiteListContacts[0],
            roleId: "role_sales",
            revisionId: "rev_3",
            allowlist: whiteListContacts
        )
        switch dupRes {
        case .success:
            check("draft_bindings_reject_duplicate_contact", false, "Should reject duplicate override for same contact")
        case .failure(let err):
            check("draft_bindings_reject_duplicate_contact", err == .duplicateContact)
        }

        // 未授权的非法 contact_id 必须拒绝
        let illegalContact = BrainAllowlistContact(contactId: "illegal_contact_666", displayName: "非法用户", chatKind: "private")
        let illegalRes = BrainPageLogic.addOverride(
            to: draftBindings,
            contact: illegalContact,
            roleId: "role_sales",
            revisionId: "rev_3",
            allowlist: whiteListContacts
        )
        switch illegalRes {
        case .success:
            check("draft_bindings_reject_unauthorized_contact", false, "Should reject unauthorized contact not in allowlist")
        case .failure(let err):
            check("draft_bindings_reject_unauthorized_contact", err == .notInAllowlist)
        }

        // 编辑已有覆盖
        let updateRes = BrainPageLogic.updateOverride(
            in: draftBindings,
            contactId: "c_contract",
            newRoleId: "role_group_helper",
            newRevisionId: "rev_1"
        )
        switch updateRes {
        case .success(let b):
            draftBindings = b
            let updatedItem = draftBindings.overrides.first(where: { $0.contactId == "c_contract" })
            check("draft_bindings_update_override", updatedItem?.roleId == "role_group_helper")
        case .failure(let err):
            check("draft_bindings_update_override", false, "Failed to update override: \(err)")
        }

        // 删除覆盖
        let delRes = BrainPageLogic.deleteOverride(from: draftBindings, contactId: "c_contract")
        check("draft_bindings_delete_override", !delRes.overrides.contains(where: { $0.contactId == "c_contract" }))

        // CAS 保存绑定冲突处理：保留用户未提交的草稿与未保存输入，冲突不覆盖
        let bindingsConflictHandled = BrainPageLogic.handleBindingsConflict(
            localDraft: draftBindings,
            error: BrainControlError(code: "revision_conflict", message: "expected_generation mismatch: expected 12, actual 13")
        )
        check("bindings_cas_preserves_local_draft", bindingsConflictHandled.preservedBindings.defaultRef?.roleId == "role_group_helper")
        check("bindings_cas_reports_conflict_message", bindingsConflictHandled.errorMessage.contains("expected_generation mismatch"))
    }

    // 8. Turn Provenance: Old records show legacy unrecorded, new records show phases
    do {
        // Case A: 旧版记录 (provenance: null)
        let legacyDetail = BrainTurnDetail(
            turnId: "turn_legacy_1",
            contactId: "李四",
            snapshotId: nil,
            snapshot: nil,
            decision: ["action": AnyCodable("send"), "text": AnyCodable("你好")],
            model: nil,
            sendKey: "k_legacy",
            execution: ["phase": AnyCodable("triggered")]
        )
        check("legacy_provenance_null", legacyDetail.hasProvenance == false)
        check("legacy_display_text", legacyDetail.provenanceDisplayText == "旧版未记录")

        // Case B: 新版包含完整 provenance 记录
        let modernDetail = BrainTurnDetail(
            turnId: "turn_new_2",
            contactId: "张三",
            snapshotId: "snap_101",
            snapshot: [
                "assembly_sha256": AnyCodable("sha_abc"),
                "role_id": AnyCodable("role_sales"),
                "revision_id": AnyCodable("rev_3")
            ],
            decision: ["action": AnyCodable("send"), "text": AnyCodable("运单号已收到，马上为您办理")],
            model: ["provider": AnyCodable("mock"), "model": AnyCodable("gpt-4o")],
            sendKey: "k_101",
            execution: [
                "phase": AnyCodable("sent"),
                "delivery": AnyCodable("echo_observed")
            ]
        )
        check("modern_provenance_present", modernDetail.hasProvenance == true)
        check("modern_role_id", modernDetail.roleId == "role_sales")
        check("modern_phase_labels", modernDetail.phaseLabels.contains("己方回显"))
    }

    // 9. Shell Navigation & Page Selection
    do {
        let shell = ShellViewController()
        let dummy1 = NSViewController()
        let dummy2 = NSViewController()
        let dummy3 = NSViewController()
        // macOS 12 tries to load a nib for a plain NSViewController without a view.
        for page in [dummy1, dummy2, dummy3] { page.view = NSView() }
        shell.register(page: dummy1, id: "overview", title: "总览")
        shell.register(page: dummy2, id: "brain", title: L10n.t(.termPersona))
        shell.register(page: dummy3, id: "mcp", title: "MCP")
        
        check("shell_page_count", shell.numberOfRows(in: NSTableView()) == 3)
        shell.selectPage(id: "brain")
        // 验证 selectPage(id:) 不崩溃且正常工作
        check("shell_select_page_by_id", true)
    }

    // 10. McpPage Navigation Pointer Check
    do {
        let pointerText = McpPageLogic.brainPagePointerText()
        check("mcp_page_has_brain_pointer", pointerText.contains("智能体"))
    }

    // 11. Isolated UI Fixture View Loading & Controller Hierarchy Verification
    do {
        let mockExecutor: BrainClient.CommandExecutor = { cmd, args, timeout in
            if args.contains("brain-list") {
                let mockJson = """
                {"ok":true,"data":{"generation":1,"execution_mode":"managed","roles":[],"active":null,"draft":null,"model_summary":{"mode":"builtin"}}}
                """
                return ControlRun(status: 0, output: mockJson.data(using: .utf8)!, timedOut: false)
            }
            return ControlRun(status: 0, output: Data(), timedOut: false)
        }
        let mockClient = BrainClient(configPath: "/tmp/mock_config.json", executor: mockExecutor)
        let dummyContext = StatusPanelController(worker: SocketWorker())
        let brainController = BrainPageController(context: dummyContext, client: mockClient)
        
        let view = brainController.view
        check("isolated_ui_view_loaded", view.subviews.count > 0)
        check("isolated_ui_view_size", view.frame.width == 720 && view.frame.height == 760)
        check("isolated_ui_table_configured", brainController.numberOfRows(in: NSTableView()) == 0)

        let samplePayload = BrainListPayload(generation: 1, executionMode: "managed", roles: [], active: nil, draft: nil, modelSummary: nil, accountId: "test_acct_888")
        brainController.updateUIWithListForTest(samplePayload)
        check("account_label_contains_account", brainController.accountLabel.stringValue.contains("账号"), "Expected 账号 but got: \(brainController.accountLabel.stringValue)")
        check("account_label_not_contains_current_account", !brainController.accountLabel.stringValue.contains("当前账号"), "Must not contain 当前账号")
    }

    // 12. Offscreen Opaque PNG Rendering & Visual Layout Checks with Rich Synthetic Fixtures
    do {
        let fixtureDir = URL(fileURLWithPath: "target/brain_ui_fixtures")
        try? FileManager.default.createDirectory(at: fixtureDir, withIntermediateDirectories: true)
        
        func renderOpaquePNG(view: NSView, size: NSSize, outputURL: URL, beforeCapture: (() -> Void)? = nil) -> Bool {
            let window = NSWindow(
                contentRect: NSRect(origin: .zero, size: size),
                styleMask: [.titled, .closable],
                backing: .buffered,
                defer: false
            )
            window.appearance = NSAppearance(named: .aqua)
            window.backgroundColor = NSColor(calibratedRed: 0.95, green: 0.95, blue: 0.96, alpha: 1.0)
            window.isOpaque = true
            window.contentView = view
            view.frame = NSRect(origin: .zero, size: size)
            view.layoutSubtreeIfNeeded()
            window.display()
            beforeCapture?()

            guard let rep = NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: Int(size.width),
                pixelsHigh: Int(size.height),
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            ) else {
                return false
            }

            NSGraphicsContext.saveGraphicsState()
            guard let context = NSGraphicsContext(bitmapImageRep: rep) else {
                NSGraphicsContext.restoreGraphicsState()
                return false
            }
            NSGraphicsContext.current = context

            // 1. 显式填充不透明系统浅色窗体底色，彻底杜绝黑底/透明背景
            NSColor(calibratedRed: 0.95, green: 0.95, blue: 0.96, alpha: 1.0).setFill()
            NSRect(origin: .zero, size: size).fill()

            // 2. 缓存绘制视图到位图
            view.cacheDisplay(in: NSRect(origin: .zero, size: size), to: rep)
            context.flushGraphics()
            NSGraphicsContext.restoreGraphicsState()

            guard let png = rep.representation(using: .png, properties: [:]) else {
                return false
            }
            do {
                try png.write(to: outputURL)
                return true
            } catch {
                return false
            }
        }

        let compact = ShellViewController()
        _ = compact.view
        let icons = ["overview","sessions","contacts","brain","skills","connectors","model","mcp","settings","logs","update"]
        for id in icons {
            let page = NSViewController()
            page.view = NSView()
            compact.register(page: page, id: id, title: id == "brain" ? L10n.t(.termPersona) : id)
        }
        compact.selectPage(id: "brain")
        let compactOK = renderOpaquePNG(view: compact.view, size: NSSize(width:900,height:640),
                                        outputURL: fixtureDir.appendingPathComponent("sidebar-compact.png"))
        func navViews(_ v: NSView) -> [NSView] { [v] + v.subviews.flatMap(navViews) }
        let symbols = navViews(compact.view).compactMap { $0 as? NSImageView }.filter { $0.identifier?.rawValue.hasPrefix("navigation.") == true }
        check("compact_sidebar_visible", compactOK && compact.isSidebarCollapsed && symbols.count == icons.count &&
              symbols.allSatisfy { image in
                  let r = image.convert(image.bounds, to: compact.view)
                  return image.image?.isValid == true && r.width >= 15 && abs(r.midX - 28) <= 2 &&
                      image.visibleRect.width >= 15
              }, "icons \(symbols.count), centers \(symbols.map { $0.convert($0.bounds, to: compact.view).midX })")
        let dummyContext = StatusPanelController(worker: SocketWorker())
        if let sidebar = navViews(compact.view).compactMap({ $0 as? NSTableView }).first,
           let hint = navViews(compact.view).compactMap({ $0 as? NSTextField }).first(where: { $0.identifier?.rawValue == "navigationHint" }),
           let first = sidebar.rowView(atRow: 0, makeIfNecessary: true),
           let brainRow = sidebar.rowView(atRow: 3, makeIfNecessary: true) {
            let event = NSEvent.enterExitEvent(with: .mouseEntered, location: .zero, modifierFlags: [],
                                               timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
                                               trackingNumber: 0, userData: nil)!
            first.updateTrackingAreas()
            brainRow.updateTrackingAreas()
            first.mouseEntered(with: event)
            let firstIcon = navViews(first).compactMap { $0 as? NSImageView }.first
            check("sidebar_hover_tint", firstIcon?.contentTintColor == Theme.Colors.brand)
            let active = !hint.isHiddenOrHasHiddenAncestor && hint.stringValue == icons[0]
            brainRow.mouseEntered(with: event)
            first.mouseExited(with: event)
            check("sidebar_hover_follows_row", active && !hint.isHiddenOrHasHiddenAncestor &&
                  hint.stringValue == L10n.t(.termPersona) && hint.convert(hint.bounds, to: compact.view).minX > 56 &&
                  brainRow.trackingAreas.contains { $0.rect.minY == 18 && $0.rect.height > 20 } &&
                  compact.selectedPageID == "brain")
            brainRow.mouseExited(with: event)
            check("sidebar_hover_reset", firstIcon?.contentTintColor == Theme.Colors.textSecondary &&
                  navViews(brainRow).compactMap { $0 as? NSImageView }.first?.contentTintColor == Theme.Colors.brand)
            check("sidebar_hover_dismiss", hint.isHiddenOrHasHiddenAncestor)
            let preview = renderOpaquePNG(view: compact.view, size: NSSize(width:900,height:640),
                    outputURL: fixtureDir.appendingPathComponent("sidebar-hover.png")) {
                sidebar.rowView(atRow: 3, makeIfNecessary: true)?.mouseEntered(with: event)
            }
            check("sidebar_hover_preview", preview && !hint.isHiddenOrHasHiddenAncestor)
        } else { check("sidebar_hover_views", false) }

        // 12d. Sidebar collapse/expand toggle and unified selected state
        do {
            let prefKey = "wbot.shell.sidebar.collapsed"
            UserDefaults.standard.removeObject(forKey: prefKey)
            defer { UserDefaults.standard.removeObject(forKey: prefKey) }
            func sv(_ v: NSView) -> [NSView] { [v] + v.subviews.flatMap(sv) }
            let toggleShell = ShellViewController()
            _ = toggleShell.view
            let ids = ["overview","sessions","contacts","brain","skills","connectors","model","mcp","settings","logs","update"]
            for id in ids {
                let page = NSViewController()
                page.view = NSView()
                toggleShell.register(page: page, id: id, title: id == "brain" ? L10n.t(.termPersona) : id)
            }
            let sidebarWindow = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 640),
                                         styleMask: [.titled, .closable], backing: .buffered, defer: false)
            sidebarWindow.isReleasedWhenClosed = false
            sidebarWindow.contentView = toggleShell.view
            toggleShell.view.frame = NSRect(x: 0, y: 0, width: 900, height: 640)
            toggleShell.selectPage(id: "brain")
            toggleShell.view.layoutSubtreeIfNeeded()
            RunLoop.current.run(until: Date().addingTimeInterval(0.06))
            toggleShell.view.layoutSubtreeIfNeeded()
            let toggle = sv(toggleShell.view).compactMap { $0 as? SidebarToggleButton }
                .first { $0.identifier?.rawValue == "shell.sidebar.toggle" }
            check("sidebar_toggle_exists", toggle != nil)
            let expandLabel = L10n.t(.navExpandSidebar)
            let collapseLabel = L10n.t(.navCollapseSidebar)
            check("sidebar_toggle_copy", expandLabel == "展开侧栏" && collapseLabel == "收起侧栏")
            func sidebarTable() -> NSTableView? {
                sv(toggleShell.view).compactMap { $0 as? NSTableView }.first
            }
            let toggleScroll = sidebarTable()?.enclosingScrollView
            let sidebarContainer = toggleScroll?.superview
            let topBar = sv(toggleShell.view).first { $0.identifier?.rawValue == "shell.sidebar.topBar" }
            let avatarSlot = sv(toggleShell.view).first { $0.identifier?.rawValue == "shell.sidebar.avatarSlot" }
            func inShell(_ view: NSView?) -> NSRect {
                guard let view = view else { return .zero }
                return view.convert(view.bounds, to: toggleShell.view)
            }
            let containerRect = inShell(sidebarContainer)
            let collapsedToggleRect = inShell(toggle)
            let avatarRect = inShell(avatarSlot)
            let scrollRect = inShell(toggleScroll)
            check("sidebar_toggle_ax_readable",
                  toggle?.toolTip == expandLabel &&
                  toggle?.title == expandLabel &&
                  toggle.flatMap { $0.accessibilityLabel() } == expandLabel &&
                  toggle.flatMap { $0.accessibilityTitle() } == expandLabel,
                  "tooltip \(toggle?.toolTip ?? "nil"), title \(toggle?.title ?? "nil")")
            check("sidebar_toggle_starts_collapsed", toggleShell.isSidebarCollapsed && toggle?.toolTip == L10n.t(.navExpandSidebar))
            check("sidebar_toggle_in_top_bar",
                  toggle?.superview === topBar && topBar?.subviews.contains { $0 === toggle } == true &&
                  abs((topBar?.frame.height ?? 0) - ShellViewController.sidebarToggleBarHeight) <= 1 &&
                  collapsedToggleRect.minY > containerRect.maxY - ShellViewController.sidebarToggleBarHeight &&
                  collapsedToggleRect.maxY <= containerRect.maxY + 1,
                  "toggle \(collapsedToggleRect) container \(containerRect) topBar \((topBar?.frame ?? .zero))")
            check("sidebar_toggle_collapsed_centered", abs(collapsedToggleRect.midX - containerRect.midX) <= 2,
                  "midX \(collapsedToggleRect.midX) container midX \(containerRect.midX)")
            check("sidebar_toggle_no_visible_text",
                  sv(toggle!).compactMap { $0 as? NSTextField }.isEmpty &&
                  (topBar.map { sv($0).compactMap { $0 as? NSTextField } } ?? []).isEmpty,
                  "toggle/top bar must not draw any text label")
            check("sidebar_avatar_slot_reserved",
                  avatarSlot != nil &&
                  abs(avatarRect.height - ShellViewController.sidebarAvatarSlotHeight) <= 1 &&
                  abs(avatarRect.minY - containerRect.minY) <= 1 &&
                  avatarSlot?.subviews.isEmpty == true,
                  "avatar slot \(avatarRect) subviews \((avatarSlot?.subviews.count ?? -1))")
            check("sidebar_scroll_ends_above_avatar_slot", scrollRect.minY >= avatarRect.maxY - 1,
                  "scroll \(scrollRect) avatar \(avatarRect)")
            let sidebarButtons = sidebarContainer.map { sv($0).compactMap { $0 as? NSButton } } ?? []
            let toggleButtons = sidebarButtons.filter { $0.identifier?.rawValue == "shell.sidebar.toggle" }
            check("sidebar_bottom_no_toggle",
                  toggleButtons.count == 1 && toggleButtons.first === toggle &&
                  collapsedToggleRect.minY > avatarRect.maxY &&
                  (avatarSlot.map { sv($0).compactMap { $0 as? NSButton } } ?? []).isEmpty,
                  "toggle buttons \(toggleButtons.count), toggle \(collapsedToggleRect), avatar \(avatarRect)")
            let enterExit = NSEvent.enterExitEvent(with: .mouseEntered, location: .zero, modifierFlags: [],
                                                  timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
                                                  trackingNumber: 0, userData: nil)!
            toggle?.updateTrackingAreas()
            toggle?.mouseEntered(with: enterExit)
            check("sidebar_toggle_hover_state",
                  toggle?.isHovered == true &&
                  toggle?.appearanceBackgroundColor == Theme.Colors.brand.withAlphaComponent(0.10) &&
                  toggle?.appearanceIconColor == Theme.Colors.brand)
            toggle?.highlight(true)
            check("sidebar_toggle_pressed_state",
                  toggle?.isPressed == true &&
                  toggle?.appearanceBackgroundColor == Theme.Colors.brand.withAlphaComponent(0.18) &&
                  toggle?.appearanceIconColor == Theme.Colors.primaryButtonHover)
            toggle?.highlight(false)
            toggle?.mouseExited(with: enterExit)
            check("sidebar_toggle_hover_reset",
                  toggle?.isHovered == false && toggle?.isPressed == false &&
                  toggle?.appearanceBackgroundColor == nil &&
                  toggle?.appearanceIconColor == Theme.Colors.textSecondary)
            toggle?.isEnabled = false
            check("sidebar_toggle_disabled_state",
                  toggle?.isEnabled == false && toggle?.isHovered == false &&
                  toggle?.appearanceBackgroundColor == nil &&
                  toggle?.appearanceIconColor == Theme.Colors.textSecondary.withAlphaComponent(0.4))
            toggle?.isEnabled = true
            check("sidebar_toggle_collapsed_width",
                  abs((sidebarTable()?.enclosingScrollView?.superview?.frame.width ?? 0) - HostWindowLayout.collapsedSidebarWidth) < 2,
                  "width \((sidebarTable()?.enclosingScrollView?.superview?.frame.width ?? 0))")
            func cell(_ row: Int) -> NSView? { sidebarTable()?.view(atColumn: 0, row: row, makeIfNecessary: true) }
            func icon(_ row: Int) -> NSImageView? {
                guard let cell = cell(row) else { return nil }
                return sv(cell).compactMap { $0 as? NSImageView }.first { $0.identifier?.rawValue.hasPrefix("navigation.") == true }
            }
            func labelColor(_ row: Int, _ title: String) -> NSColor? {
                guard let cell = cell(row) else { return nil }
                return sv(cell).compactMap { $0 as? NSTextField }.first { $0.stringValue == title }?.textColor
            }
            check("sidebar_collapsed_selected_brand", icon(3)?.contentTintColor == Theme.Colors.brand)
            toggle?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.06))
            toggleShell.view.layoutSubtreeIfNeeded()
            let expandedContainerRect = inShell(sidebarContainer)
            let expandedToggleRect = inShell(toggle)
            check("sidebar_toggle_expands", !toggleShell.isSidebarCollapsed && toggle?.toolTip == L10n.t(.navCollapseSidebar))
            check("sidebar_toggle_expanded_ax",
                  toggle?.title == collapseLabel &&
                  toggle.flatMap { $0.accessibilityLabel() } == collapseLabel &&
                  toggle.flatMap { $0.accessibilityTitle() } == collapseLabel)
            check("sidebar_toggle_top_right",
                  expandedToggleRect.minY > expandedContainerRect.maxY - ShellViewController.sidebarToggleBarHeight &&
                  expandedToggleRect.midX > expandedContainerRect.midX + 20 &&
                  abs(expandedToggleRect.maxX - (expandedContainerRect.maxX - 12)) <= 2,
                  "toggle \(expandedToggleRect) container \(expandedContainerRect)")
            check("sidebar_toggle_expanded_width",
                  abs((sidebarTable()?.enclosingScrollView?.superview?.frame.width ?? 0) - HostWindowLayout.expandedSidebarWidth) < 2,
                  "width \((sidebarTable()?.enclosingScrollView?.superview?.frame.width ?? 0))")
            check("sidebar_expanded_selected_style",
                  icon(3)?.contentTintColor == Theme.Colors.brand && labelColor(3, L10n.t(.termPersona)) == Theme.Colors.brand)
            check("sidebar_expanded_unselected_style",
                  icon(0)?.contentTintColor == Theme.Colors.textSecondary && labelColor(0, "overview") == Theme.Colors.textPrimary)
            toggleShell.selectPage(id: "overview")
            RunLoop.current.run(until: Date().addingTimeInterval(0.06))
            toggleShell.view.layoutSubtreeIfNeeded()
            check("sidebar_selection_moves",
                  icon(0)?.contentTintColor == Theme.Colors.brand && labelColor(0, "overview") == Theme.Colors.brand &&
                  icon(3)?.contentTintColor == Theme.Colors.textSecondary && labelColor(3, L10n.t(.termPersona)) == Theme.Colors.textPrimary)
            toggle?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.06))
            toggleShell.view.layoutSubtreeIfNeeded()
            check("sidebar_toggle_recollapses",
                  toggleShell.isSidebarCollapsed && toggleShell.selectedPageID == "overview" &&
                  toggle?.toolTip == L10n.t(.navExpandSidebar) && icon(0)?.contentTintColor == Theme.Colors.brand)
            // Leave the persisted preference expanded so the next launch proves it overrides the narrow-window auto rule.
            toggle?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.06))
            toggleShell.view.layoutSubtreeIfNeeded()
            check("sidebar_toggle_reexpands", !toggleShell.isSidebarCollapsed && toggle?.toolTip == L10n.t(.navCollapseSidebar))
            // Persisted manual preference overrides the automatic narrow-window rule on next launch.
            let persisted = ShellViewController()
            _ = persisted.view
            let pids = ["overview","brain"]
            for id in pids {
                let page = NSViewController(); page.view = NSView()
                persisted.register(page: page, id: id, title: id)
            }
            persisted.view.frame = NSRect(x: 0, y: 0, width: 900, height: 640)
            persisted.selectPage(id: "brain")
            persisted.view.layoutSubtreeIfNeeded()
            check("sidebar_preference_restored", persisted.isSidebarCollapsed == false)
            let expandedFixture = renderOpaquePNG(view: toggleShell.view, size: NSSize(width: 900, height: 640),
                outputURL: fixtureDir.appendingPathComponent("sidebar-toggle.png"))
            check("sidebar_toggle_fixture", expandedFixture)
        }

        // 12e. Overview action buttons: hover/pressed visuals, async locks, pause/resume, copilot hide.
        do {
            func ovDesc(_ v: NSView) -> [NSView] { [v] + v.subviews.flatMap(ovDesc) }
            func waitUntil(_ timeout: TimeInterval = 5, _ condition: () -> Bool) -> Bool {
                let until = Date().addingTimeInterval(timeout)
                while !condition() && Date() < until { RunLoop.current.run(until: Date().addingTimeInterval(0.02)) }
                return condition()
            }
            let tempRoot = FileManager.default.temporaryDirectory.appendingPathComponent("wbot-overview-\(UUID().uuidString)")
            let stateDir = tempRoot.appendingPathComponent("state")
            try? FileManager.default.createDirectory(at: stateDir, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: tempRoot) }
            let pauseFile = stateDir.appendingPathComponent("admin-pause.json")
            func markerExists() -> Bool { FileManager.default.fileExists(atPath: pauseFile.path) }
            func writeHealth(_ state: String, reason: String? = nil) {
                var obj: [String: Any] = ["state": state, "updated_at": Date().timeIntervalSince1970]
                if let reason = reason { obj["reason"] = reason }
                if let data = try? JSONSerialization.data(withJSONObject: obj) {
                    try? data.write(to: stateDir.appendingPathComponent("health.json"), options: .atomic)
                }
            }
            let context = StatusPanelController(worker: SocketWorker())
            context.stateDirectoryOverride = stateDir
            context.executionModeOverride = "autonomous"
            let overview = OverviewPageController(context: context)
            let ovWindow = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 640),
                                    styleMask: [.titled, .closable], backing: .buffered, defer: false)
            ovWindow.isReleasedWhenClosed = false
            ovWindow.contentViewController = overview
            _ = overview.view
            ovWindow.contentView?.layoutSubtreeIfNeeded()
            overview.view.layoutSubtreeIfNeeded()
            func actionButton(_ id: String) -> ThemeSecondaryButton? {
                ovDesc(overview.view).compactMap { $0 as? ThemeSecondaryButton }.first { $0.identifier?.rawValue == id }
            }
            let recheck = actionButton("overview.recheck")
            let pause = actionButton("overview.pauseResume")
            check("overview_action_buttons_unified", recheck != nil && pause != nil && recheck?.identifier?.rawValue == "overview.recheck" && pause?.identifier?.rawValue == "overview.pauseResume")
            check("overview_action_buttons_tooltip_ax",
                  recheck?.toolTip == L10n.t(.actionRecheck) && recheck?.accessibilityLabel() == L10n.t(.actionRecheck) &&
                  pause?.toolTip == L10n.t(.actionPauseAutoReply) && pause?.accessibilityLabel() == L10n.t(.actionPauseAutoReply))
            let enter = NSEvent.enterExitEvent(with: .mouseEntered, location: .zero, modifierFlags: [],
                                               timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
                                               trackingNumber: 0, userData: nil)!
            let exit = NSEvent.enterExitEvent(with: .mouseExited, location: .zero, modifierFlags: [],
                                              timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
                                              trackingNumber: 0, userData: nil)!
            recheck?.updateTrackingAreas()
            recheck?.mouseEntered(with: enter)
            check("overview_button_hover_visual",
                  recheck?.isHovered == true &&
                  recheck?.appearanceBackgroundColor == Theme.Colors.brandLight &&
                  recheck?.appearanceBorderColor == Theme.Colors.brand &&
                  recheck?.appearanceTextColor == Theme.Colors.brand)
            recheck?.highlight(true)
            check("overview_button_pressed_visual",
                  recheck?.isPressed == true &&
                  recheck?.appearanceBackgroundColor == Theme.Colors.brand.withAlphaComponent(0.18) &&
                  recheck?.appearanceBorderColor == Theme.Colors.brand &&
                  recheck?.appearanceTextColor == Theme.Colors.primaryButtonHover)
            recheck?.highlight(false)
            recheck?.mouseExited(with: exit)
            check("overview_button_hover_reset",
                  recheck?.isHovered == false && recheck?.isPressed == false &&
                  recheck?.appearanceBackgroundColor == Theme.Colors.cardBackground &&
                  recheck?.appearanceBorderColor == Theme.Colors.cardBorder &&
                  recheck?.appearanceTextColor == Theme.Colors.textPrimary)
            pause?.updateTrackingAreas()
            pause?.mouseEntered(with: enter)
            check("overview_pause_button_hover_visual",
                  pause?.isHovered == true && pause?.appearanceTextColor == Theme.Colors.brand &&
                  pause?.appearanceBorderColor == Theme.Colors.brand)
            pause?.mouseExited(with: exit)
            recheck?.isEnabled = false
            check("overview_button_disabled_visual",
                  recheck?.appearanceTextColor == Theme.Colors.inputDisabledText &&
                  recheck?.appearanceBackgroundColor == Theme.Colors.inputDisabledBg &&
                  recheck?.appearanceBorderColor == Theme.Colors.cardBorder.withAlphaComponent(0.7))
            recheck?.isEnabled = true
            if let b = recheck {
                let center = NSPoint(x: b.frame.midX, y: b.frame.midY)
                let corner = NSPoint(x: b.frame.minX + 1, y: b.frame.minY + 1)
                let edge = NSPoint(x: b.frame.maxX - 1, y: b.frame.midY)
                let outside = NSPoint(x: b.frame.minX - 2, y: b.frame.midY)
                check("overview_button_hit_full_bounds",
                      b.hitTest(center) === b && b.hitTest(corner) === b && b.hitTest(edge) === b && b.hitTest(outside) == nil)
            } else { check("overview_button_hit_full_bounds", false) }

            writeHealth("watching")
            overview.refreshData()
            check("overview_pause_initial", pause?.title == L10n.t(.actionPauseAutoReply) && pause?.isHidden == false && overview.isAutoReplyPausedForTest == false)
            let recheckBefore = context.refreshInvocationCount
            recheck?.performClick(nil)
            recheck?.performClick(nil)
            check("overview_recheck_busy_immediately",
                  overview.isRecheckInFlightForTest &&
                  recheck?.title == L10n.t(.actionChecking) && recheck?.isEnabled == false &&
                  recheck?.toolTip == L10n.t(.actionChecking) && recheck?.accessibilityLabel() == L10n.t(.actionChecking) &&
                  overview.recheckTriggerCount == 1 && context.refreshInvocationCount == recheckBefore + 1 &&
                  context.activeOperationNameForTest() == "refresh",
                  "title \(recheck?.title ?? "nil") triggers \(overview.recheckTriggerCount) refreshCount \(context.refreshInvocationCount)")
            check("overview_recheck_completes", waitUntil { !overview.isRecheckInFlightForTest && context.activeOperationNameForTest() == nil })
            check("overview_recheck_restores_and_feedback",
                  recheck?.title == L10n.t(.actionRecheck) && recheck?.isEnabled == true &&
                  recheck?.toolTip == L10n.t(.actionRecheck) && recheck?.accessibilityLabel() == L10n.t(.actionRecheck) &&
                  overview.recheckTriggerCount == 1 &&
                  overview.feedbackTextForTest == L10n.t(.actionCheckComplete) && !overview.feedbackIsErrorForTest,
                  "title \(recheck?.title ?? "nil") feedback \(overview.feedbackTextForTest)")
            // Busy lock: while another refresh owns the operation lock, a recheck fails fast and restores the button.
            context.refreshAsync { _ in }
            recheck?.performClick(nil)
            check("overview_recheck_busy_failure_restores",
                  recheck?.title == L10n.t(.actionRecheck) && recheck?.isEnabled == true &&
                  !overview.isRecheckInFlightForTest &&
                  overview.feedbackTextForTest == L10n.t(.actionBusy) && overview.feedbackIsErrorForTest,
                  "title \(recheck?.title ?? "nil") feedback \(overview.feedbackTextForTest)")
            check("overview_recheck_busy_lock_released", waitUntil { context.activeOperationNameForTest() == nil })

            // Pause: rapid double click triggers only one background action, then title/state follow the actual file state.
            try? FileManager.default.removeItem(at: pauseFile)
            writeHealth("watching")
            overview.refreshData()
            let pauseBefore = context.autoReplyToggleInvocationCount
            pause?.performClick(nil)
            pause?.performClick(nil)
            check("overview_pause_busy_immediately",
                  pause?.title == L10n.t(.actionPausing) && pause?.isEnabled == false &&
                  overview.isPauseInFlightForTest && overview.pauseTriggerCount == 1 &&
                  context.autoReplyToggleInvocationCount == pauseBefore + 1 &&
                  context.activeOperationNameForTest() == "autoReply",
                  "title \(pause?.title ?? "nil") triggers \(overview.pauseTriggerCount) toggles \(context.autoReplyToggleInvocationCount)")
            check("overview_pause_completes", waitUntil { !overview.isPauseInFlightForTest && context.activeOperationNameForTest() == nil })
            check("overview_pause_result_and_title",
                  markerExists() && overview.isAutoReplyPausedForTest &&
                  pause?.title == L10n.t(.actionResumeAutoReply) && pause?.isEnabled == true &&
                  pause?.toolTip == L10n.t(.actionResumeAutoReply) && pause?.accessibilityLabel() == L10n.t(.actionResumeAutoReply) &&
                  overview.feedbackTextForTest == L10n.t(.actionPausedDone) && !overview.feedbackIsErrorForTest,
                  "marker \(markerExists()) title \(pause?.title ?? "nil") feedback \(overview.feedbackTextForTest)")
            pause?.performClick(nil)
            check("overview_resume_busy_immediately",
                  pause?.title == L10n.t(.actionResuming) && pause?.isEnabled == false && overview.isPauseInFlightForTest && overview.pauseTriggerCount == 2)
            check("overview_resume_completes", waitUntil { !overview.isPauseInFlightForTest && context.activeOperationNameForTest() == nil })
            check("overview_resume_result_and_title",
                  !markerExists() && !overview.isAutoReplyPausedForTest &&
                  pause?.title == L10n.t(.actionPauseAutoReply) && pause?.isEnabled == true &&
                  overview.feedbackTextForTest == L10n.t(.actionResumedDone) && !overview.feedbackIsErrorForTest,
                  "marker \(markerExists()) title \(pause?.title ?? "nil") feedback \(overview.feedbackTextForTest)")

            // Stale latestBotState/UI: external pause marker exists while UI still says Pause; click must compute Resume from fresh state.
            writeHealth("watching")
            overview.refreshData()
            try? Data("{\"paused\":true}".utf8).write(to: pauseFile)
            check("overview_fresh_state_detects_external_pause", context.freshAutoReplyPausedState() == true && pause?.title == L10n.t(.actionPauseAutoReply))
            pause?.performClick(nil)
            check("overview_pause_action_uses_fresh_state", pause?.title == L10n.t(.actionResuming) && pause?.isEnabled == false)
            check("overview_fresh_state_resume_completes", waitUntil { !overview.isPauseInFlightForTest && context.activeOperationNameForTest() == nil })
            check("overview_fresh_state_resume_result",
                  !markerExists() && !overview.isAutoReplyPausedForTest && pause?.title == L10n.t(.actionPauseAutoReply))

            // Failure: unusable state directory makes pause fail; button restores and shows localized error.
            let blocked = tempRoot.appendingPathComponent("blocked-file")
            try? Data("x".utf8).write(to: blocked)
            let savedDir = context.stateDirectoryOverride
            context.stateDirectoryOverride = blocked.appendingPathComponent("state")
            overview.refreshData()
            let failBefore = context.autoReplyToggleInvocationCount
            pause?.performClick(nil)
            check("overview_pause_failure_busy", pause?.title == L10n.t(.actionPausing) && pause?.isEnabled == false)
            check("overview_pause_failure_restores", waitUntil { !overview.isPauseInFlightForTest && context.activeOperationNameForTest() == nil })
            check("overview_pause_failure_localized_feedback",
                  pause?.title == L10n.t(.actionPauseAutoReply) && pause?.isEnabled == true &&
                  overview.feedbackTextForTest == L10n.t(.actionPauseFailed) && overview.feedbackIsErrorForTest &&
                  context.autoReplyToggleInvocationCount == failBefore + 1,
                  "title \(pause?.title ?? "nil") feedback \(overview.feedbackTextForTest)")
            context.stateDirectoryOverride = savedDir

            // Copilot hides the pause/resume action and never starts the action.
            context.executionModeOverride = "copilot"
            writeHealth("paused", reason: "admin_pause")
            try? Data("{\"paused\":true}".utf8).write(to: pauseFile)
            overview.refreshData()
            let copilotCount = overview.pauseTriggerCount
            check("overview_copilot_hides_pause", pause?.isHidden == true)
            pause?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
            check("overview_copilot_ignores_pause",
                  overview.pauseTriggerCount == copilotCount && !overview.isPauseInFlightForTest && markerExists())
            context.executionModeOverride = "autonomous"
            overview.refreshData()
            check("overview_autonomous_shows_pause", pause?.isHidden == false && pause?.title == L10n.t(.actionResumeAutoReply))
            try? FileManager.default.removeItem(at: pauseFile)
            writeHealth("watching")
            overview.refreshData()

            // Title bar hit testing: Shell hosts the two buttons; full button bounds hit the buttons, not the page behind.
            let shell = ShellViewController()
            _ = shell.view
            let overview2 = OverviewPageController(context: context)
            shell.register(page: overview2, id: "overview", title: L10n.t(.navOverview))
            let brainDummy = NSViewController(); brainDummy.view = NSView()
            shell.register(page: brainDummy, id: "brain", title: L10n.t(.termPersona))
            shell.selectPage(id: "overview")
            let shellWindow = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 640),
                                       styleMask: [.titled, .closable], backing: .buffered, defer: false)
            shellWindow.isReleasedWhenClosed = false
            shellWindow.contentViewController = shell
            shellWindow.contentView?.layoutSubtreeIfNeeded()
            shell.view.layoutSubtreeIfNeeded()
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
            shell.view.layoutSubtreeIfNeeded()
            func shellButton(_ id: String) -> ThemeSecondaryButton? {
                ovDesc(shell.view).compactMap { $0 as? ThemeSecondaryButton }.first { $0.identifier?.rawValue == id }
            }
            let recheck2 = shellButton("overview.recheck")
            let pause2 = shellButton("overview.pauseResume")
            check("overview_titlebar_buttons_in_shell",
                  recheck2 != nil && pause2 != nil && recheck2?.isDescendant(of: shell.view) == true &&
                  recheck2?.window === shellWindow && pause2?.window === shellWindow)
            if let recheck2 = recheck2, let pause2 = pause2 {
                let r1 = recheck2.convert(recheck2.bounds, to: shell.view)
                let r2 = pause2.convert(pause2.bounds, to: shell.view)
                check("overview_titlebar_buttons_do_not_overlap", !r1.intersects(r2) && r1.width > 40 && r1.height >= 28)
                let content = recheck2.superview?.superview?.superview
                let points = [
                    NSPoint(x: recheck2.bounds.midX, y: recheck2.bounds.midY),
                    NSPoint(x: 3, y: 3),
                    NSPoint(x: recheck2.bounds.maxX - 3, y: recheck2.bounds.maxY - 3)
                ]
                let hits: [NSView?] = points.map { pt in
                    guard let content = content, let superview = content.superview else { return nil }
                    let inSuper = recheck2.convert(pt, to: superview)
                    return content.hitTest(inSuper)
                }
                check("overview_titlebar_hit_full_bounds",
                      hits.allSatisfy { hit in hit === recheck2 || hit?.isDescendant(of: recheck2) == true },
                      "hits \(hits.map { String(describing: $0) })")
                let pausePoints = [
                    NSPoint(x: pause2.bounds.midX, y: pause2.bounds.midY),
                    NSPoint(x: 2, y: 2)
                ]
                let pauseHits: [NSView?] = pausePoints.map { pt in
                    guard let content = content, let superview = content.superview else { return nil }
                    return content.hitTest(pause2.convert(pt, to: superview))
                }
                check("overview_titlebar_pause_hit_full_bounds",
                      pauseHits.allSatisfy { hit in hit === pause2 || hit?.isDescendant(of: pause2) == true },
                      "hits \(pauseHits.map { String(describing: $0) })")
                // In-page header keeps the same buttons available for standalone page tests.
                check("overview_titlebar_buttons_removed_from_page_header",
                      !ovDesc(overview2.view).contains { $0 === recheck2 || $0 === pause2 })
            } else {
                check("overview_titlebar_hit_full_bounds", false)
                check("overview_titlebar_pause_hit_full_bounds", false)
            }
        }

        let testFields: [NSTextField] = [NSTextField(), NSSecureTextField(), NSComboBox(), NSSearchField()]
        for (i, field) in testFields.enumerated() {
            let host = ThemeTextField(placeholder: "请输入型号 MX731", field: field)
            host.frame = NSRect(x: 0, y: 0, width: 190, height: 36)
            for value in ["", "智能体测试 MX731 agyp 888"] {
                host.stringValue = value
                host.layoutSubtreeIfNeeded()
                check("form_field_\(i)_\(value.isEmpty ? "empty" : "filled")",
                      field.frame.height >= field.intrinsicContentSize.height &&
                      abs(field.frame.midY - host.bounds.midY) <= 1 && field.frame.minY >= 2 &&
                      field.usesSingleLineMode, "frame \(field.frame) intrinsic \(field.intrinsicContentSize)")
            }
        }
        let otherRole = BrainRoleRevision(roleId: "role_pre_sales", revisionId: "rev_p1", name: "售前导购助手", persona: "帮助选购商品")
        let roleData = try! JSONEncoder().encode(otherRole)
        let mockClient = BrainClient(configPath: "/tmp/mock_config.json", executor: { _, args, _ in
            if args.contains("brain-get"), args.contains(where: { $0.contains("role_pre_sales") }) {
                return ControlRun(status: 0, output: Data(#"{"ok":true,"data":"#.utf8) + roleData + Data("}".utf8), timedOut: false)
            }
            if args.contains("brain-agent"), args.contains(where: { $0.contains("role_pre_sales") }) {
                let response = #"{"ok":true,"data":{"account_id":"fixture","selection":{"skills":["s2"]},"catalog":{"generation":1,"disabled":[],"skills":[{"name":"return-guide","digest":"s2","body":"","version":"1.0.0","operation":"knowledge.read","triggers":["退货"],"description":""}]}}}"#
                return ControlRun(status: 0, output: Data(response.utf8), timedOut: false)
            }
            return ControlRun(status: 0, output: Data(), timedOut: false)
        })
        let brainController = BrainPageController(context: dummyContext, client: mockClient)

        // 构造丰富完整的合成测试数据（含草稿/运行中版本、多角色、知识引用、自定义话术与白名单覆盖）
        let mockPayload = BrainListPayload(
            generation: 12,
            executionMode: "managed",
            roles: [
                BrainRoleEntry(
                    roleId: "role_vip_service",
                    draftRevisionId: "rev_v2",
                    activeRevisionId: "rev_v1",
                    name: "VIP 售后专属顾问",
                    archived: false,
                    activeBindingCount: 1
                ),
                BrainRoleEntry(
                    roleId: "role_pre_sales",
                    draftRevisionId: "rev_p1",
                    activeRevisionId: "rev_p1",
                    name: "售前导购助手",
                    archived: false,
                    activeBindingCount: 0
                )
            ],
            active: BrainBindingSet(
                defaultRef: BrainRoleRef(roleId: "role_vip_service", revisionId: "rev_v1"),
                overrides: [
                    BrainOverride(contactId: "联系人_王经理", chatKind: "private", roleId: "role_vip_service", revisionId: "rev_v1")
                ]
            ),
            draft: BrainBindingSet(
                defaultRef: BrainRoleRef(roleId: "role_vip_service", revisionId: "rev_v2"),
                overrides: [
                    BrainOverride(contactId: "联系人_王经理", chatKind: "private", roleId: "role_vip_service", revisionId: "rev_v2")
                ]
            ),
            modelSummary: BrainModelSummary(mode: "builtin", timeoutSeconds: 30),
            accountId: "corp_support_01"
        )

        let mockRole = BrainRoleRevision(
            roleId: "role_vip_service",
            revisionId: "rev_v2",
            parentRevisionId: "rev_v1",
            createdAt: 1700000000,
            origin: "user",
            name: "VIP 售后专属顾问",
            persona: "负责企业客户售后咨询、技术答疑与退换货跟进，保持专业耐心态度。",
            goals: ["30秒内首响应", "准确解答退换货政策", "疑难技术问题转接工程师"],
            tone: "严谨、热情、简洁",
            businessRules: ["退货须核对订单号", "不可虚构促销或承诺退款", "非工作时间告知响应时限"],
            modelRef: "config.model_config",
            knowledgeRefs: [
                BrainKnowledgeRef(knowledgeId: "kn_product_guide", revisionId: "rev_k1", contentSha256: "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"),
                BrainKnowledgeRef(knowledgeId: "kn_service_policy", revisionId: "rev_k2", contentSha256: "f1e2d3c4b5a697887766554433221100f1e2d3c4b5a697887766554433221100")
            ],
            templates: BrainTemplates(
                greeting: "您好！我是您的 VIP 售后专属顾问，请问有什么可以帮您？",
                insufficientInformation: "抱歉，您提供的信息不足以定位订单，请告知订单号或购买手机号。",
                unreadable: [
                    "unsupported_type": "收到文件格式暂不支持直接解析，请发送 PDF、文档或文字说明。",
                    "too_large": "您发送的文件超过单次处理大小限制，请精简或分段发送。"
                ]
            ),
            contextBudget: BrainContextBudget(maxInputBytes: 49152, knowledgeBytes: 16384, historyBytes: 16384, overflow: "truncate_tail"),
            contentSha256: "11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff"
        )

        // Match Shell, which loads the view before delivering the selected agent.
        _ = brainController.view
        brainController.applyFixtureState(payload: mockPayload, role: mockRole, accountId: "corp_support_01")
        
        let brainSize = NSSize(width: 760, height: 780)
        
        // 12.1 渲染定义页并导出 brain_page.png 及 brain_page_definition.png
        brainController.selectTab(index: 0)
        let defURL = fixtureDir.appendingPathComponent("brain_page_definition.png")
        let mainBrainURL = fixtureDir.appendingPathComponent("brain_page.png")
        let defOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: defURL)
        _ = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: mainBrainURL)
        let url900x640 = fixtureDir.appendingPathComponent("brain_page_900x640.png")
        _ = renderOpaquePNG(view: brainController.view, size: NSSize(width: 900, height: 640), outputURL: url900x640)
        check("brain_page_definition_written", defOK && FileManager.default.fileExists(atPath: defURL.path))
        check("brain_page_png_written", FileManager.default.fileExists(atPath: mainBrainURL.path))
        check("brain_page_png_size_valid", ((try? Data(contentsOf: mainBrainURL))?.count ?? 0) > 10240)

        // Use the real window field editor. Static frames cannot detect a
        // native focus ring drawn over the glyphs inside an outer border.
        func focus(_ field: NSTextField?, key: String) {
            guard let field, let box = field.superview as? ThemeTextField, let window = field.window,
                  window.makeFirstResponder(field), let editor = field.currentEditor() as? NSTextView else {
                check(key + "_editor", false)
                return
            }
            editor.setSelectedRange(NSRange(location: (editor.string as NSString).length, length: 0))
            window.update()
            window.contentView?.layoutSubtreeIfNeeded()
            let area = editor.convert(editor.visibleRect, to: box)
            check(key + "_focus", field.focusRingType == .none && window.firstResponder === editor &&
                box.layer?.borderColor == Theme.Colors.brand.cgColor && area.minY >= 3 &&
                area.maxY <= box.bounds.height - 3 && area.height >= 14,
                "area \(area) box \(box.bounds) focused \(box.layer?.borderColor == Theme.Colors.brand.cgColor)")
        }
        let focusName = renderOpaquePNG(view: brainController.view, size: NSSize(width: 900, height: 640),
                outputURL: fixtureDir.appendingPathComponent("agent-name-focus.png")) {
            let name = navViews(brainController.view).compactMap { $0 as? NSTextField }
                .first { $0.isEditable && $0.stringValue == mockRole.name }
            focus(name, key: "agent_name")
        }
        check("name_focus_image", focusName)

        let memory = FriendMemoryPanel(client: mockClient)
        let friend = FriendMemoryFriend(contactId: "sample", displayName: "小满", memoryCount: 0)
        memory.applyFixture(list: FriendMemoryListPayload(roleId: "test", friends: [friend]),
            detail: FriendMemoryDetail(contactId: "sample", displayName: "小满", paused: false,
                                       autoSummarize: false, entries: []))
        let memoryHost = NSView()
        memoryHost.addSubview(memory.view)
        NSLayoutConstraint.activate([
            memory.view.leadingAnchor.constraint(equalTo: memoryHost.leadingAnchor, constant: 24),
            memory.view.trailingAnchor.constraint(equalTo: memoryHost.trailingAnchor, constant: -24),
            memory.view.topAnchor.constraint(equalTo: memoryHost.topAnchor, constant: 16)
        ])
        for value in ["", "小满"] {
            let state = value.isEmpty ? "empty" : "text"
            let rendered = renderOpaquePNG(view: memoryHost, size: NSSize(width: 840, height: 390),
                    outputURL: fixtureDir.appendingPathComponent("memory-search-\(state).png")) {
                let search = navViews(memoryHost).compactMap { $0 as? NSSearchField }.first
                search?.stringValue = value
                focus(search, key: "memory_search_" + state)
                check("memory_search_native_" + state, search?.sendsSearchStringImmediately == true &&
                    search?.placeholderString == L10n.t(.memorySearchPlaceholder) &&
                    search?.superview?.bounds.height == 34 && (search?.frame.minX ?? 0) >= 27,
                    "placeholder \(String(describing:search?.placeholderString)) immediate \(String(describing:search?.sendsSearchStringImmediately)) frame \(String(describing: search?.superview?.bounds))")
            }
            check("memory_search_image_" + state, rendered)
        }

        let many = (0..<50).map { FriendMemoryFriend(contactId: "f\($0)", displayName: "好友\($0)", memoryCount: 0) }
        memory.applyFixture(list: FriendMemoryListPayload(roleId: "test", friends: many), detail: nil)
        if let search = navViews(memoryHost).compactMap({ $0 as? NSSearchField }).first,
           let scroll = navViews(memoryHost).first(where: { $0.identifier?.rawValue == "memory.friendList" }) as? NSScrollView {
            search.stringValue = ""
            memory.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: search))
            memoryHost.layoutSubtreeIfNeeded()
            check("memory_list_scrolls", (scroll.documentView?.bounds.height ?? 0) > scroll.bounds.height &&
                  scroll.bounds.height > 0 && memory.view.bounds.height < 500)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: 180))
            memoryHost.layoutSubtreeIfNeeded()
            check("memory_list_scroll_position", scroll.contentView.bounds.minY > 0)
            search.stringValue = "好友49"
            memory.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: search))
            memoryHost.layoutSubtreeIfNeeded()
            check("memory_list_filtered", scroll.contentView.bounds.minY == 0 && navViews(scroll).compactMap { $0 as? NSButton }.filter {
                $0.identifier?.rawValue.hasPrefix("memory.friend.") == true
            }.count == 1)
        } else { check("memory_list_present", false) }

        let focusSwitch = NSStackView()
        focusSwitch.orientation = .vertical
        let input = NSTextField()
        let searchInput = NSSearchField()
        let nameBox = agentInput(input)
        let searchBox = agentInput(searchInput)
        focusSwitch.addArrangedSubview(nameBox)
        focusSwitch.addArrangedSubview(searchBox)
        nameBox.widthAnchor.constraint(equalTo: focusSwitch.widthAnchor).isActive = true
        searchBox.widthAnchor.constraint(equalTo: focusSwitch.widthAnchor).isActive = true
        let editWindow = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 240, height: 76),
                                  styleMask: .titled, backing: .buffered, defer: false)
        editWindow.contentView = focusSwitch
        editWindow.display()
        focus(input, key: "switch_name")
        input.currentEditor()?.insertText("客服助手 LX842")
        focus(searchInput, key: "switch_search")
        check("switch_only_one_highlight", nameBox.layer?.borderColor == Theme.Colors.inputBorder.cgColor &&
              input.stringValue == "客服助手 LX842")
        editWindow.makeFirstResponder(nil)
        editWindow.update()
        check("switch_blur_clears_border", searchBox.layer?.borderColor == Theme.Colors.inputBorder.cgColor)

        // 12.2 渲染知识页
        brainController.selectTab(index: 1)
        let knowURL = fixtureDir.appendingPathComponent("brain_page_knowledge.png")
        let knowOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: knowURL)
        check("brain_page_knowledge_written", knowOK && FileManager.default.fileExists(atPath: knowURL.path))

        // 12.3 渲染话术页
        brainController.selectTab(index: 2)
        let templURL = fixtureDir.appendingPathComponent("brain_page_templates.png")
        let templOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: templURL)
        check("brain_page_templates_written", templOK && FileManager.default.fileExists(atPath: templURL.path))

        // 12.4 渲染绑定页 (完整表单、宿主最小宽680、CAS错误提示、删除状态)
        brainController.selectTab(index: 3)
        let whiteListFixture = [
            BrainAllowlistContact(contactId: "c_contract", displayName: "契约联系人", chatKind: "private"),
            BrainAllowlistContact(contactId: "c_group_tech", displayName: "技术交流群", chatKind: "group")
        ]
        brainController.setAllowlistContacts(whiteListFixture)

        // 12.4.1 标准 720 宽完整表单渲染
        let bindURL = fixtureDir.appendingPathComponent("brain_page_bindings.png")
        let bindOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: bindURL)
        check("brain_page_bindings_written", bindOK && FileManager.default.fileExists(atPath: bindURL.path))

        // 12.4.2 宿主最小宽 680 完整表单渲染 (验证布局无截断、无裁切)
        let minSize = NSSize(width: 680, height: 760)
        let bind680URL = fixtureDir.appendingPathComponent("brain_page_bindings_680.png")
        let bind680OK = renderOpaquePNG(view: brainController.view, size: minSize, outputURL: bind680URL)
        check("brain_page_bindings_680_written", bind680OK && FileManager.default.fileExists(atPath: bind680URL.path))

        // 12.4.3 渲染 CAS 冲突错误状态 (明确保存CAS并保留未提交输入、冲突不覆盖)
        brainController.setBindingsConflictFixture(
            message: "保存绑定冲突 [revision_conflict]：expected_generation mismatch: expected 12, actual 13。已保留未提交草稿与输入，请重试。"
        )
        let bindConflictURL = fixtureDir.appendingPathComponent("brain_page_bindings_conflict.png")
        let bindConflictOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: bindConflictURL)
        check("brain_page_bindings_conflict_written", bindConflictOK && FileManager.default.fileExists(atPath: bindConflictURL.path))

        // 12.4.4 渲染删除规则后的状态
        brainController.deleteOverrideDraft(contactId: "联系人_王经理")
        let bindDelURL = fixtureDir.appendingPathComponent("brain_page_bindings_deleted.png")
        let bindDelOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: bindDelURL)
        check("brain_page_bindings_deleted_written", bindDelOK && FileManager.default.fileExists(atPath: bindDelURL.path))

        // 12.4.5 渲染来源不可用状态 (在 680px 宿主最小宽下验证表单禁用与错误提示排布)
        let existingWithOverride = BrainBindingSet(
            defaultRef: BrainRoleRef(roleId: "role_vip_service", revisionId: "rev_v2"),
            overrides: [
                BrainOverride(contactId: "联系人_王经理", chatKind: "private", roleId: "role_vip_service", revisionId: "rev_v2")
            ]
        )
        brainController.updateDraftBindingsForTest(existingWithOverride)
        brainController.setAllowlistContacts([], status: "unavailable", error: "history_store_unavailable")
        check("ui_bindings_unavailable_add_disabled", brainController.isAddOverrideButtonEnabled() == false)
        check("ui_bindings_unavailable_update_disabled", brainController.isUpdateOverrideButtonEnabled() == false)
        check("ui_bindings_unavailable_delete_enabled", brainController.isDeleteOverrideButtonEnabled() == true)

        // 验证无法核验白名单时，既有覆盖可安全删除
        brainController.deleteOverrideDraft(contactId: "联系人_王经理")
        check("ui_bindings_unavailable_safe_delete", brainController.currentDraftBindings.overrides.isEmpty)
        check("ui_bindings_unavailable_delete_disabled_after_all_deleted", brainController.isDeleteOverrideButtonEnabled() == false)

        let bindUnavailURL = fixtureDir.appendingPathComponent("brain_page_bindings_unavailable_680.png")
        let bindUnavailOK = renderOpaquePNG(view: brainController.view, size: minSize, outputURL: bindUnavailURL)
        check("brain_page_bindings_unavailable_written", bindUnavailOK && FileManager.default.fileExists(atPath: bindUnavailURL.path))

        // 12.4.6 CAS 在途保存保护测试：真实触发 handleSaveBindingsDraft，并在异步返回前产生新输入，验证旧回调不覆写新草稿
        let inFlightDraft = BrainBindingSet(
            defaultRef: BrainRoleRef(roleId: "role_vip_service", revisionId: "rev_v99"),
            overrides: [
                BrainOverride(contactId: "c_contract", chatKind: "private", roleId: "role_vip_service", revisionId: "rev_v99")
            ]
        )
        var saveFinished = false
        brainController.onSaveBindingsFinished = {
            saveFinished = true
        }
        brainController.triggerSaveBindingsDraftAction()
        // 模拟在保存请求在途网络期间，用户修改了草稿并更新了令牌
        brainController.updateDraftBindingsForTest(inFlightDraft)
        brainController.bumpSaveTokenForTest()

        // 运行 runloop 等待异步保存完成
        let waitLimit = Date().addingTimeInterval(1.0)
        while !saveFinished && Date() < waitLimit {
            RunLoop.current.run(mode: .default, before: Date().addingTimeInterval(0.05))
        }
        check("ui_bindings_inflight_preserved", brainController.currentDraftBindings == inFlightDraft)

        // 12.5 渲染版本管理页
        brainController.selectTab(index: 4)
        let verURL = fixtureDir.appendingPathComponent("brain_page_version.png")
        let verOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: verURL)
        check("brain_page_version_written", verOK && FileManager.default.fileExists(atPath: verURL.path))

        // 12.6 渲染合成测试页
        brainController.selectTab(index: 5)
        brainController.setPreviewFixture(
            input: "请问VIP客户退换货流程是怎样的？",
            result: """
            【组装预览结果】
            状态: 未调用模型，仅执行确定性组装预览 (assemble_only)
            实际费用产生: 否 (0 Token / 0 费用)
            快照摘要: 11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff
            字节预算: 原始=49152, 纳入=18240, 是否截断=否
            系统能力约束:
            不可虚构事实、语音转写以本轮转写为准、未识别项点名并依提示回复。
            """
        )
        let prevURL = fixtureDir.appendingPathComponent("brain_page_preview.png")
        let prevOK = renderOpaquePNG(view: brainController.view, size: brainSize, outputURL: prevURL)
        check("brain_page_preview_written", prevOK && FileManager.default.fileExists(atPath: prevURL.path))

        // 12.7 渲染会话页（载入真实结构化合成 provenance 与阶段标签）
        let sessController = SessionsPageController(context: dummyContext)
        _ = sessController.view // 确保 viewDidLoad 完成
        let dummyTurnDetail = BrainTurnDetail(
            turnId: "turn_contract_real_101",
            contactId: "联系人_王经理",
            snapshotId: "snap_112233",
            snapshot: ["role_id": AnyCodable("role_vip_service"), "compiled": AnyCodable("【合成快照】VIP 售后专属顾问已加载")],
            decision: ["action": AnyCodable("send"), "text": AnyCodable("您好！已为您登记售后换货申请，专员将在2小时内与您联系。")],
            model: ["provider": AnyCodable("openai"), "model": AnyCodable("gpt-4o")],
            sendKey: "send_key_8891_vip",
            execution: ["phase": AnyCodable("sent"), "delivery": AnyCodable("echo_observed")]
        )
        sessController.applyFixtureState(
            sessions: [
                "联系人_王经理": SessionHealthInput(state: "listening"),
                "技术支持群": SessionHealthInput(state: "handoff", handoff: true)
            ],
            selectedTurnDetail: dummyTurnDetail
        )
        let sessURL = fixtureDir.appendingPathComponent("sessions_page.png")
        let sessOK = renderOpaquePNG(view: sessController.view, size: NSSize(width: 740, height: 760), outputURL: sessURL)
        check("sessions_page_png_written", sessOK && FileManager.default.fileExists(atPath: sessURL.path))
        check("sessions_page_png_size_valid", ((try? Data(contentsOf: sessURL))?.count ?? 0) > 10240)

        let templateURL = URL(fileURLWithPath: "native/bootstrap/brain-default-role.json")
        do {
            let template = try BrainDefaultRoleTemplate.load(from: templateURL)
            let first = template.makeRole()
            let second = template.makeRole()
            let defaultDocs = AgentDocuments(persona: first.persona)
            check("default_role_template_content", first.name == "默认助手" && !first.persona.isEmpty && first.businessRules.isEmpty && defaultDocs.files[.agents]?.contains("赔偿金额") == true)
            check("default_role_template_fallbacks", first.templates.greeting != nil && first.templates.insufficientInformation != nil)
            check("default_role_template_account_isolation", first.ownerAccountId.isEmpty && first.roleId != second.roleId && first.knowledgeRefs.isEmpty)
            brainController.applyFixtureState(payload: mockPayload, role: mockRole, accountId: "corp_support_01")
            let overridesBeforeDefault = brainController.currentDraftBindings.overrides
            _ = brainController.perform(NSSelectorFromString("handleUseAsDefault"))
            check("role_shortcut_selects_default", brainController.currentDraftBindings.defaultRef?.roleId == mockRole.roleId && brainController.hasUnsavedBindingsChanges)
            check("role_shortcut_preserves_overrides", brainController.currentDraftBindings.overrides == overridesBeforeDefault)
        } catch {
            check("default_role_template_load", false, error.localizedDescription)
        }

        // Unsaved-role actions must not invoke preview or activation against an older revision.
        _ = brainController.perform(NSSelectorFromString("handleNewRole"))
        _ = brainController.perform(NSSelectorFromString("handleRunPreview"))
        brainController.selectTab(index: 5)
        func descendants(_ view: NSView) -> [NSView] {
            return [view] + view.subviews.flatMap { descendants($0) }
        }
        check("unsaved_role_preview_blocked", descendants(brainController.view).compactMap { ($0 as? NSTextView)?.string }.contains { $0.contains(L10n.t(.brainPageSaveDraftFirstNotice)) })
        _ = brainController.perform(NSSelectorFromString("handleActivate"))
        check("unsaved_role_activation_blocked", descendants(brainController.view).compactMap { ($0 as? NSTextField)?.stringValue }.contains { $0.contains("尚有未保存的修改") })
        let newMenu = brainController.agentMenu()
        let choices = newMenu.items.filter { $0.representedObject is String }
        check("agent_compact_switcher_includes_draft", choices.count == mockPayload.roles.count + 1 && choices.last?.state == .on)
        check("agent_no_fixed_list", !descendants(brainController.view).contains { $0 is NSSplitView })
        check("agent_short_labels", L10n.t(.termPersona) == "智能体" && newMenu.items.last?.title == "创建")
        if let other = choices.first, let action = other.action {
            _ = brainController.perform(action, with: other)
            check("unsaved_switch_is_blocked", brainController.agentMenu().items.first(where: { $0.state == .on })?.title == choices.last?.title)
        } else { check("agent_choice_wired", false) }
        brainController.applyFixtureState(payload: mockPayload, role: mockRole)
        let menu = brainController.agentMenu()
        check("agent_selected_checkmark", menu.items.first(where: { $0.state == .on })?.title == mockRole.name)
        check("agent_management_menu", brainController.actionsMenu().items.map(\.title).contains("删除"))
        let fileItem = brainController.actionsMenu().item(withTitle: L10n.t(.wsFiles))
        check("agent_local_files_menu", fileItem?.isEnabled == true && fileItem?.action == NSSelectorFromString("openLocalFiles"))
        for tab in [0, 3, 6] {
            brainController.selectTab(index: tab)
            let visibleButtons = brainController.shellPageActionViews().compactMap { $0 as? NSButton }.filter { !$0.isHidden }
            let saves = visibleButtons.filter { $0.title == "保存" }
            check("one_contextual_save_\(tab)", saves.count == 1 && saves.first?.action == NSSelectorFromString(tab == 3 ? "handleSaveBindingsDraft" : "handleSaveDraft"))
        }
        _ = brainController.perform(NSSelectorFromString("debugSkills"))
        check("skill_debug_opens", brainController.agentPanel.debugOpen)
        _ = brainController.perform(NSSelectorFromString("debugSkills"))
        check("skill_debug_closes", !brainController.agentPanel.debugOpen)
        _ = brainController.perform(NSSelectorFromString("handleArchiveRole"))
        check("delete_bound_role_blocked", descendants(brainController.view).compactMap { ($0 as? NSTextField)?.stringValue }.contains { $0.contains("无法删除：该智能体仍被会话配置引用") })
        brainController.selectTab(index: 0)
        if let item = menu.items.first(where: { ($0.representedObject as? String) == otherRole.roleId }), let action = item.action {
            check("menu_switch_dispatched", NSApp.sendAction(action, to: item.target, from: item))
            let until = Date().addingTimeInterval(2)
            while brainController.agentPanel.pins.skills != ["s2"] && Date() < until {
                RunLoop.current.run(until: Date().addingTimeInterval(0.02))
            }
            check("switch_sets_active_name", brainController.agentMenu().items.first(where: { $0.state == .on })?.title == otherRole.name)
            check("switch_updates_visible_header", descendants(brainController.view).compactMap { ($0 as? NSButton)?.title }.contains(otherRole.name))
            check("switch_populates_new_persona", descendants(brainController.view).compactMap { ($0 as? NSTextView)?.string }.contains(otherRole.persona))
            check("switch_resets_skills", brainController.agentPanel.pins.skills == ["s2"])
            let relaunched = BrainPageController(context: dummyContext, client: mockClient)
            _ = relaunched.view
            relaunched.updateUIWithListForTest(mockPayload)
            let deadline = Date().addingTimeInterval(3)
            while !relaunched.agentMenu().items.contains(where: { $0.state == .on }) && Date() < deadline {
                RunLoop.current.run(until: Date().addingTimeInterval(0.02))
            }
            check("last_agent_restored_without_rebinding",
                  relaunched.agentMenu().items.first(where: { $0.state == .on })?.title == otherRole.name &&
                  relaunched.currentDraftBindings.defaultRef?.roleId == "role_vip_service")

            brainController.selectTab(index: 6)
            let toggle = descendants(brainController.view).compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "s2" }
            toggle?.performClick(nil)
            check("skill_switch_changes_selection", toggle != nil && brainController.agentPanel.pins.skills.isEmpty)
        } else { check("second_agent_menu_item", false) }
        let emptyPayload = BrainListPayload(generation: 0, executionMode: "managed", roles: [])
        let defaultRole = try! BrainDefaultRoleTemplate.load(from: templateURL).makeRole()
        brainController.applyFixtureState(payload: emptyPayload, role: defaultRole)
        check("default_role_switcher", brainController.agentMenu().items.first?.title == defaultRole.name)
    }

    // 12b. Connector page + add wizard (mock brain-agent control)
    do {
        let fixtureDir = URL(fileURLWithPath: "target/brain_ui_fixtures")
        try? FileManager.default.createDirectory(at: fixtureDir, withIntermediateDirectories: true)
        let server = ConnectorMockServer()
        let client = BrainClient(configPath: "/tmp/mock_connectors.json", executor: { _, args, _ in
            guard let idx = args.firstIndex(of: "--request-json"), idx + 1 < args.count,
                  let data = args[idx + 1].data(using: .utf8),
                  let req = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
                return ControlRun(status: 0, output: Data(), timedOut: false)
            }
            let (status, body) = server.handle(req)
            let out = (try? JSONSerialization.data(withJSONObject: body)) ?? Data()
            return ControlRun(status: Int32(status), output: out, timedOut: false)
        })
        let page = ConnectorPageController(client: client)
        let frame = NSRect(x: 0, y: 0, width: 760, height: 720)
        let connWindow = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        connWindow.isReleasedWhenClosed = false
        let connHost = NSView(frame: frame)
        connHost.wantsLayer = true
        connHost.layer?.backgroundColor = Theme.Colors.pageBackground.cgColor
        connWindow.contentView = connHost
        let pageView = page.view
        pageView.translatesAutoresizingMaskIntoConstraints = false
        connHost.addSubview(pageView)
        NSLayoutConstraint.activate([
            pageView.topAnchor.constraint(equalTo: connHost.topAnchor),
            pageView.bottomAnchor.constraint(equalTo: connHost.bottomAnchor),
            pageView.leadingAnchor.constraint(equalTo: connHost.leadingAnchor),
            pageView.trailingAnchor.constraint(equalTo: connHost.trailingAnchor),
        ])
        func connDesc(_ v: NSView) -> [NSView] { [v] + v.subviews.flatMap { connDesc($0) } }
        func connWait(_ timeout: TimeInterval = 6, _ condition: () -> Bool) -> Bool {
            let until = Date().addingTimeInterval(timeout)
            while !condition() && Date() < until { RunLoop.current.run(until: Date().addingTimeInterval(0.02)) }
            return condition()
        }
        func connButton(_ id: String) -> NSButton? {
            // 页标题行操作由 Shell 托管；独立测试时从 shellPageActionViews() 取同一批按钮。
            let roots = [pageView] + page.shellPageActionViews()
            return roots.flatMap { connDesc($0) }.compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == id }
        }
        func connField(_ id: String) -> NSTextField? {
            connDesc(pageView).compactMap { $0 as? NSTextField }.first { $0.identifier?.rawValue == id }
        }
        func connSetField(_ id: String, _ value: String) {
            guard let field = connField(id) else { return }
            field.stringValue = value
            NotificationCenter.default.post(name: NSControl.textDidChangeNotification, object: field)
        }
        func connTexts() -> [String] {
            connDesc(pageView).compactMap { ($0 as? NSTextField)?.stringValue }
        }
        func connLayout() { connHost.layoutSubtreeIfNeeded() }
        func connRender(_ url: URL) -> Bool {
            connHost.frame = NSRect(origin: .zero, size: frame.size)
            connHost.layoutSubtreeIfNeeded()
            connWindow.display()
            guard let rep = connHost.bitmapImageRepForCachingDisplay(in: connHost.bounds) else { return false }
            connHost.cacheDisplay(in: connHost.bounds, to: rep)
            guard let png = rep.representation(using: .png, properties: [:]) else { return false }
            do { try png.write(to: url) } catch { return false }
            return ((try? Data(contentsOf: url))?.count ?? 0) > 10240
        }
        func connClick(_ id: String) {
            _ = connButton(id)?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.04))
            connLayout()
        }
        func connOpenWizard() -> Bool {
            guard let add = connButton("connectors.add") ?? connButton("connectors.empty.add") else { return false }
            add.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.06))
            connLayout()
            return connButton("connector.wizard.kind.gateway") != nil
        }
        connLayout()
        page.refresh()
        check("connector_page_loaded", connWait { connButton("connectors.empty.add") != nil })
        check("connector_page_header_actions", connButton("connectors.add") != nil && connButton("connectors.refresh") != nil)
        check("connector_page_empty_text", connTexts().contains("还没有连接器") && connTexts().contains(L10n.t(.connectorSubtitle)))
        check("connector_page_no_inline_title", !connTexts().contains("连接器"))
        let emptyURL = fixtureDir.appendingPathComponent("connector-page-empty.png")
        check("connector_page_empty_written", connRender(emptyURL))

        // MCP wizard: kind -> info (+ live validation) -> credential -> review -> read-only test -> done.
        check("connector_wizard_opens", connOpenWizard())
        check("connector_wizard_steps", connDesc(pageView).contains { $0.identifier?.rawValue == "connector.wizard.step.1" } && connDesc(pageView).contains { $0.identifier?.rawValue == "connector.wizard.step.4" })
        check("connector_wizard_next_disabled_before_kind", connButton("connector.wizard.next")?.isEnabled == false)
        connClick("connector.wizard.kind.mcp")
        check("connector_wizard_kind_selected", connButton("connector.wizard.next")?.isEnabled == true)
        connClick("connector.wizard.next")
        check("connector_wizard_info_fields", connField("connector.wizard.name") != nil && connField("connector.wizard.endpoint") != nil && connField("connector.wizard.merchant") == nil)
        connSetField("connector.wizard.name", "本地物流 MCP")
        connSetField("connector.wizard.endpoint", "http://example.com/mcp")
        connClick("connector.wizard.next")
        check("connector_wizard_invalid_endpoint", connWait { connTexts().contains { $0.contains("请输入 HTTPS 服务地址") } } && connButton("connector.wizard.saveAndTest") == nil)
        connSetField("connector.wizard.endpoint", "http://127.0.0.1:9090/mcp")
        connClick("connector.wizard.next")
        check("connector_wizard_credential_step", connWait { connButton("connector.wizard.saveAndTest") != nil })
        check("connector_wizard_loopback_no_token", connField("connector.wizard.token") == nil && connTexts().contains { $0.contains("本机测试接口无需令牌") })
        check("connector_wizard_draft_created", server.connections.count == 1 && (server.connections.first?["kind"] as? String) == "mcp" && (server.connections.first?["endpoint"] as? String) == "http://127.0.0.1:9090/mcp")
        connClick("connector.wizard.saveAndTest")
        check("connector_wizard_review_step", connWait { connButton("connector.wizard.selectAll") != nil && connButton("connector.wizard.approve") != nil })
        check("connector_wizard_review_meta", connTexts().contains { $0.contains("2025-11-25") && $0.contains("demo-mcp") })
        check("connector_wizard_tools_filtered", connButton("connector.wizard.tool.orders.read") != nil && connButton("connector.wizard.tool.orders.cancel") == nil && connButton("connector.wizard.tool.debug.dump") == nil)
        check("connector_wizard_tools_text", connTexts().contains { $0.contains("参数：order_ref* (string)") } && connTexts().contains { $0.contains("非只读或可能产生副作用的工具不可批准") })
        connButton("connector.wizard.tool.orders.read")?.performClick(nil)
        RunLoop.current.run(until: Date().addingTimeInterval(0.03))
        connClick("connector.wizard.approve")
        check("connector_wizard_approve_done", connWait { connTexts().contains { $0.contains("已启用 1 项只读工具") } && connTexts().contains("已批准") })
        check("connector_wizard_approved_test_ready", connButton("connector.wizard.testTool") != nil && connButton("connector.wizard.runTest") != nil && connDesc(pageView).compactMap { $0 as? NSTextView }.contains { $0.identifier?.rawValue == "connector.wizard.testArgs" && $0.string == "{}" })
        let reviewURL = fixtureDir.appendingPathComponent("connector-wizard-review.png")
        check("connector_wizard_review_written", connRender(reviewURL))
        connClick("connector.wizard.runTest")
        let outputReady = connWait {
            connDesc(pageView).compactMap { $0 as? NSTextView }.contains { $0.identifier?.rawValue == "connector.wizard.testOutput" && $0.string.contains("杭州转运中心") } || connTexts().contains { $0.contains("运单 10286 已到达杭州转运中心") }
        }
        check("connector_wizard_readonly_test", outputReady && (server.lastCall?["tool"] as? String) == "orders.read" && ((server.lastCall?["arguments"] as? [String: Any])?.isEmpty == true))
        connClick("connector.wizard.finish")
        check("connector_wizard_done_step", connWait { connButton("connector.wizard.done") != nil } && connTexts().contains { $0.contains("已添加连接器「本地物流 MCP」") })
        connClick("connector.wizard.done")
        check("connector_wizard_closed_and_listed", connWait { connButton("connector.wizard.done") == nil && connButton("connector.test.conn-1") != nil })

        // Gateway wizard: probe failure keeps the draft, refreshes the catalog, and retry succeeds with a fresh generation.
        check("connector_wizard_reopens", connOpenWizard())
        connClick("connector.wizard.kind.gateway")
        connClick("connector.wizard.next")
        check("connector_gateway_merchant_field", connField("connector.wizard.merchant") != nil)
        connSetField("connector.wizard.name", "失败网关")
        connSetField("connector.wizard.endpoint", "http://127.0.0.1:8080")
        connSetField("connector.wizard.merchant", "east")
        connClick("connector.wizard.next")
        check("connector_gateway_credential", connWait { connButton("connector.wizard.saveAndTest") != nil })
        let probesBefore = server.probeGenerations.count
        connClick("connector.wizard.saveAndTest")
        check("connector_probe_failure_notice", connWait { connTexts().contains { $0.contains("无法连接服务，请检查地址与网络") } })
        check("connector_probe_failure_retry", connWait { connButton("connector.wizard.saveAndTest")?.title == "重试测试" && connTexts().contains { $0.contains("草稿连接已保留") } })
        check("connector_probe_failure_status_refreshed", server.connections.contains { ($0["id"] as? String) == "conn-2" && ($0["status"] as? String) == "failed" } && connTexts().contains("连接失败"))
        connClick("connector.wizard.saveAndTest")
        check("connector_probe_retry_succeeds", connWait { connButton("connector.wizard.done") != nil })
        check("connector_probe_generations", server.probeGenerations.count == probesBefore + 2 && server.revisionConflicts == 0, "probes \(server.probeGenerations), conflicts \(server.revisionConflicts)")
        connClick("connector.wizard.done")
        check("connector_two_connections_listed", connWait { connButton("connector.test.conn-1") != nil && connButton("connector.test.conn-2") != nil })
        check("connector_card_content", connTexts().contains("本地物流 MCP") && connTexts().contains("失败网关") && connTexts().contains("已连接") && connTexts().contains("只读服务能力") && connTexts().contains("已批准 1 项只读工具") && !connTexts().contains("订单查询、物流追踪") && !connTexts().contains("订单与物流"))
        let listURL = fixtureDir.appendingPathComponent("connector-page.png")
        check("connector_page_written", connRender(listURL))
        if let filter = connDesc(pageView).compactMap({ $0 as? WorkspaceTabBar }).first(where: { $0.identifier?.rawValue == "connectors.filter" }) {
            func filterTab(_ tag: Int) -> NSButton? {
                connDesc(filter).compactMap { $0 as? NSButton }.first { $0.tag == tag }
            }
            check("connector_filter_tabs_present", filterTab(0) != nil && filterTab(1) != nil && filterTab(2) != nil && filterTab(3) != nil)
            filterTab(3)?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.03))
            connLayout()
            check("connector_filter_failed_empty", filter.selectedIndex == 3 && connTexts().contains("当前筛选下没有连接器") && connButton("connector.test.conn-1") == nil)
            filterTab(1)?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.03))
            connLayout()
            check("connector_filter_connected", filter.selectedIndex == 1 && connButton("connector.test.conn-1") != nil && connButton("connector.test.conn-2") != nil)
            filterTab(0)?.performClick(nil)
            RunLoop.current.run(until: Date().addingTimeInterval(0.03))
            connLayout()
        } else { check("connector_filter_present", false) }

        // Manage: rename only (endpoint/merchant immutable), generation-aware update.
        connClick("connector.manage.conn-2")
        check("connector_manage_opens", connWait { connField("connector.manage.name") != nil && connButton("connector.manage.saveName") != nil })
        check("connector_manage_immutable_hint", connTexts().contains { $0.contains("服务地址和商户标识创建后不可修改") })
        check("connector_manage_local_no_token", connField("connector.manage.token") == nil && connTexts().contains { $0.contains("本机测试接口无需令牌") })
        connSetField("connector.manage.name", "失败网关已改名")
        connClick("connector.manage.saveName")
        check("connector_manage_rename_saved", connWait { connTexts().contains("已保存展示名") && (server.connections.first { ($0["id"] as? String) == "conn-2" }?["name"] as? String) == "失败网关已改名" })
        let manageURL = fixtureDir.appendingPathComponent("connector-manage.png")
        check("connector_manage_written", connRender(manageURL))
        connClick("connector.manage.close")
        check("connector_manage_closed", connWait { connField("connector.manage.name") == nil && connButton("connector.test.conn-2") != nil && connTexts().contains("失败网关已改名") })

        // Cancel after connect must disconnect the draft (generation-aware) and remove it from the catalog.
        check("connector_wizard_reopens_for_cancel", connOpenWizard())
        connClick("connector.wizard.kind.gateway")
        connClick("connector.wizard.next")
        connSetField("connector.wizard.name", "草稿网关")
        connSetField("connector.wizard.endpoint", "http://127.0.0.1:8080")
        connSetField("connector.wizard.merchant", "east")
        connClick("connector.wizard.next")
        check("connector_draft_created", connWait { connButton("connector.wizard.saveAndTest") != nil } && server.connections.count == 3)
        let probesBeforeCancel = server.probeGenerations.count
        connClick("connector.wizard.cancel")
        check("connector_cancel_cleans_draft", connWait { connButton("connector.wizard.cancel") == nil && server.connections.count == 2 && !server.connections.contains { ($0["name"] as? String) == "草稿网关" } })
        check("connector_cancel_no_probe_no_conflict", server.probeGenerations.count == probesBeforeCancel && server.revisionConflicts == 0, "conflicts \(server.revisionConflicts)")

        // Agent editor: connector selector lists only connected instances; clearing it drops store skills.
        var panelResponse = #"{"account_id":"acct_mock","selection":{"skills":["s1"],"connection":"gw-1"},"catalog":{"generation":3,"disabled":[],"connection":{"id":"gw-1","merchant":"east","endpoint":"https://api.example.com/"},"connections":[{"id":"gw-1","kind":"readonly_gateway","name":"华东店订单","endpoint":"https://api.example.com/","merchant":"east","auth":"bearer","keychain_service":"Wbot.ReadOnly","status":"connected","status_message":"","last_checked_at":1700000000,"protocol_version":null,"server_name":null,"tools":[]},{"id":"mcp-2","kind":"mcp","name":"坏 MCP","endpoint":"https://bad.example/mcp","merchant":null,"auth":"bearer","keychain_service":"Wbot.MCP","status":"failed","status_message":"connection_failed","last_checked_at":1700000001,"protocol_version":null,"server_name":null,"tools":[]}],"skills":[{"name":"order-status","digest":"s1","body":"","version":"1.0.0","operation":"orders.read","triggers":["订单"],"description":""},{"name":"return-guide","digest":"s2","body":"","version":"1.0.0","operation":"knowledge.read","triggers":["退货"],"description":""}]}}"#
        let panelClient = BrainClient(configPath: "/tmp/mock_panel.json", executor: { _, _, _ in
            ControlRun(status: 0, output: Data(("{\"ok\":true,\"data\":" + panelResponse + "}").utf8), timedOut: false)
        })
        let panel = AgentPanel(.editor, client: panelClient)
        var panelNav = ""
        panel.navigate = { panelNav = $0 }
        panel.bind(BrainRoleRevision(roleId: "role_panel", revisionId: "rev_panel", name: "测试助手", persona: "测试"), account: "acct_mock", saved: true)
        let panelReady = connWait {
            connDesc(panel.view).compactMap { $0 as? NSPopUpButton }.contains { $0.identifier?.rawValue == "agent.connection" }
        }
        check("agent_panel_connector_loaded", panelReady)
        if let popup = connDesc(panel.view).compactMap({ $0 as? NSPopUpButton }).first(where: { $0.identifier?.rawValue == "agent.connection" }) {
            check("agent_panel_connector_only_connected", popup.numberOfItems == 2 && (popup.item(at: 0)?.title ?? "") == "选择服务账号" && (popup.item(at: 1)?.title ?? "").contains("华东店订单") && !popup.itemTitles.contains { $0.contains("坏 MCP") })
            check("agent_panel_connector_pin_applied", panel.pins.connection == "gw-1" && panel.pins.skills == ["s1"] && panel.summary.contains("华东店订单"))
            popup.selectItem(at: 0)
            _ = popup.sendAction(popup.action, to: popup.target)
            RunLoop.current.run(until: Date().addingTimeInterval(0.03))
            check("agent_panel_connector_cleared", panel.pins.connection == nil && panel.pins.skills.isEmpty)
            if let refreshed = connDesc(panel.view).compactMap({ $0 as? NSPopUpButton }).first(where: { $0.identifier?.rawValue == "agent.connection" }) {
                refreshed.selectItem(at: 1)
                _ = refreshed.sendAction(refreshed.action, to: refreshed.target)
                RunLoop.current.run(until: Date().addingTimeInterval(0.03))
                let toggle = connDesc(panel.view).compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "s1" }
                toggle?.performClick(nil)
                RunLoop.current.run(until: Date().addingTimeInterval(0.03))
                check("agent_panel_store_skill_enabled", panel.pins.connection == "gw-1" && panel.pins.skills == ["s1"] && panel.summary.contains("订单查询") && panel.summary.contains("华东店订单"))
            } else { check("agent_panel_store_skill_enabled", false) }
            let manageButton = connDesc(panel.view).compactMap { $0 as? NSButton }.first { $0.identifier?.rawValue == "agent.connection.manage" }
            manageButton?.performClick(nil)
            check("agent_panel_manage_navigates", panelNav == "connectors")
        } else { check("agent_panel_connector_only_connected", false) }
        panelResponse = #"{"account_id":"acct_mock","selection":{"skills":["s1"],"connection":"gw-1"},"catalog":{"generation":4,"disabled":[],"connection":{"id":"mcp-2","merchant":"","endpoint":"https://bad.example/mcp"},"connections":[{"id":"mcp-2","kind":"mcp","name":"坏 MCP","endpoint":"https://bad.example/mcp","merchant":null,"auth":"bearer","keychain_service":"Wbot.MCP","status":"failed","status_message":"connection_failed","last_checked_at":1700000001,"protocol_version":null,"server_name":null,"tools":[]}],"skills":[{"name":"order-status","digest":"s1","body":"","version":"1.0.0","operation":"orders.read","triggers":["订单"],"description":""},{"name":"return-guide","digest":"s2","body":"","version":"1.0.0","operation":"knowledge.read","triggers":["退货"],"description":""}]}}"#
        panel.refresh()
        let panelEmpty = connWait { connDesc(panel.view).compactMap { ($0 as? NSTextField)?.stringValue }.contains("尚未连接服务账号") }
        check("agent_panel_connector_no_connected", panelEmpty && panel.pins.connection == nil && panel.pins.skills.isEmpty && connDesc(panel.view).compactMap { $0 as? NSButton }.contains { $0.identifier?.rawValue == "agent.connection.manage" })
    }

    // 13. Real Rust control + Swift client contract integration
    if let realCfgPath = ProcessInfo.processInfo.environment["REAL_CONTROL_CONFIG"],
       FileManager.default.fileExists(atPath: realCfgPath) {
        print("--> Running Real Rust control + Swift client contract integration tests...")
        let realClient = BrainClient(configPath: realCfgPath, executor: runControlCommand)
        
        do {
            // 13.1 初始化 fresh 模式
            let initGen = try realClient.initialize(installation: "fresh")
            check("real_control_init", initGen >= 1, "generation should be >= 1")
            
            // 13.2 列表查询与模式验证
            let listPayload = try realClient.fetchList()
            check("real_control_list_mode", listPayload.executionMode == "managed")
            check("real_control_list_gen", listPayload.generation == initGen)
            
            // 验证真实控制通道只读权威白名单联系人投影（严格基于核心 BrainAccess 过滤，不凭名字造 ID）
            check("real_control_list_allowlist_status", listPayload.allowlistContactsStatus == "ready")
            check("real_control_list_allowlist_count", listPayload.allowlistContacts.count == 1)
            check("real_control_list_allowlist_id_exact", listPayload.allowlistContacts.first?.contactId == "c_contract")
            check("real_control_list_allowlist_name_exact", listPayload.allowlistContacts.first?.displayName == "契约联系人")
            check("real_control_list_allowlist_kind_exact", listPayload.allowlistContacts.first?.chatKind == "private")
            check("real_control_list_allowlist_id_ne_name", listPayload.allowlistContacts.first?.contactId != listPayload.allowlistContacts.first?.displayName)
            
            // 13.3 角色新建与保存
            var role = BrainRoleRevision(
                roleId: "contract_role_1",
                revisionId: "rev_c1",
                origin: "user",
                name: "契约测试角色",
                persona: "真实契约助手"
            )
            let genAfterSave = try realClient.saveRole(role, expectedGeneration: initGen)
            check("real_control_save_role_gen", genAfterSave > initGen)
            
            // 13.4 角色获取与真实解码
            let fetchedRole = try realClient.getRole(roleId: "contract_role_1")
            check("real_control_fetch_role_persona", fetchedRole.persona == "真实契约助手")
            check("real_control_fetch_role_name", fetchedRole.name == "契约测试角色")
            
            // 13.5 知识保存与修订/hash真实返回
            let knowledge = BrainKnowledgeRevision(
                knowledgeId: "k_contract_1",
                revisionId: "k_rev_1",
                title: "服务条款",
                text: "# 服务条款\n请勿违反规范。",
                sourceLabel: "docs"
            )
            let savedKnowledge = try realClient.saveKnowledge(knowledge, expectedGeneration: genAfterSave)
            check("real_control_save_knowledge_id", savedKnowledge.knowledgeId == "k_contract_1")
            check("real_control_save_knowledge_sha", savedKnowledge.contentSha256.count == 64)
            check("real_control_save_knowledge_gen", savedKnowledge.generation > genAfterSave)
            
            // 13.6 角色引用知识后再次保存
            role.knowledgeRefs = [BrainKnowledgeRef(
                knowledgeId: savedKnowledge.knowledgeId,
                revisionId: savedKnowledge.revisionId,
                contentSha256: savedKnowledge.contentSha256
            )]
            role.revisionId = "rev_c2"
            role.parentRevisionId = "rev_c1"
            let genAfterRef = try realClient.saveRole(role, expectedGeneration: savedKnowledge.generation)
            check("real_control_save_role_ref_gen", genAfterRef > savedKnowledge.generation)
            
            // 13.7 绑定保存与白名单/CAS隔离契约测试
            // 13.7.1 尝试使用非白名单非法 contact_id 保存覆盖，必须严格被拒绝 (not_found/非法参数)
            var illegalContactRejected = false
            do {
                let illegalBindings = BrainBindingSet(
                    defaultRef: BrainRoleRef(roleId: "contract_role_1", revisionId: "rev_c2"),
                    overrides: [
                        BrainOverride(contactId: "illegal_contact_999", chatKind: "private", roleId: "contract_role_1", revisionId: "rev_c2")
                    ]
                )
                _ = try realClient.saveBindings(draft: illegalBindings, expectedGeneration: genAfterRef)
            } catch {
                illegalContactRejected = true
            }
            check("real_control_reject_unauthorized_override", illegalContactRejected)

            // 13.7.2 保存真实白名单联系人 c_contract 覆盖
            let realBindings = BrainBindingSet(
                defaultRef: BrainRoleRef(roleId: "contract_role_1", revisionId: "rev_c2"),
                overrides: [
                    BrainOverride(contactId: "c_contract", chatKind: "private", roleId: "contract_role_1", revisionId: "rev_c2")
                ]
            )
            let genAfterBind = try realClient.saveBindings(draft: realBindings, expectedGeneration: genAfterRef)
            check("real_control_save_bindings_gen", genAfterBind > genAfterRef)

            // 13.7.3 校验草稿已持久化该 override 且未激活前仅作为草稿
            let payloadAfterBind = try realClient.fetchList()
            check("real_control_draft_has_c_contract", payloadAfterBind.draft?.overrides.first?.contactId == "c_contract")
            check("real_control_active_still_empty_before_activate", payloadAfterBind.active?.overrides.isEmpty ?? true)

            // 13.7.4 绑定保存 CAS 冲突测试：错误期望代次必须抛出异常
            var bindingConflictCaught = false
            do {
                _ = try realClient.saveBindings(draft: realBindings, expectedGeneration: 99999)
            } catch let err as NSError {
                bindingConflictCaught = true
                check("real_control_binding_conflict_code", err.userInfo["error_code"] as? String == "revision_conflict" || err.localizedDescription.contains("conflict"))
            }
            check("real_control_binding_conflict_caught", bindingConflictCaught)
            
            // 13.8 激活与回退
            let genAfterAct = try realClient.activate(expectedGeneration: genAfterBind)
            check("real_control_activate_gen", genAfterAct > genAfterBind)
            let activePayload = try realClient.fetchList()
            let activeRole = activePayload.roles.first { $0.roleId == role.roleId }
            check("real_role_name_is_loaded", activeRole?.name == role.name)
            check("real_enabled_role_not_shown_as_draft", activeRole?.activeRevisionId == "rev_c2" && activeRole?.hasDraftChanges == false)
            check("real_role_active_scope_count", activeRole?.activeBindingCount == 2)
            let emptyActivation = BrainPageLogic.activationBindings(role: role, bindings: BrainBindingSet(defaultRef: nil, overrides: []))
            check("activate_selected_role_cannot_leave_empty_scope", emptyActivation.defaultRef?.roleId == role.roleId && emptyActivation.defaultRef?.revisionId == role.revisionId)
            var newerRole = role
            newerRole.revisionId = "rev_new"
            let updatedActivation = BrainPageLogic.activationBindings(role: newerRole, bindings: realBindings)
            check("activation_advances_bound_role_revision", updatedActivation.defaultRef?.revisionId == "rev_new" && updatedActivation.overrides.first?.revisionId == "rev_new")
            var dedicatedOnly = realBindings
            dedicatedOnly.defaultRef = BrainRoleRef(roleId: "another_role", revisionId: "another_rev")
            let dedicatedActivation = BrainPageLogic.activationBindings(role: newerRole, bindings: dedicatedOnly)
            check("activation_preserves_other_default", dedicatedActivation.defaultRef == dedicatedOnly.defaultRef)

            
            // 产生第二个激活历史世代以验证合法回退
            let genAfterBind2 = try realClient.saveBindings(draft: realBindings, expectedGeneration: genAfterAct)
            let genAfterAct2 = try realClient.activate(expectedGeneration: genAfterBind2)
            check("real_control_activate2_gen", genAfterAct2 > genAfterAct)
            
            // 回退到前一个已激活的世代 genAfterAct
            let genAfterRoll = try realClient.rollback(targetGeneration: genAfterAct, expectedGeneration: genAfterAct2)
            check("real_control_rollback_gen", genAfterRoll > genAfterAct2)
            
            // 13.9 assemble_only 合成预览
            let previewRes = try realClient.preview(roleId: "contract_role_1", text: "请问服务条款是什么？")
            check("real_control_preview_cost", previewRes.costIncurred == false)
            check("real_control_preview_content", previewRes.snapshot?.compiledText.contains("真实契约助手") == true)
            
            // 13.10 真实轮次详情查询与字段解码
            if let testTurnId = ProcessInfo.processInfo.environment["REAL_CONTROL_TEST_TURN_ID"] {
                let turnDetail = try realClient.turnDetail(turnId: testTurnId)
                check("real_control_turn_id", turnDetail.turnId == testTurnId)
                check("real_control_turn_contact", !turnDetail.contactId.isEmpty)
                check("real_control_turn_decision", turnDetail.decision != nil)
                check("real_control_turn_snapshot", turnDetail.snapshot != nil)
            }
            
            // 13.11 CAS 冲突验证：期望错误世代，必须抛出异常并保留数据
            var conflictCaught = false
            do {
                _ = try realClient.saveRole(role, expectedGeneration: 99999)
            } catch let err as NSError {
                conflictCaught = true
                check("real_control_conflict_code", err.userInfo["error_code"] as? String == "revision_conflict" || err.localizedDescription.contains("conflict") || err.localizedDescription.contains("revision_conflict"))
            }
            check("real_control_conflict_caught", conflictCaught)

            let account = listPayload.accountId!
            let library = try realClient.agent(["op":"list"], as: AgentLibrary.self)
            check("agent_catalog_account", library.account_id == account && library.catalog.skills.count == 5)
            check("agent_catalog_operations", Set(library.catalog.skills.map { $0.operation }) ==
                Set(["calc", "datetime", "handoff", "web.search", "browser.read"]))
            check("web_opt_in", library.selection.skills.isEmpty && library.catalog.skills.filter {
                $0.operation == "web.search" || $0.operation == "browser.read"
            }.allSatisfy { !$0.requiresStore && $0.title != $0.name && !$0.subtitle.isEmpty })
            check("builtin_basic_skills_metadata", library.catalog.skills.filter {
                ["calc", "datetime", "handoff"].contains($0.operation)
            }.count == 3 && library.catalog.skills.filter {
                ["calc", "datetime", "handoff"].contains($0.operation)
            }.allSatisfy { !$0.requiresStore && $0.title != $0.name && !$0.subtitle.isEmpty })
            let skill = library.catalog.skills.first(where: { $0.operation == "calc" })!
            let selection = AgentPins(skills: [skill.digest]).request
            role.parentRevisionId = "rev_c2"
            role.revisionId = "rev_c3"
            var files = AgentDocuments()
            files.update(.identity, "身份验证样例")
            files.update(.soul, "性格验证样例")
            files.update(.memory, "记忆验证样例")
            role.persona = files.persona
            let saved = try realClient.saveRole(role, expectedGeneration: genAfterRoll, agentSelection: selection, account: account)
            let workspaceRoot = URL(fileURLWithPath: realCfgPath).deletingLastPathComponent().resolvingSymlinksInPath()
            let sourceDir = workspaceRoot.appendingPathComponent("资料")
            let templateDir = workspaceRoot.appendingPathComponent("模板")
            let outputDir = workspaceRoot.appendingPathComponent("销售助手")
            for dir in [sourceDir, templateDir, outputDir] {
                try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            }
            func local(_ op: String, _ body: [String:Any] = [:], generation: Int = 1) throws -> WorkspaceResult {
                var request = body
                request["op"] = op
                request["generation"] = generation
                request["role_id"] = role.roleId
                request["account_id"] = account
                return try realClient.workspace(request)
            }
            let ws = try local("save", ["sources":[sourceDir.path], "templates":[templateDir.path], "output":outputDir.path], generation: 0)
            let reload = try local("get")
            check("workspace_local_config", ws.generation == 1 && reload.output == outputDir.path, "generation \(String(describing: ws.generation)), actual \(reload.output ?? "-"), expected \(outputDir.path)")
            let order = try local("order", ["format":"xlsx", "table":"客户,产品,数量\n{{客户}},咖啡,3"])
            let templateURL = templateDir.appendingPathComponent("PI.xlsx")
            try FileManager.default.copyItem(atPath: order.path!, toPath: templateURL.path)
            let inspected = try local("inspect", ["path":templateURL.path])
            check("workspace_template_keys", inspected.fields == ["客户"])
            let pi = try local("fill", ["path":templateURL.path, "digest":inspected.digest!, "values":["客户":"甲 & 乙"]])
            let sample = sourceDir.appendingPathComponent("核对.xlsx")
            try FileManager.default.copyItem(atPath: pi.path!, toPath: sample.path)
            let filePreview = try local("preview", ["path":sample.path])
            check("workspace_output", pi.path != order.path && pi.path!.hasPrefix(outputDir.path + "/") &&
                  filePreview.text?.contains("甲 & 乙") == true && FileManager.default.contentsEqual(atPath: order.path!, andPath: templateURL.path))
            do {
                _ = try local("preview", ["path":pi.path!])
                check("workspace_reject_output_as_input", false)
            } catch { check("workspace_reject_output_as_input", true) }
            let old = try JSONDecoder().decode(WorkspaceResult.self, from: Data(#"{"catalog":{},"selection":{}}"#.utf8))
            check("workspace_reject_old_core", !old.matches("get") && !old.matches("save"))
            _ = try local("save", ["sources":[],"templates":[]])
            var picks = [URL]()
            var prompts = [Bool]()
            let panel = AgentWorkspace(client: realClient) { picker in
                prompts.append(picker.canChooseDirectories)
                return picks.isEmpty ? [] : [picks.removeFirst()]
            }
            let frame = NSRect(x: 0, y: 0, width: 660, height: 760)
            let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
            let host = NSView(frame: frame)
            host.wantsLayer = true
            host.layer?.backgroundColor = Theme.Colors.pageBackground.cgColor
            window.contentView = host
            host.addSubview(panel.view)
            NSLayoutConstraint.activate([
                panel.view.topAnchor.constraint(equalTo: host.topAnchor, constant: 16),
                panel.view.leadingAnchor.constraint(equalTo: host.leadingAnchor, constant: 16),
                panel.view.trailingAnchor.constraint(equalTo: host.trailingAnchor, constant: -16)
            ])
            func children(_ parent: NSView) -> [NSView] {
                [parent] + parent.subviews.flatMap { children($0) }
            }
            func waitButton(_ match: (NSButton) -> Bool) -> NSButton? {
                let until = Date().addingTimeInterval(4)
                repeat {
                    RunLoop.current.run(until: Date().addingTimeInterval(0.025))
                    if let b = children(host).compactMap({ $0 as? NSButton }).first(where: match) { return b }
                } while Date() < until
                return nil
            }
            panel.bind(account: account, role: role.roleId)
            panel.show(.directories)
            check("workspace_panel_loaded", waitButton { $0.title == L10n.t(.wsChoose) } != nil)
            func waitFor(_ condition: () -> Bool) -> Bool {
                let until = Date().addingTimeInterval(5)
                while !condition() && Date() < until { RunLoop.current.run(until: Date().addingTimeInterval(0.025)) }
                return condition()
            }
            func hasFileActions() -> Bool {
                let titles = [L10n.t(.wsPreview), L10n.t(.wsUse), L10n.t(.wsOrder)]
                return children(host).compactMap { $0 as? NSButton }.contains { titles.contains($0.title) }
            }
            check("workspace_settings_only", !hasFileActions())
            host.layoutSubtreeIfNeeded()
            let chooseButtons = children(host).compactMap { $0 as? NSButton }.filter { $0.title == L10n.t(.wsChoose) }
            let rightEdges = chooseButtons.map { $0.convert($0.bounds, to:host).maxX }
            check("workspace_choosers_aligned", rightEdges.count == 3 && rightEdges.allSatisfy { abs($0 - (host.bounds.width - 35)) <= 6 }, "right edges \(rightEdges)")
            check("workspace_directory_width", chooseButtons.count == 3 && chooseButtons.allSatisfy { $0.bounds.width <= 90 && $0.convert($0.bounds,to:host).minX > host.bounds.width / 2 })
            let emptyFrame = NSRect(x:0,y:host.bounds.height - 325,width:host.bounds.width,height:325)
            if let rep = host.bitmapImageRepForCachingDisplay(in: emptyFrame) {
                host.cacheDisplay(in: emptyFrame, to: rep)
                try rep.representation(using:.png,properties:[:])?.write(to: URL(fileURLWithPath:"target/brain_ui_fixtures/workspace-empty.png"))
            }
            let defaults = try local("get").defaults!
            func chooseButton(_ tag: Int) -> NSButton? {
                waitButton { $0.title == L10n.t(.wsChoose) && $0.tag == tag }
            }
            func displays(_ path: String) -> Bool {
                children(host).compactMap { $0 as? NSButton }.contains { $0.toolTip == path }
            }
            check("workspace_default_paths_displayed", displays(defaults.sources) && displays(defaults.templates) &&
                  displays(defaults.output) && defaults.output.contains("/Downloads/Wbot/"))
            let paths = children(host).compactMap { $0 as? NSButton }.filter {
                [defaults.sources, defaults.templates, defaults.output].contains($0.toolTip ?? "")
            }
            check("workspace_paths_full_line", paths.count == 3 && paths.allSatisfy { button in
                guard let label = button.subviews.compactMap({ $0 as? NSTextField }).first else { return false }
                return label.frame.height >= label.intrinsicContentSize.height &&
                    label.visibleRect.height >= label.frame.height - 1 && label.frame.minY >= 3 &&
                    abs(label.frame.midY - button.bounds.midY) <= 1 && label.lineBreakMode == .byTruncatingMiddle &&
                    button.hitTest(NSPoint(x: button.frame.midX, y: button.frame.midY)) === button
            }, "frames \(paths.map { $0.frame })")
            chooseButton(0)?.performClick(nil)
            let afterCancel = try local("get")
            check("workspace_cancel_keeps_defaults", prompts == [true] && afterCancel.output == nil && afterCancel.generation == 2)
            let defaultSource = try local("folder", ["group":"sources"], generation:2)
            let defaultTemplate = try local("folder", ["group":"templates"], generation:2)
            let price = URL(fileURLWithPath:defaultSource.path!).appendingPathComponent("价格.xlsx")
            let quote = URL(fileURLWithPath:defaultTemplate.path!).appendingPathComponent("报价.xlsx")
            try FileManager.default.copyItem(atPath:sample.path, toPath:price.path)
            try FileManager.default.copyItem(atPath:templateURL.path, toPath:quote.path)
            prompts = []
            picks = [price]
            panel.show(.files)
            check("workspace_files_no_settings", !displays(defaults.sources))
            waitButton { $0.title == L10n.t(.wsPreview) }?.performClick(nil)
            check("workspace_click_to_preview", waitFor { children(host).compactMap { $0 as? NSTextView }.contains { $0.string.contains("甲 & 乙") } } && prompts == [false])
            prompts = []
            picks = [quote]
            waitButton { $0.title == L10n.t(.wsUse) }?.performClick(nil)
            check("workspace_click_to_fill", waitButton { $0.title == L10n.t(.wsGenerate) } != nil && prompts == [false])
            panel.show(.directories)
            check("workspace_form_hidden", !hasFileActions() && !children(host).compactMap { $0 as? NSButton }.contains { $0.title == L10n.t(.wsGenerate) })
            for (tag, url) in [(0,sourceDir),(100,templateDir),(200,outputDir)] {
                picks = [url]
                chooseButton(tag)?.performClick(nil)
                check("workspace_change_folder_\(tag)", waitFor { displays(url.path) })
            }
            let persisted = try local("get")
            check("workspace_ui_persisted", persisted.sources == [sourceDir.path] && persisted.templates == [templateDir.path] && persisted.output == outputDir.path)
            let clearOutput = children(host).compactMap { $0 as? NSButton }.first { $0.tag == 2 && $0.toolTip == L10n.t(.wsRestore) }
            clearOutput?.performClick(nil)
            check("workspace_restore_output", waitFor { displays(defaults.output) } && displays(sourceDir.path) && displays(templateDir.path))
            prompts = []
            picks = []
            panel.show(.files)
            waitButton { $0.title == L10n.t(.wsOrder) }?.performClick(nil)
            check("workspace_click_to_order", waitButton { $0.title == L10n.t(.wsGenerate) } != nil && prompts.isEmpty)
            let editor = children(host).compactMap { $0 as? NSTextView }.first { $0.isEditable }
            editor?.string = "SKU\tQTY\n0001\t3"
            let generate = waitButton { $0.title == L10n.t(.wsGenerate) }
            generate?.performClick(nil)
            let link = waitButton { $0.toolTip?.contains(defaults.output + "/") == true }
            let generatedPath = link?.toolTip?.components(separatedBy: "\n").last ?? ""
            check("workspace_panel_local_link", link?.action == NSSelectorFromString("reveal") && generatedPath.hasSuffix(".xlsx") && FileManager.default.fileExists(atPath: generatedPath))
            let selector = children(host).compactMap { $0 as? NSSegmentedControl }.first
            check("workspace_export_formats", selector?.segmentCount == 3 && selector?.label(forSegment: 1) == "CSV" && selector?.label(forSegment: 2) == "TSV")
            host.layoutSubtreeIfNeeded()
            if let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
                host.cacheDisplay(in: host.bounds, to: rep)
                try rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath:"target/brain_ui_fixtures/workspace.png"))
            }
            panel.show(.directories)
            check("workspace_link_hidden", !hasFileActions() && link?.window == nil && displays(defaults.output))
            panel.show(.files)
            check("workspace_link_reappears", link?.window === window)
            panel.bind(account: account, role: nil)
            check("workspace_panel_clears_on_switch", !children(host).compactMap { $0 as? NSButton }.contains { $0.toolTip?.contains(defaults.output) == true })
            panel.bind(account: account, role: role.roleId)
            panel.show(.directories)
            check("workspace_reopened_paths", waitFor { displays(sourceDir.path) && displays(templateDir.path) && displays(defaults.output) })
            panel.view.removeFromSuperview()
            let nested = sourceDir.appendingPathComponent("产品资料")
            try FileManager.default.createDirectory(at: nested, withIntermediateDirectories: true)
            let input = workspaceRoot.appendingPathComponent("产品说明.txt")
            try "只读资料示例".write(to: input, atomically: true, encoding: .utf8)
            let libraryPanel = AgentWorkspace(client: realClient, page: .knowledge) { picker in
                prompts.append(picker.canChooseDirectories)
                return [input]
            }
            host.addSubview(libraryPanel.view)
            NSLayoutConstraint.activate([
                libraryPanel.view.topAnchor.constraint(equalTo: host.topAnchor, constant: 16),
                libraryPanel.view.leadingAnchor.constraint(equalTo: host.leadingAnchor, constant: 16),
                libraryPanel.view.trailingAnchor.constraint(equalTo: host.trailingAnchor, constant: -16)
            ])
            libraryPanel.bind(account: account, role: role.roleId)
            libraryPanel.refreshIfNeeded()
            let upload = waitButton { $0.title == L10n.t(.wsUpload) }
            check("library_bound_to_custom_root", upload != nil && displays("核对.xlsx") && displays("产品资料") && !displays("价格.xlsx"))
            prompts = []
            upload?.performClick(nil)
            let imported = waitButton { $0.title == input.lastPathComponent }
            let target = sourceDir.appendingPathComponent(input.lastPathComponent)
            check("library_upload_local_copy", imported != nil && prompts == [false] && FileManager.default.contentsEqual(atPath:input.path, andPath:target.path))
            host.layoutSubtreeIfNeeded()
            let libraryFrame = NSRect(x:0,y:host.bounds.height - 245,width:host.bounds.width,height:245)
            if let rep = host.bitmapImageRepForCachingDisplay(in: libraryFrame) {
                host.cacheDisplay(in: libraryFrame, to: rep)
                try rep.representation(using:.png,properties:[:])?.write(to: URL(fileURLWithPath:"target/brain_ui_fixtures/knowledge-library.png"))
            }
            imported?.performClick(nil)
            check("library_preview_read_only", waitFor { children(host).compactMap { $0 as? NSTextView }.contains { !$0.isEditable && $0.string == "只读资料示例" } })
            waitButton { $0.toolTip == L10n.t(.wsBack) }?.performClick(nil)
            try "新内容".write(to: input, atomically: true, encoding: .utf8)
            waitButton { $0.title == L10n.t(.wsUpload) }?.performClick(nil)
            let duplicate = waitFor { children(host).compactMap { $0 as? NSTextField }.contains { $0.stringValue == L10n.t(.wsExists) } }
            check("library_existing_unchanged", duplicate && (try? String(contentsOf: target, encoding:.utf8)) == "只读资料示例")
            waitButton { $0.title == "产品资料" }?.performClick(nil)
            check("library_subfolder_empty", waitFor { children(host).compactMap { $0 as? NSTextField }.contains { $0.stringValue == L10n.t(.wsEmpty) } })
            waitButton { $0.toolTip == L10n.t(.wsBack) }?.performClick(nil)
            check("library_back_to_root", waitButton { $0.title == "核对.xlsx" } != nil)
            let currentSettings = try local("get")
            let libraryGen = currentSettings.generation!
            check("library_off_by_default", currentSettings.retrieval == false)
            let restricted = try local("library", ["enabled":true, "index":0, "name":"产品说明.txt", "grant":["contacts":["c_contract"]]], generation:libraryGen)
            let synced = try local("sync", generation:restricted.generation!)
            check("library_indexed_authorized_only", restricted.retrieval == true && synced.changed == 1)
            libraryPanel.invalidateSettings()
            check("library_status_ready", waitFor {
                children(host).compactMap { $0 as? NSTextField }.contains { $0.stringValue == L10n.t(.kbReady) }
            })
            let restrictedScope = waitButton { $0.title.hasPrefix(L10n.t(.kbContacts)) }
            check("library_scope_shown", restrictedScope != nil && children(host).compactMap { $0 as? NSButton }.contains { $0.title.hasPrefix(L10n.t(.kbLocal)) })
            host.layoutSubtreeIfNeeded()
            let scopeFrame = NSRect(x:0,y:host.bounds.height - 292,width:host.bounds.width,height:292)
            if let rep = host.bitmapImageRepForCachingDisplay(in: scopeFrame) {
                host.cacheDisplay(in: scopeFrame, to: rep)
                try rep.representation(using:.png,properties:[:])?.write(to: URL(fileURLWithPath:"target/brain_ui_fixtures/knowledge-scope.png"))
            }
            waitButton { $0.title == L10n.t(.kbEnable) }?.performClick(nil)
            check("library_toggle_off", waitFor { (try? local("get"))?.retrieval == false })
            libraryPanel.bind(account: account, role: nil)
            check("library_clears_on_switch", !displays("核对.xlsx") && !displays(input.lastPathComponent))
            let agent = try realClient.getRole(roleId: role.roleId)
            let ref = ["role_id": role.roleId, "revision_id": agent.revisionId]
            let reread = try realClient.agent(["account_id":account, "role":ref], as: AgentLibrary.self)
            check("agent_selection_roundtrip", agent.revisionId.hasPrefix("ag2_") && reread.selection.skills == [skill.digest])
            let trace = try realClient.agent(["op":"preview","account_id":account,"role":ref,"selection":selection,"text":"计算 1+1"], as: [String:String].self)
            check("agent_calc_simulation", trace["state"] == "matched" && trace["operation"] == "calc" && trace["reply"] == "计算结果：1+1 = 2")
            let bindings = BrainPageLogic.activationBindings(role: agent, bindings: realBindings)
            let bound = try realClient.saveBindings(draft: bindings, expectedGeneration: saved)
            _ = try realClient.activate(expectedGeneration: bound)
            let active = try realClient.fetchList()
            check("agent_release_activated", active.active?.defaultRef?.revisionId == agent.revisionId)
            let published = try realClient.getRole(roleId: role.roleId, revisionId: agent.revisionId)
            check("agent_docs_reloaded", AgentDocuments(persona: published.persona) == files)
            let compiled = try realClient.preview(roleId: role.roleId, revisionId: published.revisionId, text: "测试").snapshot?.compiledText ?? ""
            check("workspace_not_in_agent_prompt", !compiled.contains(workspaceRoot.path) && !compiled.contains("甲 & 乙"))
            check("agent_docs_snapshot", AgentFile.allCases.allSatisfy { compiled.contains($0.rawValue) } &&
                  ["身份验证样例", "性格验证样例", "记忆验证样例", "builtin-facts-v1"].allSatisfy { compiled.contains($0) })
            let previous = try realClient.getRole(roleId: role.roleId, revisionId: "rev_c2")
            check("agent_docs_history_unchanged", previous.persona == "真实契约助手")
            let pinned = try realClient.agent(["account_id":account, "role":ref], as: AgentLibrary.self)
            check("agent_release_retains_pins", pinned.selection.skills == [skill.digest])

            // 好友记忆：真实 control 命令与隔离
            let memoryList = try realClient.fetchFriendMemoryList(roleId: role.roleId)
            check("real_control_memory_friend_listed", memoryList.friends.contains { $0.contactId == "c_contract" })
            try realClient.addFriendMemory(roleId: role.roleId, contactId: "c_contract", category: "preference", content: "偏好工作日傍晚收货")
            let memoryDetail = try realClient.fetchFriendMemory(roleId: role.roleId, contactId: "c_contract")
            check("real_control_memory_added", memoryDetail.entries.count == 1 && memoryDetail.entries[0].content == "偏好工作日傍晚收货" && memoryDetail.entries[0].locked)
            if let first = memoryDetail.entries.first {
                try realClient.updateFriendMemory(roleId: role.roleId, contactId: "c_contract", entryId: first.entryId, expectedVersion: first.version, category: "fact", content: "更新后的好友记忆内容")
                let updated = try realClient.fetchFriendMemory(roleId: role.roleId, contactId: "c_contract")
                check("real_control_memory_updated", updated.entries.first?.content == "更新后的好友记忆内容" && updated.entries.first?.version == 2)
                // Unknown / other role is rejected rather than exposing this friend's memory.
                var unknownRoleRejected = false
                do {
                    _ = try realClient.fetchFriendMemory(roleId: "role_not_this_one", contactId: "c_contract")
                } catch {
                    unknownRoleRejected = true
                }
                check("real_control_memory_other_role_rejected", unknownRoleRejected)
            }
            try realClient.setFriendMemoryAuto(roleId: role.roleId, enabled: true)
            let afterAuto = try realClient.fetchFriendMemoryList(roleId: role.roleId)
            check("real_control_memory_auto", afterAuto.autoSummarize)
            let preview = try realClient.previewFriendMemory(roleId: role.roleId, contactId: "c_contract")
            check("real_control_memory_preview", preview.entries.count == 1 && preview.bytes > 0)
            try realClient.clearFriendMemory(roleId: role.roleId, contactId: "c_contract")
            let cleared = try realClient.fetchFriendMemory(roleId: role.roleId, contactId: "c_contract")
            check("real_control_memory_cleared", cleared.entries.isEmpty && cleared.summarizedThroughSeq == cleared.latestSeq)
            
        } catch {
            check("real_control_pipeline_success", false, "Pipeline failed with error: \(error)")
        }
    }

    // 14. AC7 历史版本：旧版本未保存完整草稿、如实展示已存内容、对比与回滚缺的部分标明缺失
    do {
        let legacyHistoryJson = """
        {
            "generation": 3,
            "generations": [
                {
                    "generation": 1,
                    "at": 1690000000,
                    "active": {
                        "default": { "role_id": "role_legacy", "revision_id": "rev_old_1" },
                        "overrides": []
                    },
                    "draft": null
                },
                {
                    "generation": 2,
                    "at": 1690003600,
                    "active": {
                        "default": { "role_id": "role_sales", "revision_id": "rev_sales_1" },
                        "overrides": []
                    },
                    "draft": {
                        "default": { "role_id": "role_sales", "revision_id": "rev_sales_2" },
                        "overrides": []
                    }
                }
            ],
            "versions": [
                {
                    "revision_id": "rev_old_1",
                    "role_id": "role_legacy",
                    "is_draft": false,
                    "content": {
                        "name": "旧版简单客服",
                        "persona": null,
                        "tone": "正式",
                        "goals": null,
                        "rules": null
                    }
                },
                {
                    "revision_id": "rev_sales_2",
                    "role_id": "role_sales",
                    "is_draft": true,
                    "content": {
                        "name": "销售助手新版",
                        "persona": "热情专业的导购",
                        "tone": "热情",
                        "goals": ["引导购买"],
                        "rules": ["不能虚假宣传"]
                    }
                }
            ]
        }
        """
        guard let hist = try? BrainPageLogic.parseHistoryPayload(jsonString: legacyHistoryJson) else {
            check("ac7_parse_history_payload", false, "Failed to parse legacy history payload")
            return 1
        }
        check("ac7_parse_generations_count", hist.generations?.count == 2)
        let gen1 = hist.generations![0]
        check("ac7_legacy_gen1_draft_is_nil", gen1.draft == nil)
        check("ac7_legacy_gen1_active_exists", gen1.active?.defaultRef?.roleId == "role_legacy")

        // 验证两版本对比：旧版本缺失 persona, goals, rules 时，标明「此版本未保存完整草稿，仅显示已保存的内容」且缺失字段标注 [缺失]
        let v1 = hist.versions![0]
        let v2 = hist.versions![1]
        let diff = BrainPageLogic.compareVersions(v1: v1, v2: v2)
        check("ac7_diff_contains_incomplete_draft_notice", diff.contains("此版本未保存完整草稿，仅显示已保存的内容"))
        check("ac7_diff_marks_missing_persona", diff.contains("[- 左]: [缺失]"))
        check("ac7_diff_marks_missing_goals", diff.contains("[缺失] -> [引导购买]"))
        check("ac7_diff_marks_missing_rules", diff.contains("[缺失] -> [不能虚假宣传]"))
        check("ac7_diff_displays_existing_name", diff.contains("• 角色名称: [旧版简单客服] -> [销售助手新版]"))
    }

    print("\nTotal passed: \(passed), failed: \(failed)")
    return failed == 0 ? 0 : 1
}

exit(runTests())
