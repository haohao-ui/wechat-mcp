import AppKit
import Foundation

// MARK: - Connector models (unified catalog: read-only gateway + remote MCP)

enum ConnectorKind: String, CaseIterable {
    case readonlyGateway = "readonly_gateway"
    case mcp = "mcp"

    init(raw: String) {
        self = ConnectorKind(rawValue: raw) ?? .readonlyGateway
    }

    var title: String {
        self == .mcp ? L10n.t(.connectorKindMcp) : L10n.t(.connectorKindGateway)
    }
    var fullTitle: String {
        self == .mcp ? L10n.t(.connectorKindMcp) : L10n.t(.connectorKindGatewayFull)
    }
    var badge: String {
        self == .mcp ? L10n.t(.connectorKindMcpBadge) : L10n.t(.connectorKindGatewayBadge)
    }
    var scopeDescription: String {
        self == .mcp ? L10n.t(.connectorKindMcpDesc) : L10n.t(.connectorKindGatewayDesc)
    }
    var symbol: String {
        self == .mcp ? "link" : "shippingbox"
    }
    var color: NSColor {
        self == .mcp ? NSColor(hex: "#5B5BD6") : Theme.Colors.brand
    }
    var endpointPlaceholder: String {
        self == .mcp ? "https://host/mcp" : "https://api.example.com"
    }
    var endpointHint: String {
        self == .mcp ? L10n.t(.connectorEndpointHintMcp) : L10n.t(.connectorEndpointHintGateway)
    }
    var keychainService: String {
        KeychainStore.service(for: self)
    }
}

enum ConnectorStatus: String {
    case unverified
    case connected
    case failed
    case needsAuthorization = "needs_authorization"

    init(raw: String) {
        self = ConnectorStatus(rawValue: raw) ?? .unverified
    }

    var title: String {
        switch self {
        case .unverified: return L10n.t(.connectorStatusUnverified)
        case .connected: return L10n.t(.connectorStatusConnected)
        case .failed: return L10n.t(.connectorStatusFailed)
        case .needsAuthorization: return L10n.t(.connectorStatusNeedsAuth)
        }
    }

    var theme: ThemeStatus {
        switch self {
        case .unverified: return .inactive
        case .connected: return .normal
        case .failed: return .error
        case .needsAuthorization: return .warning
        }
    }
}

enum ConnectorFilter: Int, CaseIterable {
    case all = 0
    case connected
    case pending
    case failed

    var title: String {
        switch self {
        case .all: return L10n.t(.connectorFilterAll)
        case .connected: return L10n.t(.connectorFilterConnected)
        case .pending: return L10n.t(.connectorFilterPending)
        case .failed: return L10n.t(.connectorFilterFailed)
        }
    }
}

enum ConnectorNoticeStyle {
    case info
    case success
    case error

    var color: NSColor {
        switch self {
        case .info: return Theme.Colors.textSecondary
        case .success: return Theme.Colors.brand
        case .error: return .systemRed
        }
    }
}

struct ConnectorNotice {
    let text: String
    let style: ConnectorNoticeStyle
}

struct ConnectorTool: Equatable {
    let name: String
    let title: String
    let description: String
    let digest: String
    let inputSchema: AnyCodable?
    let readOnly: Bool
    let destructive: Bool
    let status: String
    let reason: String

    var displayTitle: String {
        title.isEmpty ? name : title
    }
    var selectable: Bool {
        readOnly && !destructive && status != "unavailable"
    }
    var statusTitle: String {
        ConnectorLogic.toolStatusTitle(status)
    }

    static func == (lhs: ConnectorTool, rhs: ConnectorTool) -> Bool {
        lhs.name == rhs.name && lhs.title == rhs.title && lhs.description == rhs.description &&
            lhs.digest == rhs.digest && lhs.readOnly == rhs.readOnly &&
            lhs.destructive == rhs.destructive && lhs.status == rhs.status && lhs.reason == rhs.reason
    }
}

extension ConnectorTool: Decodable {
    private enum CodingKeys: String, CodingKey {
        case name, title, description, digest, destructive, status, reason
        case inputSchema = "input_schema"
        case readOnly = "read_only"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        self.name = name
        let title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        self.title = title
        self.description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        self.digest = try c.decodeIfPresent(String.self, forKey: .digest) ?? ""
        self.inputSchema = try c.decodeIfPresent(AnyCodable.self, forKey: .inputSchema)
        self.readOnly = try c.decodeIfPresent(Bool.self, forKey: .readOnly) ?? false
        self.destructive = try c.decodeIfPresent(Bool.self, forKey: .destructive) ?? false
        self.status = try c.decodeIfPresent(String.self, forKey: .status) ?? "pending"
        self.reason = try c.decodeIfPresent(String.self, forKey: .reason) ?? ""
    }
}

struct ConnectorInstance: Equatable {
    let id: String
    let kind: String
    let name: String
    let endpoint: String
    let merchant: String?
    let auth: String
    let keychainService: String
    let status: String
    let statusMessage: String
    let lastCheckedAt: Int64?
    let protocolVersion: String?
    let serverName: String?
    let tools: [ConnectorTool]
    let isLegacy: Bool

    var kindValue: ConnectorKind { ConnectorKind(raw: kind) }
    var statusValue: ConnectorStatus { ConnectorStatus(raw: status) }
    var requiresToken: Bool { auth == "bearer" }
    var keychainServiceName: String {
        keychainService.isEmpty ? KeychainStore.service(for: kindValue) : keychainService
    }
    var keychainAccountName: String { id }

    var metaLine: String {
        switch kindValue {
        case .readonlyGateway:
            return L10n.t(.connectorCardGatewayMetaFmt, merchant ?? "—", endpoint)
        case .mcp:
            return L10n.t(.connectorCardMcpMetaFmt, endpoint)
        }
    }

    var statusDetail: String {
        ConnectorLogic.statusDetail(for: self)
    }

    var serverMeta: String {
        let protocolText = protocolVersion?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let serverText = serverName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if protocolText.isEmpty && serverText.isEmpty { return L10n.t(.connectorToolServerUnknown) }
        return L10n.t(.connectorToolServerMetaFmt,
                      protocolText.isEmpty ? "—" : protocolText,
                      serverText.isEmpty ? "—" : serverText)
    }

    static func legacy(id: String, merchant: String, endpoint: String) -> ConnectorInstance {
        ConnectorInstance(id: id, kind: ConnectorKind.readonlyGateway.rawValue, name: merchant,
                          endpoint: endpoint, merchant: merchant,
                          auth: ConnectorLogic.defaultAuth(endpoint: endpoint),
                          keychainService: KeychainStore.readOnlyService,
                          status: ConnectorStatus.connected.rawValue, statusMessage: "",
                          lastCheckedAt: nil, protocolVersion: nil, serverName: nil,
                          tools: [], isLegacy: true)
    }
}

extension ConnectorInstance: Decodable {
    private enum CodingKeys: String, CodingKey {
        case id, kind, name, endpoint, merchant, auth, status, tools
        case keychainService = "keychain_service"
        case statusMessage = "status_message"
        case lastCheckedAt = "last_checked_at"
        case protocolVersion = "protocol_version"
        case serverName = "server_name"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        let kindRaw = try c.decodeIfPresent(String.self, forKey: .kind) ?? ConnectorKind.readonlyGateway.rawValue
        let kind = ConnectorKind(raw: kindRaw)
        let merchant = try c.decodeIfPresent(String.self, forKey: .merchant)
        let endpoint = try c.decodeIfPresent(String.self, forKey: .endpoint) ?? ""
        let rawName = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        let name = rawName.isEmpty ? (merchant ?? id) : rawName
        let auth = try c.decodeIfPresent(String.self, forKey: .auth) ?? ConnectorLogic.defaultAuth(endpoint: endpoint)
        let service = try c.decodeIfPresent(String.self, forKey: .keychainService) ?? KeychainStore.service(for: kind)
        let status = try c.decodeIfPresent(String.self, forKey: .status) ?? ConnectorStatus.unverified.rawValue
        let statusMessage = try c.decodeIfPresent(String.self, forKey: .statusMessage) ?? ""
        let lastCheckedAt = try c.decodeIfPresent(Int64.self, forKey: .lastCheckedAt)
        let protocolVersion = try c.decodeIfPresent(String.self, forKey: .protocolVersion)
        let serverName = try c.decodeIfPresent(String.self, forKey: .serverName)
        let tools = try c.decodeIfPresent([ConnectorTool].self, forKey: .tools) ?? []
        self.init(id: id, kind: kindRaw, name: name, endpoint: endpoint, merchant: merchant,
                  auth: auth, keychainService: service, status: status, statusMessage: statusMessage,
                  lastCheckedAt: lastCheckedAt, protocolVersion: protocolVersion, serverName: serverName,
                  tools: tools, isLegacy: false)
    }
}

struct ConnectorFieldError: Decodable, Equatable {
    let field: String
    let code: String
}

struct ConnectorNormalized: Decodable, Equatable {
    let kind: String
    let name: String
    let endpoint: String
    let merchant: String?

    private enum CodingKeys: String, CodingKey { case kind, name, endpoint, merchant }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? ConnectorKind.readonlyGateway.rawValue
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        endpoint = try c.decodeIfPresent(String.self, forKey: .endpoint) ?? ""
        merchant = try c.decodeIfPresent(String.self, forKey: .merchant)
    }
}

struct ConnectorValidation: Decodable {
    let valid: Bool
    let normalized: ConnectorNormalized?
    let errors: [ConnectorFieldError]

    private enum CodingKeys: String, CodingKey { case valid, normalized, errors }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        valid = try c.decodeIfPresent(Bool.self, forKey: .valid) ?? false
        normalized = try c.decodeIfPresent(ConnectorNormalized.self, forKey: .normalized)
        errors = try c.decodeIfPresent([ConnectorFieldError].self, forKey: .errors) ?? []
    }
}

struct ConnectorCallOutcome: Decodable {
    let ok: Bool
    let text: String
    let isError: Bool

    private enum CodingKeys: String, CodingKey { case ok, text, isError = "is_error" }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok) ?? true
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        isError = try c.decodeIfPresent(Bool.self, forKey: .isError) ?? false
    }
}

enum ConnectorArgumentError: Error, Equatable {
    case empty
    case invalidJSON
    case notObject
    case tooLarge
}

struct ConnectorFieldErrorsError: Error {
    let errors: [ConnectorFieldError]
}

// MARK: - Pure connector logic (mirrors the Rust validation and approval rules)

enum ConnectorLogic {
    static let maxNameScalars = 64
    static let maxMerchantBytes = 64
    static let maxEndpointBytes = 512
    static let maxArgumentsBytes = 8192
    static let maxConnections = 8

    static let connectionErrorCodes: Set<String> = [
        "invalid_kind", "invalid_name", "invalid_endpoint", "invalid_merchant", "limit_reached",
        "immutable_endpoint", "stale_tool", "tool_not_approved", "tool_not_readonly",
        "tool_input_invalid", "connection_required", "not_found", "credential_required",
        "authorization_required", "connection_denied", "connection_failed", "connection_timeout",
        "protocol_unsupported", "response_invalid", "revision_conflict", "merchant_mismatch", "mcp_error",
    ]

    static func isConnectorErrorCode(_ code: String) -> Bool {
        connectionErrorCodes.contains(code)
    }

    static func defaultAuth(endpoint: String) -> String {
        let lower = endpoint.lowercased()
        if lower.hasPrefix("http://127.0.0.1:") || lower.hasPrefix("http://127.0.0.1/") { return "none" }
        return "bearer"
    }

    static func trimmed(_ raw: String) -> String {
        raw.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func validName(_ raw: String) -> Bool {
        let value = trimmed(raw)
        guard !value.isEmpty, value.unicodeScalars.count <= maxNameScalars else { return false }
        return !value.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) }
    }

    static func validMerchant(_ raw: String) -> Bool {
        let value = trimmed(raw)
        guard !value.isEmpty, value.utf8.count <= maxMerchantBytes else { return false }
        return value.utf8.allSatisfy { byte in
            (byte >= 48 && byte <= 57) || (byte >= 65 && byte <= 90) || (byte >= 97 && byte <= 122) ||
                byte == 95 || byte == 45
        }
    }

    static func validEndpoint(_ raw: String, kind: ConnectorKind) -> Bool {
        let value = trimmed(raw)
        guard !value.isEmpty, value.utf8.count <= maxEndpointBytes else { return false }
        // The wizard trims before validating; require the trimmed value to be free of whitespace.
        guard !value.unicodeScalars.contains(where: { CharacterSet.whitespacesAndNewlines.contains($0) || CharacterSet.controlCharacters.contains($0) }) else { return false }
        guard let components = URLComponents(string: value),
              let scheme = components.scheme?.lowercased(),
              let host = components.host, !host.isEmpty,
              components.user == nil, components.password == nil,
              components.query == nil, components.fragment == nil else { return false }
        let loopback = scheme == "http" && host == "127.0.0.1" && (components.port ?? 0) > 0
        guard scheme == "https" || loopback else { return false }
        if kind == .readonlyGateway {
            let path = components.path
            return path.isEmpty || path == "/"
        }
        return true
    }

    /// Local mirror of the authoritative backend validator; used for live hints
    /// and tests. The wizard still calls the backend validate before connect.
    static func validate(kind: ConnectorKind, name: String, endpoint: String, merchant: String) -> [ConnectorFieldError] {
        var errors: [ConnectorFieldError] = []
        // The backend fills a missing gateway display name from the merchant id.
        let nameSource = (trimmed(name).isEmpty && kind == .readonlyGateway) ? trimmed(merchant) : name
        if !validName(nameSource) { errors.append(ConnectorFieldError(field: "name", code: "invalid_name")) }
        if !validEndpoint(endpoint, kind: kind) { errors.append(ConnectorFieldError(field: "endpoint", code: "invalid_endpoint")) }
        if kind == .readonlyGateway && !validMerchant(merchant) {
            errors.append(ConnectorFieldError(field: "merchant", code: "invalid_merchant"))
        }
        return errors
    }

    static func fieldMessage(field: String, code: String, kind: ConnectorKind) -> String {
        switch code {
        case "invalid_name": return L10n.t(.connectorErrorInvalidName)
        case "invalid_endpoint":
            return kind == .mcp ? L10n.t(.connectorErrorInvalidEndpointMcp) : L10n.t(.connectorErrorInvalidEndpointGateway)
        case "invalid_merchant": return L10n.t(.connectorErrorInvalidMerchant)
        case "invalid_kind": return L10n.t(.connectorErrorInvalidKind)
        default: return errorMessage(code: code)
        }
    }

    static func errorMessage(code: String) -> String {
        switch code {
        case "invalid_kind": return L10n.t(.connectorErrorInvalidKind)
        case "invalid_name": return L10n.t(.connectorErrorInvalidName)
        case "invalid_endpoint": return L10n.t(.connectorErrorInvalidEndpoint)
        case "invalid_merchant": return L10n.t(.connectorErrorInvalidMerchant)
        case "credential_required": return L10n.t(.connectorErrorCredentialRequired)
        case "authorization_required": return L10n.t(.connectorErrorAuthorizationRequired)
        case "connection_failed": return L10n.t(.connectorErrorConnectionFailed)
        case "connection_timeout": return L10n.t(.connectorErrorConnectionTimeout)
        case "protocol_unsupported": return L10n.t(.connectorErrorProtocolUnsupported)
        case "response_invalid": return L10n.t(.connectorErrorResponseInvalid)
        case "connection_denied", "merchant_mismatch": return L10n.t(.connectorErrorConnectionDenied)
        case "mcp_error": return L10n.t(.connectorErrorConnectionFailed)
        case "tool_not_approved": return L10n.t(.connectorErrorToolNotApproved)
        case "stale_tool": return L10n.t(.connectorErrorStaleTool)
        case "tool_not_readonly": return L10n.t(.connectorErrorToolNotReadonly)
        case "tool_input_invalid": return L10n.t(.connectorErrorToolInputInvalid)
        case "connection_required": return L10n.t(.connectorErrorConnectionRequired)
        case "limit_reached": return L10n.t(.connectorErrorLimitReached)
        case "immutable_endpoint": return L10n.t(.connectorErrorImmutableEndpoint)
        case "revision_conflict": return L10n.t(.connectorErrorRevisionConflict)
        case "not_found": return L10n.t(.connectorErrorNotFound)
        default: return L10n.t(.connectorErrorGeneric)
        }
    }

    static func statusDetail(for connection: ConnectorInstance) -> String {
        let raw = trimmed(connection.statusMessage)
        let detail: String
        if raw.isEmpty {
            switch connection.statusValue {
            case .failed: detail = L10n.t(.connectorErrorConnectionFailed)
            case .needsAuthorization: detail = L10n.t(.connectorErrorAuthorizationRequired)
            default: detail = ""
            }
        } else if isConnectorErrorCode(raw) {
            detail = errorMessage(code: raw)
        } else {
            detail = raw
        }
        return detail
    }

    static func toolStatusTitle(_ raw: String) -> String {
        switch raw {
        case "approved": return L10n.t(.connectorToolApproved)
        case "pending": return L10n.t(.connectorToolPending)
        case "rejected": return L10n.t(.connectorToolRejected)
        case "unavailable": return L10n.t(.connectorToolUnavailable)
        default: return raw
        }
    }

    static func filter(_ connections: [ConnectorInstance], by filter: ConnectorFilter) -> [ConnectorInstance] {
        switch filter {
        case .all: return connections
        case .connected: return connections.filter { $0.statusValue == .connected }
        case .pending:
            return connections.filter { $0.statusValue == .unverified || $0.statusValue == .needsAuthorization }
        case .failed: return connections.filter { $0.statusValue == .failed }
        }
    }

    /// Short summary shown on the card: generic read-only gateway capabilities or MCP approval state.
    static func summary(for connection: ConnectorInstance) -> String {
        if connection.kindValue == .readonlyGateway { return L10n.t(.connectorGatewayOps) }
        let tools = connection.tools
        let approved = tools.filter { $0.status == "approved" }.count
        if approved > 0 { return L10n.t(.connectorApprovedToolsFmt, approved) }
        if tools.isEmpty { return L10n.t(.connectorNoToolsYet) }
        let pending = tools.filter { $0.status == "pending" }.count
        if pending > 0 { return L10n.t(.connectorToolsPendingFmt, pending) }
        return L10n.t(.connectorNoApprovedTools)
    }

    // MARK: Read-only tool review

    static func isSelectableTool(_ tool: ConnectorTool) -> Bool {
        tool.readOnly && !tool.destructive && tool.status != "unavailable"
    }

    static func selectableTools(_ tools: [ConnectorTool]) -> [ConnectorTool] {
        tools.filter { isSelectableTool($0) }
    }

    static func approvedTools(_ tools: [ConnectorTool]) -> [ConnectorTool] {
        tools.filter { $0.status == "approved" }
    }

    /// Approval payload for mcp-approve. Selected digests that no longer match
    /// a current selectable tool (for example after a digest change) are ignored
    /// so a stale selection can never approve changed definitions.
    static func approvalPayload(tools: [ConnectorTool], selectedDigests: Set<String>) -> [[String: String]] {
        tools.filter { selectedDigests.contains($0.digest) && isSelectableTool($0) }
            .map { ["name": $0.name, "digest": $0.digest] }
    }

    /// True when the selection still references a digest that is not in the
    /// current tool snapshot (the tool definition changed).
    static func staleSelection(tools: [ConnectorTool], selectedDigests: Set<String>) -> Bool {
        let current = Set(tools.map { $0.digest })
        return selectedDigests.contains { !current.contains($0) }
    }

    /// Names of previously approved tools whose digest changed or that vanished
    /// in the current snapshot. They must be reviewed again.
    static func changedTools(previous: [ConnectorTool], current: [ConnectorTool]) -> [String] {
        var now: [String: String] = [:]
        for tool in current { now[tool.name] = tool.digest }
        var changed: [String] = []
        for old in previous where old.status == "approved" {
            if let digest = now[old.name] {
                if digest != old.digest { changed.append(old.name) }
            } else {
                changed.append(old.name)
            }
        }
        return changed.sorted()
    }

    static func parameterSummary(_ schema: AnyCodable?) -> String {
        guard let root = schema?.value as? [String: Any],
              let props = root["properties"] as? [String: Any], !props.isEmpty else {
            return L10n.t(.connectorToolNoParams)
        }
        let required = Set((root["required"] as? [Any])?.compactMap { $0 as? String } ?? [])
        let parts = props.keys.sorted().map { key -> String in
            let info = props[key] as? [String: Any]
            let type = info?["type"] as? String ?? "any"
            return key + (required.contains(key) ? "*" : "") + " (" + type + ")"
        }
        return L10n.t(.connectorToolParamsFmt, parts.joined(separator: ", "))
    }

    // MARK: Read-only test arguments

    static func parseArguments(_ text: String) -> Result<[String: Any], ConnectorArgumentError> {
        let value = trimmed(text)
        if value.isEmpty { return .failure(.empty) }
        guard value.utf8.count <= maxArgumentsBytes else { return .failure(.tooLarge) }
        guard let data = value.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) else {
            return .failure(.invalidJSON)
        }
        guard let dictionary = object as? [String: Any] else { return .failure(.notObject) }
        return .success(dictionary)
    }

    static func argumentErrorMessage(_ error: ConnectorArgumentError) -> String {
        switch error {
        case .empty, .notObject: return L10n.t(.connectorTestArgsInvalid)
        case .invalidJSON: return L10n.t(.connectorTestArgsInvalid)
        case .tooLarge: return L10n.t(.connectorTestArgsTooLarge)
        }
    }

    static func keychainStatusTitle(_ status: KeychainTokenStatus) -> String {
        switch status {
        case .present: return L10n.t(.connectorKeychainStatusPresent)
        case .missing: return L10n.t(.connectorKeychainStatusMissing)
        case .unavailable: return L10n.t(.connectorKeychainStatusUnavailable)
        }
    }

    static func helperText(for field: String, kind: ConnectorKind?) -> String {
        switch field {
        case "name": return L10n.t(.connectorNameHint)
        case "endpoint": return kind?.endpointHint ?? ""
        case "merchant": return L10n.t(.connectorMerchantHint)
        default: return ""
        }
    }
}

enum ConnectorControlError {
    static func code(of error: Error) -> String? {
        (error as NSError).userInfo["error_code"] as? String
    }

    static func localizedMessage(for error: Error) -> String {
        if let code = code(of: error), !code.isEmpty { return ConnectorLogic.errorMessage(code: code) }
        return (error as NSError).localizedDescription
    }
}

enum ConnectorKeychainAccess {
    static func open() {
        let candidates = [
            "/System/Applications/Utilities/Keychain Access.app",
            "/System/Library/CoreServices/Applications/Keychain Access.app",
        ]
        for path in candidates where FileManager.default.fileExists(atPath: path) {
            if NSWorkspace.shared.open(URL(fileURLWithPath: path)) { return }
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        process.arguments = ["-a", "Keychain Access"]
        try? process.run()
    }
}

// MARK: - BrainClient connector requests

extension BrainClient {
    func connectorValidate(kind: ConnectorKind, name: String, endpoint: String, merchant: String?) throws -> ConnectorValidation {
        var request: [String: Any] = ["op": "validate", "kind": kind.rawValue, "name": name, "endpoint": endpoint]
        if kind == .readonlyGateway, let merchant = merchant, !merchant.isEmpty { request["merchant"] = merchant }
        return try agent(request, as: ConnectorValidation.self)
    }

    func connectorConnect(kind: ConnectorKind, name: String, endpoint: String, merchant: String?,
                          generation: UInt64, account: String) throws -> AgentLibrary {
        var request: [String: Any] = [
            "op": "connect", "kind": kind.rawValue, "name": name, "endpoint": endpoint,
            "generation": generation, "account_id": account,
        ]
        if kind == .readonlyGateway, let merchant = merchant { request["merchant"] = merchant }
        return try agent(request, as: AgentLibrary.self)
    }

    func connectorUpdate(id: String, name: String, generation: UInt64, account: String) throws -> AgentLibrary {
        try agent(["op": "update", "id": id, "name": name, "generation": generation, "account_id": account], as: AgentLibrary.self)
    }

    func connectorProbe(id: String, account: String, generation: UInt64) throws -> AgentLibrary {
        try agent(["op": "probe", "id": id, "account_id": account, "generation": generation], as: AgentLibrary.self)
    }

    func connectorDisconnect(id: String, generation: UInt64, account: String) throws -> AgentLibrary {
        try agent(["op": "disconnect", "id": id, "generation": generation, "account_id": account], as: AgentLibrary.self)
    }

    func connectorApprove(id: String, approve: [[String: String]], generation: UInt64, account: String) throws -> AgentLibrary {
        try agent(["op": "mcp-approve", "id": id, "approve": approve, "generation": generation, "account_id": account], as: AgentLibrary.self)
    }

    func connectorSetCredentialStatus(id: String, configured: Bool, account: String, generation: UInt64) throws -> AgentLibrary {
        try agent(["op": "set-credential-status", "id": id, "configured": configured, "account_id": account, "generation": generation], as: AgentLibrary.self)
    }

    func connectorCall(id: String, tool: String, arguments: [String: Any], account: String) throws -> ConnectorCallOutcome {
        try agent(["op": "mcp-call", "id": id, "tool": tool, "arguments": arguments, "account_id": account], as: ConnectorCallOutcome.self)
    }
}

// MARK: - Shared probe flow

/// Runs set-credential-status (best effort, generation-aware) and then probe.
/// Every write (including a failed probe) bumps the catalog generation on the
/// backend, so a failed probe always re-lists the catalog before the caller
/// shows the error; the returned catalog keeps the UI generation in sync.
enum ConnectorProbeRunner {
    struct Outcome {
        let catalog: AgentLibrary?
        let error: Error?
    }

    static func run(client: BrainClient, id: String, account: String, generation: UInt64, configured: Bool) -> Outcome {
        var account = account
        var gen = generation
        var latest: AgentLibrary?
        do {
            let lib = try client.connectorSetCredentialStatus(id: id, configured: configured, account: account, generation: gen)
            latest = lib
            account = lib.account_id
            gen = lib.catalog.generation
        } catch {
            let code = ConnectorControlError.code(of: error) ?? ""
            if code == "revision_conflict", let fresh = try? client.agent(["op": "list"], as: AgentLibrary.self) {
                latest = fresh
                account = fresh.account_id
                gen = fresh.catalog.generation
                if let lib = try? client.connectorSetCredentialStatus(id: id, configured: configured, account: account, generation: gen) {
                    latest = lib
                    account = lib.account_id
                    gen = lib.catalog.generation
                }
            }
            // Other set-credential-status errors are non-fatal: the probe below
            // is authoritative and re-lists the catalog on failure.
        }
        do {
            let lib = try client.connectorProbe(id: id, account: account, generation: gen)
            return Outcome(catalog: lib, error: nil)
        } catch {
            // The backend persists the failed status and bumps generation before
            // returning the error envelope; re-list so generation and status match.
            let fresh = try? client.agent(["op": "list"], as: AgentLibrary.self)
            return Outcome(catalog: fresh ?? latest, error: error)
        }
    }
}

// MARK: - Shared view helpers

private func connectorSpacer() -> NSView {
    let view = NSView()
    view.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
    view.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(1), for: .horizontal)
    return view
}

private func connectorTag(_ text: String, color: NSColor) -> NSView {
    let label = NSTextField(labelWithString: text)
    label.font = .systemFont(ofSize: 11, weight: .medium)
    label.textColor = color
    label.translatesAutoresizingMaskIntoConstraints = false
    label.setContentHuggingPriority(.required, for: .horizontal)
    label.setContentCompressionResistancePriority(.required, for: .horizontal)
    let box = NSView()
    box.wantsLayer = true
    box.layer?.backgroundColor = color.withAlphaComponent(0.12).cgColor
    box.layer?.cornerRadius = 5
    box.translatesAutoresizingMaskIntoConstraints = false
    box.addSubview(label)
    NSLayoutConstraint.activate([
        label.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 6),
        label.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -6),
        label.topAnchor.constraint(equalTo: box.topAnchor, constant: 2),
        label.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -2),
    ])
    box.setContentHuggingPriority(.required, for: .horizontal)
    box.setContentCompressionResistancePriority(.required, for: .horizontal)
    return box
}

private func connectorNoticeLabel(_ notice: ConnectorNotice) -> NSTextField {
    let label = NSTextField(wrappingLabelWithString: notice.text)
    label.font = .systemFont(ofSize: 12)
    label.textColor = notice.style.color
    label.maximumNumberOfLines = 5
    label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    return label
}

private func connectorSecondaryButton(_ title: String, target: AnyObject?, action: Selector, identifier: String) -> NSButton {
    let button = ThemePageStyle.secondaryButton(title: title, target: target, action: action)
    button.identifier = NSUserInterfaceItemIdentifier(identifier)
    button.setAccessibilityLabel(title)
    button.setContentHuggingPriority(.required, for: .horizontal)
    button.setContentCompressionResistancePriority(.required, for: .horizontal)
    return button
}

private func connectorPrimaryButton(_ title: String, target: AnyObject?, action: Selector, identifier: String) -> ThemePrimaryButton {
    let button = ThemePrimaryButton(title: title, target: target, action: action)
    button.identifier = NSUserInterfaceItemIdentifier(identifier)
    button.setAccessibilityLabel(title)
    button.setContentHuggingPriority(.required, for: .horizontal)
    button.setContentCompressionResistancePriority(.required, for: .horizontal)
    return button
}

private func connectorLine() -> NSView {
    let line = NSView()
    line.wantsLayer = true
    line.layer?.backgroundColor = Theme.Colors.cardBorder.cgColor
    line.translatesAutoresizingMaskIntoConstraints = false
    line.heightAnchor.constraint(equalToConstant: 1).isActive = true
    return line
}

/// Clickable choice card used by the wizard's first step.
final class ConnectorChoiceCard: NSButton {
    var selectedState = false { didSet { refreshAppearance() } }
    private let indicator = NSImageView()

    init(symbol: String, cardTitle: String, detail: String, target: AnyObject?, action: Selector?) {
        super.init(frame: .zero)
        self.target = target
        self.action = action
        self.title = ""
        isBordered = false
        bezelStyle = .regularSquare
        setButtonType(.momentaryChange)
        focusRingType = .none
        wantsLayer = true
        layer?.cornerRadius = 10
        layer?.borderWidth = 1
        translatesAutoresizingMaskIntoConstraints = false
        let icon = agentIcon(symbol, color: Theme.Colors.brand, size: 36)
        let titleLabel = NSTextField(labelWithString: cardTitle)
        titleLabel.font = .systemFont(ofSize: 14, weight: .semibold)
        titleLabel.textColor = Theme.Colors.textPrimary
        titleLabel.lineBreakMode = .byTruncatingTail
        let detailLabel = NSTextField(wrappingLabelWithString: detail)
        detailLabel.font = .systemFont(ofSize: 12)
        detailLabel.textColor = Theme.Colors.textSecondary
        detailLabel.maximumNumberOfLines = 3
        detailLabel.isSelectable = false
        let textStack = NSStackView(views: [titleLabel, detailLabel])
        textStack.orientation = .vertical
        textStack.alignment = .leading
        textStack.spacing = 4
        textStack.translatesAutoresizingMaskIntoConstraints = false
        indicator.image = NSImage(systemSymbolName: "circle", accessibilityDescription: nil)
        indicator.contentTintColor = Theme.Colors.textSecondary
        indicator.translatesAutoresizingMaskIntoConstraints = false
        addSubview(icon)
        addSubview(textStack)
        addSubview(indicator)
        NSLayoutConstraint.activate([
            icon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14),
            icon.topAnchor.constraint(equalTo: topAnchor, constant: 14),
            textStack.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 12),
            textStack.topAnchor.constraint(equalTo: topAnchor, constant: 12),
            textStack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
            textStack.trailingAnchor.constraint(equalTo: indicator.leadingAnchor, constant: -10),
            indicator.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            indicator.centerYAnchor.constraint(equalTo: centerYAnchor),
            indicator.widthAnchor.constraint(equalToConstant: 20),
            indicator.heightAnchor.constraint(equalToConstant: 20),
            heightAnchor.constraint(greaterThanOrEqualToConstant: 70),
        ])
        setAccessibilityRole(.button)
        setAccessibilityLabel(cardTitle + "。" + detail)
        refreshAppearance()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func hitTest(_ point: NSPoint) -> NSView? {
        super.hitTest(point) == nil ? nil : self
    }

    override func draw(_ dirtyRect: NSRect) {}

    private func refreshAppearance() {
        layer?.cornerRadius = 10
        layer?.borderWidth = selectedState ? 1.5 : 1
        layer?.borderColor = (selectedState ? Theme.Colors.brand : Theme.Colors.cardBorder).cgColor
        layer?.backgroundColor = (selectedState ? Theme.Colors.brandLight : Theme.Colors.cardBackground).cgColor
        indicator.image = NSImage(systemSymbolName: selectedState ? "checkmark.circle.fill" : "circle", accessibilityDescription: nil)
        indicator.contentTintColor = selectedState ? Theme.Colors.brand : Theme.Colors.textSecondary
        setAccessibilityValue(selectedState ? 1 : 0)
    }
}

// MARK: - Connectors page

private func connectorAppendFullWidth(_ stack: NSStackView, _ view: NSView) {
    view.translatesAutoresizingMaskIntoConstraints = false
    stack.addArrangedSubview(view)
    view.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
}

final class ConnectorPageController: NSViewController, ShellPageActionProviding {
    private let client: BrainClient
    private let addButton = ThemePrimaryButton(title: "＋ " + L10n.t(.connectorAdd))
    private let refreshButton = NSButton()
    private let scroll = NSScrollView()
    private let document = FlippedView()
    private let contentStack = NSStackView()
    private let noticeLabel = NSTextField(wrappingLabelWithString: "")
    private lazy var filterTabs: WorkspaceTabBar = {
        let tabs = WorkspaceTabBar(titles: ConnectorFilter.allCases.map { $0.title }, target: self, action: #selector(filterChanged(_:)))
        tabs.identifier = NSUserInterfaceItemIdentifier("connectors.filter")
        tabs.setAccessibilityLabel(L10n.t(.connectorFilterAll))
        return tabs
    }()
    private let countLabel = NSTextField(labelWithString: "")
    private let listStack = NSStackView()
    private let overlayHost = NSView()
    private var overlayCard: NSView?
    private var wizard: ConnectorWizardController?
    private var manage: ConnectorManageController?
    private var library: AgentLibrary?
    private var accountId = ""
    private var generation: UInt64 = 0
    private var filterValue: ConnectorFilter = .all
    private var displayed: [ConnectorInstance] = []
    private var busy = false
    private var testingId: String?
    private var loadToken = UUID()
    private var loadedOnce = false
    private var pendingNotice: (text: String, style: ConnectorNoticeStyle)?

    init(client: BrainClient = BrainClient()) {
        self.client = client
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 740, height: 580))
        root.wantsLayer = true
        root.appearance = NSAppearance(named: .aqua)
        view = root

        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        scroll.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(scroll)
        document.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = document
        contentStack.orientation = .vertical
        contentStack.alignment = .leading
        contentStack.spacing = 12
        contentStack.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(contentStack)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: root.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            contentStack.topAnchor.constraint(equalTo: document.topAnchor, constant: 16),
            contentStack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 24),
            contentStack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -26),
            contentStack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -24),
        ])

        setupHeaderActions()
        buildPageCaption()
        buildNoticeAndFilter()
        listStack.orientation = .vertical
        listStack.alignment = .leading
        listStack.spacing = 10
        connectorAppendFullWidth(contentStack, listStack)

        overlayHost.translatesAutoresizingMaskIntoConstraints = false
        overlayHost.wantsLayer = true
        overlayHost.isHidden = true
        root.addSubview(overlayHost)
        NSLayoutConstraint.activate([
            overlayHost.topAnchor.constraint(equalTo: root.topAnchor),
            overlayHost.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            overlayHost.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            overlayHost.trailingAnchor.constraint(equalTo: root.trailingAnchor),
        ])
        renderList()
    }

    override func viewWillAppear() {
        super.viewWillAppear()
        refresh()
    }

    /// 页标题由 Shell 统一显示；本页只提供标题行右侧的操作视图。
    private func setupHeaderActions() {
        addButton.target = self
        addButton.action = #selector(addConnector)
        addButton.identifier = NSUserInterfaceItemIdentifier("connectors.add")
        addButton.setAccessibilityLabel(L10n.t(.connectorAdd))
        addButton.setContentHuggingPriority(.required, for: .horizontal)
        addButton.setContentCompressionResistancePriority(.required, for: .horizontal)

        refreshButton.image = NSImage(systemSymbolName: "arrow.clockwise", accessibilityDescription: L10n.t(.actionRefresh)) ?? NSImage()
        refreshButton.target = self
        refreshButton.action = #selector(refreshTapped)
        refreshButton.identifier = NSUserInterfaceItemIdentifier("connectors.refresh")
        refreshButton.toolTip = L10n.t(.actionRefresh)
        refreshButton.setAccessibilityLabel(L10n.t(.actionRefresh))
        refreshButton.isBordered = false
        refreshButton.contentTintColor = Theme.Colors.textSecondary
        refreshButton.translatesAutoresizingMaskIntoConstraints = false
        refreshButton.widthAnchor.constraint(equalToConstant: 28).isActive = true
        refreshButton.heightAnchor.constraint(equalToConstant: 28).isActive = true
    }

    func shellPageActionViews() -> [NSView] { [addButton, refreshButton] }

    /// 内容区只保留一行说明，不再重复绘制页面标题。
    private func buildPageCaption() {
        let subtitle = NSTextField(wrappingLabelWithString: L10n.t(.connectorSubtitle))
        subtitle.font = .systemFont(ofSize: 12)
        subtitle.textColor = Theme.Colors.textSecondary
        subtitle.maximumNumberOfLines = 2
        subtitle.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        subtitle.identifier = NSUserInterfaceItemIdentifier("connectors.subtitle")
        connectorAppendFullWidth(contentStack, subtitle)
    }

    private func buildNoticeAndFilter() {
        noticeLabel.font = .systemFont(ofSize: 12)
        noticeLabel.textColor = Theme.Colors.textSecondary
        noticeLabel.maximumNumberOfLines = 4
        noticeLabel.isHidden = true
        noticeLabel.identifier = NSUserInterfaceItemIdentifier("connectors.notice")
        noticeLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        connectorAppendFullWidth(contentStack, noticeLabel)

        filterTabs.selectedIndex = 0
        countLabel.font = .systemFont(ofSize: 12)
        countLabel.textColor = Theme.Colors.textSecondary
        countLabel.identifier = NSUserInterfaceItemIdentifier("connectors.count")
        countLabel.setContentHuggingPriority(.required, for: .horizontal)
        countLabel.setContentCompressionResistancePriority(.required, for: .horizontal)
        filterTabs.setTrailingView(countLabel)
        connectorAppendFullWidth(contentStack, filterTabs)
    }

    // MARK: Data

    func refresh() {
        guard !busy else { return }
        loadList(showLoading: !loadedOnce)
    }

    @objc private func refreshTapped() {
        guard !busy else { return }
        loadList(showLoading: !loadedOnce)
    }

    private func loadList(showLoading: Bool, keepNotice: Bool = false) {
        let marker = UUID()
        loadToken = marker
        if showLoading && !keepNotice && pendingNotice == nil {
            setNotice(L10n.t(.loading), style: .info)
        }
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.agent(["op": "list"], as: AgentLibrary.self) }
            DispatchQueue.main.async {
                guard let self = self, self.loadToken == marker else { return }
                switch result {
                case .success(let lib):
                    self.loadedOnce = true
                    self.applyLibrary(lib)
                    if let pending = self.pendingNotice {
                        self.pendingNotice = nil
                        self.setNotice(pending.text, style: pending.style)
                    } else if !keepNotice {
                        self.setNotice("", style: .info)
                    }
                    self.renderList()
                case .failure(let error):
                    self.pendingNotice = nil
                    if !keepNotice {
                        self.setNotice(ConnectorControlError.localizedMessage(for: error), style: .error)
                    }
                    self.renderList()
                }
            }
        }
    }

    private func reloadAfterFailure(keepNotice: Bool) {
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.agent(["op": "list"], as: AgentLibrary.self) }
            DispatchQueue.main.async {
                guard let self = self else { return }
                if case .success(let lib) = result { self.applyLibrary(lib) }
                if keepNotice { self.renderList() }
            }
        }
    }

    private func applyLibrary(_ lib: AgentLibrary) {
        library = lib
        accountId = lib.account_id
        generation = lib.catalog.generation
    }

    private func setNotice(_ text: String, style: ConnectorNoticeStyle) {
        noticeLabel.stringValue = text
        noticeLabel.textColor = style.color
        noticeLabel.isHidden = text.isEmpty
    }

    // MARK: Rendering

    private func addListRow(_ view: NSView) {
        view.translatesAutoresizingMaskIntoConstraints = false
        listStack.addArrangedSubview(view)
        view.widthAnchor.constraint(equalTo: listStack.widthAnchor).isActive = true
    }

    private func renderList() {
        listStack.arrangedSubviews.forEach { listStack.removeArrangedSubview($0); $0.removeFromSuperview() }
        countLabel.stringValue = ""
        filterTabs.selectedIndex = filterValue.rawValue
        guard let library = library else {
            let box = NSBox()
            ThemePageStyle.styleCard(box)
            let body = NSStackView()
            body.orientation = .vertical
            body.alignment = .leading
            body.spacing = 8
            body.addArrangedSubview(ThemePageStyle.caption(L10n.t(.connectorLoadFailed)))
            let retry = connectorSecondaryButton(L10n.t(.actionRefresh), target: self, action: #selector(refreshTapped), identifier: "connectors.retry")
            body.addArrangedSubview(retry)
            box.setContent(body, inset: 14)
            addListRow(box)
            return
        }
        let all = library.catalog.connections
        countLabel.stringValue = L10n.t(.connectorCountFmt, all.count)
        displayed = ConnectorLogic.filter(all, by: filterValue)
        if all.isEmpty {
            addListRow(emptyCard())
            return
        }
        if displayed.isEmpty {
            let box = NSBox()
            ThemePageStyle.styleCard(box)
            let label = ThemePageStyle.caption(L10n.t(.connectorEmptyFiltered))
            label.alignment = .center
            box.setContent(label, inset: 18)
            addListRow(box)
            return
        }
        for (index, connection) in displayed.enumerated() {
            addListRow(connectionCard(connection, index: index))
        }
    }

    private func emptyCard() -> NSView {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        let icon = agentIcon("link", color: Theme.Colors.brand, size: 44)
        let titleLabel = NSTextField(labelWithString: L10n.t(.connectorEmptyTitle))
        titleLabel.font = .systemFont(ofSize: 14, weight: .semibold)
        titleLabel.textColor = Theme.Colors.textPrimary
        titleLabel.alignment = .center
        let desc = NSTextField(wrappingLabelWithString: L10n.t(.connectorEmptyDesc))
        desc.font = .systemFont(ofSize: 12)
        desc.textColor = Theme.Colors.textSecondary
        desc.alignment = .center
        desc.maximumNumberOfLines = 4
        desc.widthAnchor.constraint(equalToConstant: 360).isActive = true
        let add = connectorPrimaryButton(L10n.t(.connectorAdd), target: self, action: #selector(addConnector), identifier: "connectors.empty.add")
        let stack = NSStackView(views: [icon, titleLabel, desc, add])
        stack.orientation = .vertical
        stack.alignment = .centerX
        stack.spacing = 8
        stack.edgeInsets = NSEdgeInsets(top: 26, left: 30, bottom: 26, right: 30)
        box.setContent(stack, inset: 0)
        return box
    }

    private func connectionCard(_ c: ConnectorInstance, index: Int) -> NSView {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        box.identifier = NSUserInterfaceItemIdentifier("connector.card." + c.id)
        let icon = agentIcon(c.kindValue.symbol, color: c.kindValue.color, size: 38)
        let name = NSTextField(labelWithString: c.name)
        name.font = .systemFont(ofSize: 14, weight: .semibold)
        name.textColor = Theme.Colors.textPrimary
        name.lineBreakMode = .byTruncatingTail
        name.toolTip = c.name
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let badge = connectorTag(c.kindValue.badge, color: c.kindValue.color)
        let status = ThemeStatusTag(status: c.statusValue.theme, customText: c.statusValue.title)
        status.setAccessibilityLabel(c.statusValue.title)
        status.identifier = NSUserInterfaceItemIdentifier("connector.status." + c.id)
        let titleRow = NSStackView(views: [name, badge, status])
        titleRow.alignment = .centerY
        titleRow.spacing = 7
        let meta = NSTextField(labelWithString: c.metaLine)
        meta.font = .systemFont(ofSize: 12)
        meta.textColor = Theme.Colors.textSecondary
        meta.lineBreakMode = .byTruncatingTail
        meta.maximumNumberOfLines = 1
        meta.toolTip = c.endpoint
        meta.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        meta.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let summary = NSTextField(labelWithString: ConnectorLogic.summary(for: c))
        summary.font = .systemFont(ofSize: 12)
        summary.textColor = c.statusValue == .connected ? Theme.Colors.textPrimary : Theme.Colors.textSecondary
        summary.lineBreakMode = .byTruncatingTail
        summary.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let info = NSStackView(views: [titleRow, meta, summary])
        info.orientation = .vertical
        info.alignment = .leading
        info.spacing = 4
        info.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        info.setHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        info.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let detail = c.statusDetail
        if !detail.isEmpty {
            let detailLabel = NSTextField(wrappingLabelWithString: detail)
            detailLabel.font = .systemFont(ofSize: 12)
            detailLabel.textColor = c.statusValue == .failed ? .systemRed : (c.statusValue == .needsAuthorization ? .systemOrange : Theme.Colors.textSecondary)
            detailLabel.maximumNumberOfLines = 2
            detailLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            info.addArrangedSubview(detailLabel)
        }
        let testing = testingId == c.id
        let buttons = NSStackView()
        buttons.orientation = .horizontal
        buttons.alignment = .centerY
        buttons.spacing = 6
        buttons.setContentHuggingPriority(.required, for: .horizontal)
        buttons.setHuggingPriority(.required, for: .horizontal)
        buttons.setContentCompressionResistancePriority(.required, for: .horizontal)
        if testing {
            let spinner = NSProgressIndicator()
            spinner.style = .spinning
            spinner.controlSize = .small
            spinner.isIndeterminate = true
            spinner.translatesAutoresizingMaskIntoConstraints = false
            spinner.widthAnchor.constraint(equalToConstant: 14).isActive = true
            spinner.heightAnchor.constraint(equalToConstant: 14).isActive = true
            spinner.startAnimation(nil)
            buttons.addArrangedSubview(spinner)
        }
        let testTitle = testing ? L10n.t(.connectorTesting) : L10n.t(.agentCheck)
        let test = connectorSecondaryButton(testTitle, target: self, action: #selector(testConnection(_:)), identifier: "connector.test." + c.id)
        test.tag = index
        test.isEnabled = !busy
        test.setAccessibilityLabel(testTitle + " " + c.name)
        let manage = connectorSecondaryButton(L10n.t(.connectorManage), target: self, action: #selector(manageConnection(_:)), identifier: "connector.manage." + c.id)
        manage.tag = index
        manage.isEnabled = !busy
        manage.setAccessibilityLabel(L10n.t(.connectorManage) + " " + c.name)
        let drop = connectorSecondaryButton(L10n.t(.agentDrop), target: self, action: #selector(disconnectConnection(_:)), identifier: "connector.disconnect." + c.id)
        drop.tag = index
        drop.isEnabled = !busy
        drop.setAccessibilityLabel(L10n.t(.agentDrop) + " " + c.name)
        buttons.addArrangedSubview(test)
        buttons.addArrangedSubview(manage)
        buttons.addArrangedSubview(drop)
        // Arranging subviews can reset a stack's own hugging; pin it after adding.
        buttons.setContentHuggingPriority(.required, for: .horizontal)
        buttons.setHuggingPriority(.required, for: .horizontal)
        let row = NSStackView(views: [icon, info, buttons])
        row.alignment = .centerY
        row.distribution = .fill
        row.spacing = 12
        box.setContent(row, inset: 14)
        return box
    }

    // MARK: Actions

    @objc private func filterChanged(_ sender: NSButton) {
        filterValue = ConnectorFilter(rawValue: sender.tag) ?? .all
        filterTabs.selectedIndex = filterValue.rawValue
        renderList()
    }

    @objc private func addConnector() {
        guard !busy, overlayHost.isHidden, !accountId.isEmpty, let lib = library else { return }
        let controller = ConnectorWizardController(client: client, accountId: accountId,
                                                   generation: lib.catalog.generation,
                                                   knownIds: Set(lib.catalog.connections.map { $0.id }))
        controller.onClose = { [weak self] outcome in
            guard let self = self else { return }
            self.dismissOverlay()
            if let notice = outcome.notice {
                self.pendingNotice = (notice, outcome.isError ? .error : .success)
            } else {
                self.pendingNotice = nil
            }
            self.loadList(showLoading: false)
        }
        wizard = controller
        presentOverlay(controller.view, width: 600, height: 560)
    }

    @objc private func testConnection(_ sender: NSButton) {
        guard !busy, displayed.indices.contains(sender.tag) else { return }
        let c = displayed[sender.tag]
        busy = true
        testingId = c.id
        setNotice("", style: .info)
        renderList()
        let client = self.client
        let account = accountId
        let generation = self.generation
        let configured = c.requiresToken ? (KeychainStore.status(service: c.keychainServiceName, account: c.id) == .present) : true
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let outcome = ConnectorProbeRunner.run(client: client, id: c.id, account: account, generation: generation, configured: configured)
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.busy = false
                self.testingId = nil
                if let lib = outcome.catalog { self.applyLibrary(lib) }
                if let error = outcome.error {
                    self.setNotice(ConnectorControlError.localizedMessage(for: error), style: .error)
                } else {
                    self.setNotice(L10n.t(.connectorTestingSuccessFmt, c.name), style: .success)
                }
                self.renderList()
            }
        }
    }

    @objc private func manageConnection(_ sender: NSButton) {
        guard !busy, overlayHost.isHidden, displayed.indices.contains(sender.tag) else { return }
        let c = displayed[sender.tag]
        let controller = ConnectorManageController(client: client, connection: c, accountId: accountId, generation: generation)
        controller.onCatalog = { [weak self] lib in self?.applyLibrary(lib) }
        controller.onClose = { [weak self] _ in
            guard let self = self else { return }
            self.dismissOverlay()
            self.loadList(showLoading: false)
        }
        manage = controller
        presentOverlay(controller.view, width: 540, height: nil)
    }

    @objc private func disconnectConnection(_ sender: NSButton) {
        guard !busy, displayed.indices.contains(sender.tag) else { return }
        let c = displayed[sender.tag]
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = L10n.t(.connectorConfirmDisconnectTitleFmt, c.name)
        alert.informativeText = L10n.t(.connectorConfirmDisconnectBody)
        let confirm = alert.addButton(withTitle: L10n.t(.agentDrop))
        confirm.hasDestructiveAction = true
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        busy = true
        testingId = nil
        renderList()
        let client = self.client
        let account = accountId
        let gen = generation
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var failure: Error?
            var lib: AgentLibrary?
            do {
                lib = try client.connectorDisconnect(id: c.id, generation: gen, account: account)
            } catch {
                let code = ConnectorControlError.code(of: error) ?? ""
                if code == "revision_conflict", let fresh = try? client.agent(["op": "list"], as: AgentLibrary.self) {
                    do {
                        lib = try client.connectorDisconnect(id: c.id, generation: fresh.catalog.generation, account: fresh.account_id)
                    } catch { failure = error }
                } else if code == "not_found" {
                    lib = try? client.agent(["op": "list"], as: AgentLibrary.self)
                } else {
                    failure = error
                }
            }
            let keychainError = KeychainStore.deleteToken(service: c.keychainServiceName, account: c.id)
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.busy = false
                if let failure = failure {
                    self.setNotice(ConnectorControlError.localizedMessage(for: failure), style: .error)
                    if let lib = lib { self.applyLibrary(lib) }
                    self.renderList()
                    self.reloadAfterFailure(keepNotice: true)
                    return
                }
                if let lib = lib { self.applyLibrary(lib) }
                if keychainError != nil {
                    self.setNotice(L10n.t(.connectorDisconnectedFmt, c.name) + " " + L10n.t(.connectorKeychainCleanupFailed), style: .error)
                } else {
                    self.setNotice(L10n.t(.connectorDisconnectedFmt, c.name), style: .success)
                }
                self.renderList()
            }
        }
    }

    // MARK: Overlay

    private func presentOverlay(_ content: NSView, width: CGFloat, height: CGFloat?) {
        // Only drop the previous card here; the caller has already installed the
        // new wizard/manage controller and must not be aborted.
        overlayCard?.removeFromSuperview()
        overlayCard = nil
        overlayHost.isHidden = false
        let card = NSView()
        card.wantsLayer = true
        card.layer?.backgroundColor = Theme.Colors.cardBackground.cgColor
        card.layer?.cornerRadius = 14
        card.layer?.borderWidth = 1
        card.layer?.borderColor = Theme.Colors.cardBorder.cgColor
        card.layer?.shadowColor = NSColor.black.cgColor
        card.layer?.shadowOpacity = 0.18
        card.layer?.shadowRadius = 22
        card.layer?.shadowOffset = CGSize(width: 0, height: -8)
        card.translatesAutoresizingMaskIntoConstraints = false
        overlayHost.addSubview(card)
        content.translatesAutoresizingMaskIntoConstraints = false
        card.addSubview(content)
        let preferredWidth = card.widthAnchor.constraint(equalToConstant: width)
        preferredWidth.priority = .defaultHigh
        NSLayoutConstraint.activate([
            card.centerXAnchor.constraint(equalTo: overlayHost.centerXAnchor),
            card.centerYAnchor.constraint(equalTo: overlayHost.centerYAnchor),
            preferredWidth,
            card.widthAnchor.constraint(lessThanOrEqualTo: overlayHost.widthAnchor, constant: -40),
            card.heightAnchor.constraint(lessThanOrEqualTo: overlayHost.heightAnchor, constant: -40),
            content.topAnchor.constraint(equalTo: card.topAnchor, constant: 20),
            content.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -20),
            content.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 22),
            content.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -22),
        ])
        if let height = height {
            let preferredHeight = card.heightAnchor.constraint(equalToConstant: height)
            preferredHeight.priority = .defaultHigh
            preferredHeight.isActive = true
        }
        overlayCard = card
    }

    private func clearOverlay() {
        wizard?.abort()
        wizard = nil
        manage = nil
        overlayCard?.removeFromSuperview()
        overlayCard = nil
        overlayHost.isHidden = true
    }

    private func dismissOverlay() {
        clearOverlay()
    }
}

// MARK: - Add connector wizard

struct ConnectorOverlayOutcome {
    let changed: Bool
    let notice: String?
    let isError: Bool
}

private enum ConnectorStepChipState {
    case completed
    case current
    case upcoming
}

private func connectorStepChip(number: Int, title: String, state: ConnectorStepChipState, identifier: String) -> NSView {
    let badge = NSView()
    badge.wantsLayer = true
    badge.layer?.cornerRadius = 8
    badge.translatesAutoresizingMaskIntoConstraints = false
    badge.widthAnchor.constraint(equalToConstant: 16).isActive = true
    badge.heightAnchor.constraint(equalToConstant: 16).isActive = true
    let numberLabel = NSTextField(labelWithString: "\(number)")
    numberLabel.font = .systemFont(ofSize: 10, weight: .semibold)
    numberLabel.alignment = .center
    numberLabel.translatesAutoresizingMaskIntoConstraints = false
    badge.addSubview(numberLabel)
    NSLayoutConstraint.activate([
        numberLabel.centerXAnchor.constraint(equalTo: badge.centerXAnchor),
        numberLabel.centerYAnchor.constraint(equalTo: badge.centerYAnchor),
    ])
    let text = NSTextField(labelWithString: title)
    text.font = .systemFont(ofSize: 11, weight: state == .current ? .semibold : .regular)
    let row = NSStackView(views: [badge, text])
    row.orientation = .horizontal
    row.alignment = .centerY
    row.spacing = 4
    row.translatesAutoresizingMaskIntoConstraints = false
    row.identifier = NSUserInterfaceItemIdentifier(identifier)
    row.setAccessibilityLabel("\(number) \(title)")
    switch state {
    case .completed:
        badge.layer?.backgroundColor = Theme.Colors.brandLight.cgColor
        numberLabel.stringValue = "✓"
        numberLabel.textColor = Theme.Colors.brand
        text.textColor = Theme.Colors.brand
    case .current:
        badge.layer?.backgroundColor = Theme.Colors.brand.cgColor
        numberLabel.textColor = .white
        text.textColor = Theme.Colors.brand
    case .upcoming:
        badge.layer?.backgroundColor = Theme.Colors.statusInactiveBg.cgColor
        numberLabel.textColor = Theme.Colors.textSecondary
        text.textColor = Theme.Colors.textSecondary
    }
    return row
}

final class ConnectorWizardController: NSObject, NSTextFieldDelegate, NSTextViewDelegate {
    let view = NSView()
    var onClose: ((ConnectorOverlayOutcome) -> Void)?

    private enum Step: Int {
        case kind = 0
        case info
        case credential
        case review
        case done
    }

    private struct ProbeAttempt {
        let catalog: AgentLibrary?
        let error: Error?
    }

    private let client: BrainClient
    private var accountId: String
    private var generation: UInt64
    private var knownIds: Set<String>
    private var step: Step = .kind
    private var selectedKind: ConnectorKind?
    private var nameText = ""
    private var endpointText = ""
    private var merchantText = ""
    private var tokenText = ""
    private var fieldErrors: [String: String] = [:]
    private var notice: ConnectorNotice?
    private var draft: ConnectorInstance?
    private var tools: [ConnectorTool] = []
    private var selectedTools: Set<String> = []
    private var approvalSaved = false
    private var testToolName: String?
    private var testArgsText = "{}"
    private var testOutput: String?
    private var testOutputError = false
    private var testBusy = false
    private var busy = false
    private var closed = false
    private var tokenJustSaved = false
    private var focusedStep: Step?
    private var validateWork: DispatchWorkItem?
    private var validateToken = UUID()

    private let headerHost = NSStackView()
    private let scroll = NSScrollView()
    private let document = FlippedView()
    private let bodyStack = NSStackView()
    private let footerHost = NSStackView()
    private var forms: [String: ThemeFormField] = [:]
    private var argsTextView: NSTextView?

    init(client: BrainClient, accountId: String, generation: UInt64, knownIds: Set<String>) {
        self.client = client
        self.accountId = accountId
        self.generation = generation
        self.knownIds = knownIds
        super.init()
        build()
        render()
    }

    deinit {
        validateWork?.cancel()
    }

    func abort() {
        closed = true
        validateWork?.cancel()
    }

    private func build() {
        view.translatesAutoresizingMaskIntoConstraints = false
        view.wantsLayer = true
        headerHost.orientation = .vertical
        headerHost.alignment = .leading
        headerHost.spacing = 10
        headerHost.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(headerHost)
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(scroll)
        document.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = document
        bodyStack.orientation = .vertical
        bodyStack.alignment = .leading
        bodyStack.spacing = 12
        bodyStack.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(bodyStack)
        footerHost.orientation = .horizontal
        footerHost.alignment = .centerY
        footerHost.spacing = 8
        footerHost.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(footerHost)
        NSLayoutConstraint.activate([
            headerHost.topAnchor.constraint(equalTo: view.topAnchor),
            headerHost.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            headerHost.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: headerHost.bottomAnchor, constant: 12),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: footerHost.topAnchor, constant: -12),
            footerHost.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            footerHost.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            footerHost.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            footerHost.heightAnchor.constraint(greaterThanOrEqualToConstant: 32),
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            bodyStack.topAnchor.constraint(equalTo: document.topAnchor),
            bodyStack.leadingAnchor.constraint(equalTo: document.leadingAnchor),
            bodyStack.trailingAnchor.constraint(equalTo: document.trailingAnchor),
            bodyStack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -4),
        ])
    }

    // MARK: Rendering

    private func render() {
        guard !closed else { return }
        forms.removeAll()
        argsTextView = nil
        renderHeader()
        bodyStack.arrangedSubviews.forEach { bodyStack.removeArrangedSubview($0); $0.removeFromSuperview() }
        renderBody()
        renderFooter()
    }

    private func renderHeader() {
        headerHost.arrangedSubviews.forEach { headerHost.removeArrangedSubview($0); $0.removeFromSuperview() }
        let title = NSTextField(labelWithString: L10n.t(.connectorWizardTitle))
        title.font = .systemFont(ofSize: 18, weight: .semibold)
        title.textColor = Theme.Colors.textPrimary
        title.setAccessibilityLabel(L10n.t(.connectorWizardTitle))
        let closeImage = NSImage(systemSymbolName: "xmark", accessibilityDescription: L10n.t(.cancel)) ?? NSImage()
        let close = NSButton(image: closeImage, target: self, action: #selector(cancelTapped))
        close.isBordered = false
        close.contentTintColor = Theme.Colors.textSecondary
        close.toolTip = L10n.t(.cancel)
        close.setAccessibilityLabel(L10n.t(.cancel))
        close.identifier = NSUserInterfaceItemIdentifier("connector.wizard.close")
        close.isEnabled = !busy
        close.translatesAutoresizingMaskIntoConstraints = false
        close.widthAnchor.constraint(equalToConstant: 26).isActive = true
        close.heightAnchor.constraint(equalToConstant: 26).isActive = true
        let titleRow = NSStackView(views: [title, connectorSpacer(), close])
        titleRow.alignment = .centerY
        titleRow.spacing = 8
        connectorAppendFullWidth(headerHost, titleRow)
        let steps = [L10n.t(.connectorStepKind), L10n.t(.connectorStepInfo), L10n.t(.connectorStepCredential), L10n.t(.connectorStepReview)]
        let current = step == .done ? steps.count : step.rawValue
        let stepRow = NSStackView()
        stepRow.orientation = .horizontal
        stepRow.alignment = .centerY
        stepRow.spacing = 6
        for (index, name) in steps.enumerated() {
            let state: ConnectorStepChipState = index < current ? .completed : (index == current ? .current : .upcoming)
            stepRow.addArrangedSubview(connectorStepChip(number: index + 1, title: name, state: state, identifier: "connector.wizard.step.\(index + 1)"))
        }
        stepRow.addArrangedSubview(connectorSpacer())
        connectorAppendFullWidth(headerHost, stepRow)
        connectorAppendFullWidth(headerHost, connectorLine())
    }

    private func appendBody(_ view: NSView) {
        view.translatesAutoresizingMaskIntoConstraints = false
        bodyStack.addArrangedSubview(view)
        view.widthAnchor.constraint(equalTo: bodyStack.widthAnchor).isActive = true
    }

    private func renderBody() {
        switch step {
        case .kind: renderKind()
        case .info: renderInfo()
        case .credential: renderCredential()
        case .review: renderReview()
        case .done: renderDone()
        }
    }

    private func renderKind() {
        let intro = ThemePageStyle.caption(L10n.t(.connectorKindIntro))
        intro.maximumNumberOfLines = 3
        appendBody(intro)
        let cards = NSStackView()
        cards.orientation = .horizontal
        cards.alignment = .top
        cards.spacing = 10
        cards.distribution = .fillEqually
        var tag = 0
        for kind in [ConnectorKind.readonlyGateway, ConnectorKind.mcp] {
            let card = ConnectorChoiceCard(symbol: kind.symbol, cardTitle: kind.fullTitle, detail: kind.scopeDescription, target: self, action: #selector(kindTapped(_:)))
            card.tag = tag
            card.selectedState = selectedKind == kind
            card.identifier = NSUserInterfaceItemIdentifier("connector.wizard.kind." + (kind == .mcp ? "mcp" : "gateway"))
            card.setAccessibilityLabel(kind.fullTitle + "。" + kind.scopeDescription)
            cards.addArrangedSubview(card)
            tag += 1
        }
        appendBody(cards)
    }

    private func fieldHeader(_ kind: ConnectorKind) -> NSView {
        let icon = agentIcon(kind.symbol, color: kind.color, size: 30)
        let title = NSTextField(labelWithString: kind.fullTitle)
        title.font = .systemFont(ofSize: 13, weight: .semibold)
        title.textColor = Theme.Colors.textPrimary
        let row = NSStackView(views: [icon, title, connectorSpacer()])
        row.alignment = .centerY
        row.spacing = 8
        return row
    }

    private func makeField(_ key: String, label: String, placeholder: String, helper: String, text: String, secure: Bool) -> ThemeFormField {
        let field: NSTextField = secure ? NSSecureTextField() : NSTextField()
        let form = ThemeFormField(label: label, placeholder: placeholder, helper: helper, field: field)
        field.delegate = self
        field.identifier = NSUserInterfaceItemIdentifier("connector.wizard." + key)
        field.setAccessibilityLabel(label)
        field.stringValue = text
        field.isEnabled = !busy
        field.target = self
        field.action = #selector(primaryActionFromField)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        form.input.heightAnchor.constraint(equalToConstant: 34).isActive = true
        return form
    }

    private func renderInfo() {
        guard let kind = selectedKind else { return }
        appendBody(fieldHeader(kind))
        let nameForm = makeField("name", label: L10n.t(.connectorNameLabel), placeholder: L10n.t(.connectorNamePlaceholder), helper: L10n.t(.connectorNameHint), text: nameText, secure: false)
        let endpointForm = makeField("endpoint", label: L10n.t(.agentHost), placeholder: kind.endpointPlaceholder, helper: kind.endpointHint, text: endpointText, secure: false)
        forms["name"] = nameForm
        forms["endpoint"] = endpointForm
        appendBody(nameForm)
        appendBody(endpointForm)
        if kind == .readonlyGateway {
            let merchantForm = makeField("merchant", label: L10n.t(.connectorMerchantLabel), placeholder: L10n.t(.connectorMerchantPlaceholder), helper: L10n.t(.connectorMerchantHint), text: merchantText, secure: false)
            forms["merchant"] = merchantForm
            appendBody(merchantForm)
        }
        if let notice = notice { appendBody(connectorNoticeLabel(notice)) }
        let note = ThemePageStyle.caption(L10n.t(.connectorInfoNote))
        note.maximumNumberOfLines = 3
        appendBody(note)
        applyFieldErrors()
        if focusedStep != .info {
            focusedStep = .info
            DispatchQueue.main.async { [weak self] in
                guard let self = self, !self.closed, self.step == .info else { return }
                if let field = self.forms["name"]?.input.textField {
                    field.window?.makeFirstResponder(field)
                }
            }
        }
    }

    private func connectionSummaryCard(_ c: ConnectorInstance) -> NSView {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        box.fillColor = Theme.Colors.pageBackground
        let icon = agentIcon(c.kindValue.symbol, color: c.kindValue.color, size: 34)
        let name = NSTextField(labelWithString: c.name)
        name.font = .systemFont(ofSize: 14, weight: .semibold)
        name.textColor = Theme.Colors.textPrimary
        name.lineBreakMode = .byTruncatingTail
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let badge = connectorTag(c.kindValue.badge, color: c.kindValue.color)
        let status = ThemeStatusTag(status: c.statusValue.theme, customText: c.statusValue.title)
        let titleRow = NSStackView(views: [name, badge, status, connectorSpacer()])
        titleRow.alignment = .centerY
        titleRow.spacing = 6
        let meta = NSTextField(labelWithString: c.metaLine)
        meta.font = .systemFont(ofSize: 12)
        meta.textColor = Theme.Colors.textSecondary
        meta.lineBreakMode = .byTruncatingMiddle
        meta.toolTip = c.endpoint
        meta.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let info = NSStackView(views: [titleRow, meta])
        info.orientation = .vertical
        info.alignment = .leading
        info.spacing = 4
        info.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        info.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        let row = NSStackView(views: [icon, info])
        row.alignment = .centerY
        row.spacing = 10
        box.setContent(row, inset: 12)
        return box
    }

    private func renderCredential() {
        guard let draft = draft else { return }
        appendBody(connectionSummaryCard(draft))
        if draft.requiresToken {
            let tokenStatus = KeychainStore.status(service: draft.keychainServiceName, account: draft.id)
            let statusLabel = NSTextField(labelWithString: L10n.t(.connectorKeychainStatusFmt, ConnectorLogic.keychainStatusTitle(tokenStatus)))
            statusLabel.font = .systemFont(ofSize: 12)
            statusLabel.textColor = Theme.Colors.textSecondary
            statusLabel.identifier = NSUserInterfaceItemIdentifier("connector.wizard.keychainStatus")
            appendBody(statusLabel)
            let helper = L10n.t(.connectorKeychainHintFmt, draft.keychainServiceName, draft.id)
            let tokenForm = makeField("token", label: L10n.t(.connectorTokenLabel), placeholder: L10n.t(.connectorTokenPlaceholder), helper: helper, text: tokenText, secure: true)
            forms["token"] = tokenForm
            appendBody(tokenForm)
            let saveToken = connectorSecondaryButton(L10n.t(.connectorTokenSave), target: self, action: #selector(saveTokenOnly), identifier: "connector.wizard.saveToken")
            saveToken.isEnabled = !busy
            let keychain = connectorSecondaryButton(L10n.t(.connectorOpenKeychain), target: self, action: #selector(openKeychain), identifier: "connector.wizard.openKeychain")
            keychain.isEnabled = !busy
            let row = NSStackView(views: [saveToken, keychain, connectorSpacer()])
            row.alignment = .centerY
            row.spacing = 8
            appendBody(row)
            let manual = ThemePageStyle.caption(L10n.t(.connectorKeychainManualHintFmt, draft.keychainServiceName, draft.id))
            manual.maximumNumberOfLines = 3
            appendBody(manual)
            if tokenJustSaved {
                appendBody(connectorNoticeLabel(ConnectorNotice(text: L10n.t(.connectorTokenSaved), style: .success)))
            }
        } else {
            let noToken = ThemePageStyle.caption(L10n.t(.connectorLocalNoToken))
            noToken.maximumNumberOfLines = 3
            appendBody(noToken)
        }
        if let notice = notice {
            appendBody(connectorNoticeLabel(notice))
            if notice.style == .error {
                let kept = ThemePageStyle.caption(L10n.t(.connectorProbeDraftKept))
                kept.maximumNumberOfLines = 4
                appendBody(kept)
            }
        }
        applyFieldErrors()
    }

    private func renderReview() {
        guard let draft = draft else { return }
        appendBody(ThemePageStyle.sectionTitle(L10n.t(.connectorReviewTitle)))
        if let notice = notice { appendBody(connectorNoticeLabel(notice)) }
        let meta = ThemePageStyle.caption(draft.serverMeta)
        meta.maximumNumberOfLines = 2
        appendBody(meta)
        let desc = ThemePageStyle.caption(L10n.t(.connectorReviewDesc))
        desc.maximumNumberOfLines = 3
        appendBody(desc)
        let selectable = tools.filter { ConnectorLogic.isSelectableTool($0) }
        if tools.isEmpty {
            let empty = ThemePageStyle.caption(L10n.t(.connectorToolsEmpty))
            appendBody(empty)
        } else {
            let actions = NSStackView()
            actions.orientation = .horizontal
            actions.alignment = .centerY
            actions.spacing = 8
            if !selectable.isEmpty {
                let selectAll = connectorSecondaryButton(L10n.t(.connectorSelectAllReadOnly), target: self, action: #selector(selectAllTools), identifier: "connector.wizard.selectAll")
                selectAll.isEnabled = !busy
                actions.addArrangedSubview(selectAll)
            }
            if !selectedTools.isEmpty {
                let clear = connectorSecondaryButton(L10n.t(.connectorClearSelection), target: self, action: #selector(clearTools), identifier: "connector.wizard.clearSelection")
                clear.isEnabled = !busy
                actions.addArrangedSubview(clear)
            }
            actions.addArrangedSubview(connectorSpacer())
            appendBody(actions)
            let box = NSBox()
            ThemePageStyle.styleCard(box)
            let list = NSStackView()
            list.orientation = .vertical
            list.alignment = .leading
            list.spacing = 10
            for (index, tool) in tools.enumerated() {
                if index > 0 { connectorAppendFullWidth(list, connectorLine()) }
                connectorAppendFullWidth(list, toolRow(tool, index: index))
            }
            box.setContent(list, inset: 12)
            appendBody(box)
            if selectable.isEmpty {
                let info = ThemePageStyle.caption(L10n.t(.connectorNoSelectableTools))
                info.maximumNumberOfLines = 2
                appendBody(info)
            }
        }
        appendBody(readOnlyTestSection())
    }

    private func toolRow(_ tool: ConnectorTool, index: Int) -> NSView {
        let selectable = ConnectorLogic.isSelectableTool(tool)
        let leading: NSView
        if selectable {
            let checkbox = NSButton(checkboxWithTitle: "", target: self, action: #selector(toolToggled(_:)))
            checkbox.tag = index
            checkbox.state = selectedTools.contains(tool.digest) ? .on : .off
            checkbox.isEnabled = !busy
            checkbox.identifier = NSUserInterfaceItemIdentifier("connector.wizard.tool." + tool.name)
            checkbox.setAccessibilityLabel(tool.displayTitle)
            checkbox.translatesAutoresizingMaskIntoConstraints = false
            checkbox.widthAnchor.constraint(equalToConstant: 20).isActive = true
            checkbox.setContentHuggingPriority(.required, for: .horizontal)
            leading = checkbox
        } else {
            let lock = NSImageView(image: NSImage(systemSymbolName: "lock.fill", accessibilityDescription: L10n.t(.connectorToolBlockedReason)) ?? NSImage())
            lock.contentTintColor = Theme.Colors.textSecondary
            lock.translatesAutoresizingMaskIntoConstraints = false
            let holder = NSView()
            holder.translatesAutoresizingMaskIntoConstraints = false
            holder.addSubview(lock)
            NSLayoutConstraint.activate([
                holder.widthAnchor.constraint(equalToConstant: 20),
                lock.centerXAnchor.constraint(equalTo: holder.centerXAnchor),
                lock.topAnchor.constraint(equalTo: holder.topAnchor, constant: 2),
                lock.widthAnchor.constraint(equalToConstant: 15),
                lock.heightAnchor.constraint(equalToConstant: 15),
            ])
            leading = holder
        }
        let nameLabel = NSTextField(labelWithString: tool.displayTitle)
        nameLabel.font = .systemFont(ofSize: 13, weight: .medium)
        nameLabel.textColor = Theme.Colors.textPrimary
        nameLabel.lineBreakMode = .byTruncatingTail
        nameLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        var badges: [NSView] = [nameLabel]
        if tool.readOnly {
            badges.append(connectorTag(L10n.t(.connectorToolReadOnlyTag), color: Theme.Colors.brand))
        } else {
            badges.append(connectorTag(L10n.t(.connectorToolWriteTag), color: .systemOrange))
        }
        if tool.destructive {
            badges.append(connectorTag(L10n.t(.connectorToolDestructiveTag), color: .systemRed))
        }
        let statusColor: NSColor
        switch tool.status {
        case "approved": statusColor = Theme.Colors.brand
        case "pending": statusColor = .systemOrange
        case "unavailable": statusColor = .systemRed
        default: statusColor = Theme.Colors.textSecondary
        }
        badges.append(connectorTag(tool.statusTitle, color: statusColor))
        let titleRow = NSStackView(views: badges)
        titleRow.alignment = .centerY
        titleRow.spacing = 5
        let info = NSStackView()
        info.orientation = .vertical
        info.alignment = .leading
        info.spacing = 3
        info.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        info.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        info.addArrangedSubview(titleRow)
        if tool.name != tool.displayTitle {
            let idLabel = NSTextField(labelWithString: tool.name)
            idLabel.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
            idLabel.textColor = Theme.Colors.textSecondary
            idLabel.lineBreakMode = .byTruncatingTail
            idLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            info.addArrangedSubview(idLabel)
        }
        if !tool.description.isEmpty {
            let description = NSTextField(wrappingLabelWithString: tool.description)
            description.font = .systemFont(ofSize: 12)
            description.textColor = Theme.Colors.textSecondary
            description.maximumNumberOfLines = 2
            description.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            info.addArrangedSubview(description)
            description.widthAnchor.constraint(equalTo: info.widthAnchor).isActive = true
        }
        let params = NSTextField(wrappingLabelWithString: ConnectorLogic.parameterSummary(tool.inputSchema))
        params.font = .systemFont(ofSize: 11)
        params.textColor = Theme.Colors.textSecondary
        params.maximumNumberOfLines = 2
        params.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        info.addArrangedSubview(params)
        params.widthAnchor.constraint(equalTo: info.widthAnchor).isActive = true
        if !selectable {
            let reasonKey = tool.status == "unavailable" ? L10n.t(.connectorToolUnavailableReason) : L10n.t(.connectorToolBlockedReason)
            let reasonText = tool.reason.isEmpty ? reasonKey : reasonKey + "（" + tool.reason + "）"
            let reason = NSTextField(wrappingLabelWithString: reasonText)
            reason.font = .systemFont(ofSize: 11)
            reason.textColor = .systemOrange
            reason.maximumNumberOfLines = 2
            reason.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            info.addArrangedSubview(reason)
            reason.widthAnchor.constraint(equalTo: info.widthAnchor).isActive = true
        }
        let row = NSStackView(views: [leading, info])
        row.alignment = .top
        row.spacing = 8
        return row
    }

    private func makeTextView(text: String, editable: Bool, identifier: String) -> NSTextView {
        let textView = NSTextView()
        textView.isRichText = false
        textView.isEditable = editable
        textView.isSelectable = true
        textView.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        textView.textColor = Theme.Colors.textPrimary
        textView.backgroundColor = Theme.Colors.cardBackground
        textView.insertionPointColor = Theme.Colors.brand
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticLinkDetectionEnabled = false
        textView.isContinuousSpellCheckingEnabled = false
        textView.isGrammarCheckingEnabled = false
        textView.textContainerInset = NSSize(width: 6, height: 6)
        textView.string = text
        textView.identifier = NSUserInterfaceItemIdentifier(identifier)
        textView.setAccessibilityLabel(identifier)
        return textView
    }

    private func editorScroll(_ textView: NSTextView, height: CGFloat) -> NSScrollView {
        let host = NSScrollView()
        host.hasVerticalScroller = true
        host.autohidesScrollers = true
        host.borderType = .lineBorder
        host.drawsBackground = false
        host.translatesAutoresizingMaskIntoConstraints = false
        textView.autoresizingMask = [.width]
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.textContainer?.widthTracksTextView = true
        textView.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        textView.frame = NSRect(x: 0, y: 0, width: 220, height: height)
        host.documentView = textView
        host.heightAnchor.constraint(equalToConstant: height).isActive = true
        return host
    }

    private func readOnlyTestSection() -> NSView {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        box.fillColor = Theme.Colors.pageBackground
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(ThemePageStyle.sectionTitle(L10n.t(.connectorReadOnlyTestTitle)))
        let desc = ThemePageStyle.caption(L10n.t(.connectorReadOnlyTestDesc))
        desc.maximumNumberOfLines = 3
        stack.addArrangedSubview(desc)
        let approved = tools.filter { $0.status == "approved" }
        if approved.isEmpty {
            let hint = ThemePageStyle.caption(L10n.t(.connectorTestNoApproved))
            hint.maximumNumberOfLines = 2
            stack.addArrangedSubview(hint)
        } else {
            let label = NSTextField(labelWithString: L10n.t(.connectorTestToolLabel))
            label.font = .systemFont(ofSize: 12, weight: .medium)
            label.textColor = Theme.Colors.textPrimary
            let popup = NSPopUpButton()
            popup.removeAllItems()
            let currentTool = testToolName ?? approved.first?.name
            var selectedIndex = 0
            for (index, tool) in approved.enumerated() {
                popup.addItem(withTitle: tool.displayTitle + " · " + tool.name)
                popup.lastItem?.representedObject = tool.name
                if tool.name == currentTool { selectedIndex = index }
            }
            popup.selectItem(at: min(selectedIndex, popup.numberOfItems - 1))
            popup.target = self
            popup.action = #selector(testToolChanged(_:))
            popup.identifier = NSUserInterfaceItemIdentifier("connector.wizard.testTool")
            popup.setAccessibilityLabel(L10n.t(.connectorTestToolLabel))
            popup.isEnabled = !busy && !testBusy
            popup.widthAnchor.constraint(greaterThanOrEqualToConstant: 220).isActive = true
            let popupRow = NSStackView(views: [label, popup, connectorSpacer()])
            popupRow.alignment = .centerY
            popupRow.spacing = 8
            stack.addArrangedSubview(popupRow)
            let argsLabel = NSTextField(labelWithString: L10n.t(.connectorTestArgsLabel))
            argsLabel.font = .systemFont(ofSize: 12, weight: .medium)
            argsLabel.textColor = Theme.Colors.textPrimary
            stack.addArrangedSubview(argsLabel)
            let args = makeTextView(text: testArgsText, editable: true, identifier: "connector.wizard.testArgs")
            args.delegate = self
            argsTextView = args
            let argsScroll = editorScroll(args, height: 68)
            stack.addArrangedSubview(argsScroll)
            let runTitle = testBusy ? L10n.t(.connectorRunningTest) : L10n.t(.connectorRunTest)
            let run = connectorSecondaryButton(runTitle, target: self, action: #selector(runReadOnlyTest), identifier: "connector.wizard.runTest")
            run.isEnabled = !busy && !testBusy
            let runRow = NSStackView(views: [connectorSpacer(), run])
            runRow.alignment = .centerY
            stack.addArrangedSubview(runRow)
            if let output = testOutput {
                let outTitle = NSTextField(labelWithString: testOutputError ? L10n.t(.connectorTestOutputError) : L10n.t(.connectorTestOutputLabel))
                outTitle.font = .systemFont(ofSize: 12, weight: .medium)
                outTitle.textColor = testOutputError ? .systemRed : Theme.Colors.textPrimary
                stack.addArrangedSubview(outTitle)
                let outView = makeTextView(text: output, editable: false, identifier: "connector.wizard.testOutput")
                if testOutputError { outView.textColor = .systemRed }
                let outScroll = editorScroll(outView, height: 84)
                stack.addArrangedSubview(outScroll)
            }
            // Keep every row as wide as the card so wrapping labels and buttons align.
            for sub in stack.arrangedSubviews {
                sub.translatesAutoresizingMaskIntoConstraints = false
                if sub is NSScrollView || sub is NSStackView || sub is NSTextField && (sub as? NSTextField)?.maximumNumberOfLines != 1 {
                    sub.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
                }
            }
        }
        box.setContent(stack, inset: 13)
        return box
    }

    private func renderDone() {
        guard let connection = draft else { return }
        let icon = agentIcon("checkmark.circle.fill", color: Theme.Colors.brand, size: 48)
        let title = NSTextField(labelWithString: L10n.t(.connectorAddedFmt, connection.name))
        title.font = .systemFont(ofSize: 16, weight: .semibold)
        title.textColor = Theme.Colors.textPrimary
        title.alignment = .center
        title.lineBreakMode = .byTruncatingTail
        let status = ThemeStatusTag(status: connection.statusValue.theme, customText: connection.statusValue.title)
        let summary = NSTextField(labelWithString: ConnectorLogic.summary(for: connection))
        summary.font = .systemFont(ofSize: 12)
        summary.textColor = Theme.Colors.textSecondary
        let statusRow = NSStackView(views: [status, summary])
        statusRow.alignment = .centerY
        statusRow.spacing = 8
        let meta = NSTextField(labelWithString: connection.metaLine)
        meta.font = .systemFont(ofSize: 12)
        meta.textColor = Theme.Colors.textSecondary
        meta.alignment = .center
        meta.lineBreakMode = .byTruncatingMiddle
        meta.toolTip = connection.endpoint
        let desc = NSTextField(wrappingLabelWithString: connection.kindValue == .readonlyGateway ? L10n.t(.connectorDoneDescGateway) : L10n.t(.connectorDoneDescMcp))
        desc.font = .systemFont(ofSize: 12)
        desc.textColor = Theme.Colors.textSecondary
        desc.alignment = .center
        desc.maximumNumberOfLines = 4
        desc.widthAnchor.constraint(equalToConstant: 380).isActive = true
        meta.widthAnchor.constraint(equalToConstant: 380).isActive = true
        let stack = NSStackView(views: [icon, title, statusRow, meta, desc])
        stack.orientation = .vertical
        stack.alignment = .centerX
        stack.spacing = 10
        stack.edgeInsets = NSEdgeInsets(top: 24, left: 16, bottom: 18, right: 16)
        appendBody(stack)
    }

    private func renderFooter() {
        footerHost.arrangedSubviews.forEach { footerHost.removeArrangedSubview($0); $0.removeFromSuperview() }
        func add(_ view: NSView) {
            view.translatesAutoresizingMaskIntoConstraints = false
            footerHost.addArrangedSubview(view)
        }
        let cancel = connectorSecondaryButton(L10n.t(.cancel), target: self, action: #selector(cancelTapped), identifier: "connector.wizard.cancel")
        cancel.isEnabled = !busy
        switch step {
        case .kind:
            add(cancel)
            add(connectorSpacer())
            let next = connectorPrimaryButton(L10n.t(.connectorNext), target: self, action: #selector(kindNextTapped), identifier: "connector.wizard.next")
            next.isEnabled = selectedKind != nil && !busy
            add(next)
        case .info:
            add(cancel)
            let back = connectorSecondaryButton(L10n.t(.connectorBack), target: self, action: #selector(backToKind), identifier: "connector.wizard.back")
            back.isEnabled = !busy
            add(back)
            add(connectorSpacer())
            let next = connectorPrimaryButton(L10n.t(.connectorNext), target: self, action: #selector(infoNextTapped), identifier: "connector.wizard.next")
            next.isEnabled = !busy
            add(next)
        case .credential:
            add(cancel)
            let back = connectorSecondaryButton(L10n.t(.connectorBack), target: self, action: #selector(backToInfo), identifier: "connector.wizard.back")
            back.isEnabled = !busy
            add(back)
            add(connectorSpacer())
            let title = (notice?.style == .error && draft != nil) ? L10n.t(.connectorProbeRetry) : L10n.t(.connectorSaveAndTest)
            let next = connectorPrimaryButton(title, target: self, action: #selector(saveAndTest), identifier: "connector.wizard.saveAndTest")
            next.isEnabled = !busy
            add(next)
        case .review:
            add(cancel)
            let back = connectorSecondaryButton(L10n.t(.connectorBack), target: self, action: #selector(backToCredential), identifier: "connector.wizard.back")
            back.isEnabled = !busy
            add(back)
            add(connectorSpacer())
            let selectable = tools.filter { ConnectorLogic.isSelectableTool($0) }
            if selectable.isEmpty {
                let finish = connectorPrimaryButton(L10n.t(.connectorFinish), target: self, action: #selector(finishFromReview), identifier: "connector.wizard.finish")
                finish.isEnabled = !busy
                add(finish)
            } else if approvalSaved {
                let update = connectorSecondaryButton(L10n.t(.connectorUpdateApproval), target: self, action: #selector(saveApproveTapped), identifier: "connector.wizard.approve")
                update.isEnabled = !busy
                add(update)
                let finish = connectorPrimaryButton(L10n.t(.connectorFinish), target: self, action: #selector(finishFromReview), identifier: "connector.wizard.finish")
                finish.isEnabled = !busy
                add(finish)
            } else {
                let finish = connectorSecondaryButton(L10n.t(.connectorFinish), target: self, action: #selector(finishFromReview), identifier: "connector.wizard.finish")
                finish.isEnabled = !busy
                add(finish)
                let approve = connectorPrimaryButton(L10n.t(.connectorSaveApprove), target: self, action: #selector(saveApproveTapped), identifier: "connector.wizard.approve")
                approve.isEnabled = !busy
                add(approve)
            }
        case .done:
            add(connectorSpacer())
            let finish = connectorPrimaryButton(L10n.t(.connectorFinish), target: self, action: #selector(completeTapped), identifier: "connector.wizard.done")
            add(finish)
        }
    }
    // MARK: Actions

    @objc private func kindTapped(_ sender: NSButton) {
        guard !busy else { return }
        selectedKind = sender.tag == 1 ? .mcp : .readonlyGateway
        notice = nil
        fieldErrors = [:]
        render()
    }

    @objc private func kindNextTapped() {
        guard !busy, selectedKind != nil else { return }
        notice = nil
        fieldErrors = [:]
        step = .info
        render()
    }

    @objc private func backToKind() {
        guard !busy else { return }
        validateWork?.cancel()
        notice = nil
        fieldErrors = [:]
        step = .kind
        render()
    }

    @objc private func primaryActionFromField() {
        switch step {
        case .info: infoNextTapped()
        case .credential: saveAndTest()
        default: break
        }
    }

    private func background<T>(_ work: @escaping () throws -> T, _ done: @escaping (Result<T, Error>) -> Void) {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try work() }
            DispatchQueue.main.async {
                guard let self = self, !self.closed else { return }
                done(result)
            }
        }
    }

    private func messages(for errors: [ConnectorFieldError], kind: ConnectorKind) -> [String: String] {
        var out: [String: String] = [:]
        for error in errors {
            out[error.field] = ConnectorLogic.fieldMessage(field: error.field, code: error.code, kind: kind)
        }
        return out
    }

    private func localFieldErrors() -> [String: String] {
        let kind = selectedKind ?? .readonlyGateway
        let errors = ConnectorLogic.validate(kind: kind, name: nameText, endpoint: endpointText, merchant: merchantText)
        return messages(for: errors, kind: kind)
    }

    private func helperForField(_ key: String) -> String {
        if key == "token" {
            guard let draft = draft else { return "" }
            return L10n.t(.connectorKeychainHintFmt, draft.keychainServiceName, draft.id)
        }
        return ConnectorLogic.helperText(for: key, kind: selectedKind)
    }

    private func applyFieldErrors() {
        for (key, form) in forms {
            if let message = fieldErrors[key] {
                form.setError(message)
            } else {
                form.setNormal(helper: helperForField(key))
            }
        }
    }

    func controlTextDidChange(_ obj: Notification) {
        guard let field = obj.object as? NSTextField, let id = field.identifier?.rawValue else { return }
        switch id {
        case "connector.wizard.name": nameText = field.stringValue
        case "connector.wizard.endpoint": endpointText = field.stringValue
        case "connector.wizard.merchant": merchantText = field.stringValue
        case "connector.wizard.token": tokenText = field.stringValue
        default: return
        }
        if id != "connector.wizard.token", step == .info {
            liveValidate()
        }
    }

    func textDidChange(_ notification: Notification) {
        guard let textView = notification.object as? NSTextView,
              textView.identifier?.rawValue == "connector.wizard.testArgs" else { return }
        testArgsText = textView.string
    }

    private func liveValidate() {
        guard step == .info, !busy else { return }
        fieldErrors = localFieldErrors()
        applyFieldErrors()
        validateWork?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.validateRemoteSilently() }
        validateWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: work)
    }

    private func validateRemoteSilently() {
        guard let kind = selectedKind, step == .info, !busy else { return }
        let marker = UUID()
        validateToken = marker
        let name = ConnectorLogic.trimmed(nameText)
        let endpoint = ConnectorLogic.trimmed(endpointText)
        let merchant = kind == .readonlyGateway ? ConnectorLogic.trimmed(merchantText) : nil
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.connectorValidate(kind: kind, name: name, endpoint: endpoint, merchant: merchant) }
            DispatchQueue.main.async {
                guard let self = self, !self.closed, self.validateToken == marker, self.step == .info, !self.busy else { return }
                guard case .success(let validation) = result else { return }
                if validation.valid {
                    self.fieldErrors = [:]
                } else {
                    self.fieldErrors = self.messages(for: validation.errors, kind: kind)
                    if self.fieldErrors.isEmpty {
                        self.notice = ConnectorNotice(text: L10n.t(.connectorValidationFailed), style: .error)
                    }
                }
                self.applyFieldErrors()
            }
        }
    }

    @objc private func infoNextTapped() {
        guard step == .info, !busy, let kind = selectedKind else { return }
        validateWork?.cancel()
        validateToken = UUID()
        let name = ConnectorLogic.trimmed(nameText)
        let endpoint = ConnectorLogic.trimmed(endpointText)
        let merchant = kind == .readonlyGateway ? ConnectorLogic.trimmed(merchantText) : ""
        let local = localFieldErrors()
        if !local.isEmpty {
            fieldErrors = local
            notice = ConnectorNotice(text: L10n.t(.connectorValidationFailed), style: .error)
            render()
            return
        }
        busy = true
        notice = nil
        fieldErrors = [:]
        render()
        let client = self.client
        let account = accountId
        let gen = generation
        let known = knownIds
        background({
            let validation = try client.connectorValidate(kind: kind, name: name, endpoint: endpoint, merchant: kind == .readonlyGateway ? merchant : nil)
            guard validation.valid else { throw ConnectorFieldErrorsError(errors: validation.errors) }
            let normalized = validation.normalized
            let finalName = normalized.map { ConnectorLogic.trimmed($0.name) }.flatMap { $0.isEmpty ? nil : $0 } ?? name
            let finalEndpoint = normalized.map { $0.endpoint }.flatMap { $0.isEmpty ? nil : $0 } ?? endpoint
            let finalMerchant: String? = kind == .readonlyGateway ? (normalized?.merchant ?? merchant) : nil
            let lib = try client.connectorConnect(kind: kind, name: finalName, endpoint: finalEndpoint, merchant: finalMerchant, generation: gen, account: account)
            return (lib, finalName, finalEndpoint, finalMerchant)
        }, { [weak self] result in
            guard let self = self else { return }
            self.busy = false
            switch result {
            case .success(let payload):
                let lib = payload.0
                let connections = lib.catalog.connections
                self.accountId = lib.account_id
                self.generation = lib.catalog.generation
                self.knownIds = Set(connections.map { $0.id })
                let created = connections.first { !known.contains($0.id) }
                    ?? connections.last { $0.kindValue == kind && $0.name == payload.1 }
                    ?? connections.last
                guard let connection = created else {
                    self.notice = ConnectorNotice(text: L10n.t(.connectorErrorGeneric), style: .error)
                    self.render()
                    return
                }
                self.draft = connection
                self.nameText = connection.name
                self.endpointText = connection.endpoint
                if let merchant = connection.merchant { self.merchantText = merchant }
                self.tools = connection.tools
                self.selectedTools = Set(connection.tools.filter { $0.status == "approved" }.map { $0.digest })
                self.approvalSaved = false
                self.tokenText = ""
                self.tokenJustSaved = false
                self.testToolName = connection.tools.first(where: { $0.status == "approved" })?.name
                self.testArgsText = "{}"
                self.testOutput = nil
                self.testOutputError = false
                self.fieldErrors = [:]
                self.notice = nil
                self.step = .credential
                self.render()
            case .failure(let error):
                if let fieldError = error as? ConnectorFieldErrorsError {
                    self.fieldErrors = self.messages(for: fieldError.errors, kind: kind)
                    self.notice = ConnectorNotice(text: L10n.t(.connectorValidationFailed), style: .error)
                    if self.fieldErrors.isEmpty {
                        self.notice = ConnectorNotice(text: ConnectorControlError.localizedMessage(for: error), style: .error)
                    }
                } else {
                    let code = ConnectorControlError.code(of: error) ?? ""
                    self.notice = ConnectorNotice(text: ConnectorControlError.localizedMessage(for: error), style: .error)
                    if code == "revision_conflict" || code == "limit_reached" || code == "not_found" {
                        self.refreshAccountCatalog()
                    }
                }
                self.render()
            }
        })
    }

    private func refreshAccountCatalog(then: (() -> Void)? = nil) {
        let client = self.client
        background({ try client.agent(["op": "list"], as: AgentLibrary.self) }, { [weak self] result in
            guard let self = self else { return }
            if case .success(let lib) = result {
                self.accountId = lib.account_id
                self.generation = lib.catalog.generation
                self.knownIds = Set(lib.catalog.connections.map { $0.id })
                if let id = self.draft?.id, let updated = lib.catalog.connections.first(where: { $0.id == id }) {
                    self.draft = updated
                    self.tools = updated.tools
                }
            }
            then?()
        })
    }

    private func applyCatalogForWizard(_ lib: AgentLibrary) {
        accountId = lib.account_id
        generation = lib.catalog.generation
        knownIds = Set(lib.catalog.connections.map { $0.id })
        if let id = draft?.id, let updated = lib.catalog.connections.first(where: { $0.id == id }) {
            draft = updated
            tools = updated.tools
        }
    }

    @objc private func openKeychain() {
        ConnectorKeychainAccess.open()
    }

    @objc private func saveTokenOnly() {
        guard let draft = draft, !busy else { return }
        let token = ConnectorLogic.trimmed(tokenText)
        guard !token.isEmpty else {
            notice = ConnectorNotice(text: L10n.t(.connectorTokenEmpty), style: .error)
            render()
            return
        }
        if let error = KeychainStore.saveToken(service: draft.keychainServiceName, account: draft.id, token: token) {
            notice = ConnectorNotice(text: L10n.t(.connectorTokenKeychainErrorFmt, error.message), style: .error)
            render()
            return
        }
        tokenText = ""
        tokenJustSaved = true
        probeDraft(startNotice: L10n.t(.connectorTokenSaved))
    }

    @objc private func saveAndTest() {
        guard let draft = draft, !busy else { return }
        if draft.requiresToken {
            let token = ConnectorLogic.trimmed(tokenText)
            if !token.isEmpty {
                if let error = KeychainStore.saveToken(service: draft.keychainServiceName, account: draft.id, token: token) {
                    notice = ConnectorNotice(text: L10n.t(.connectorTokenKeychainErrorFmt, error.message), style: .error)
                    render()
                    return
                }
                tokenText = ""
                tokenJustSaved = true
            }
            guard KeychainStore.status(service: draft.keychainServiceName, account: draft.id) == .present else {
                notice = ConnectorNotice(text: L10n.t(.connectorErrorCredentialRequired), style: .error)
                render()
                return
            }
        }
        probeDraft(startNotice: nil)
    }

    private func probeDraft(startNotice: String?) {
        guard let draft = draft, !busy else { return }
        let service = draft.keychainServiceName
        let id = draft.id
        let kind = draft.kindValue
        let tokenRequired = draft.requiresToken
        busy = true
        testBusy = false
        notice = ConnectorNotice(text: startNotice ?? L10n.t(.connectorProbing), style: .info)
        fieldErrors = [:]
        render()
        let client = self.client
        let account = accountId
        let gen = generation
        let configured = tokenRequired ? (KeychainStore.status(service: service, account: id) == .present) : true
        background({
            ConnectorProbeRunner.run(client: client, id: id, account: account, generation: gen, configured: configured)
        }, { [weak self] result in
            guard let self = self else { return }
            self.busy = false
            if case .failure(let error) = result {
                self.notice = ConnectorNotice(text: ConnectorControlError.localizedMessage(for: error), style: .error)
                self.render()
                return
            }
            guard case .success(let attempt) = result else { return }
            if let lib = attempt.catalog { self.applyCatalogForWizard(lib) }
            let updated = attempt.catalog?.catalog.connections.first(where: { $0.id == id }) ?? self.draft
            if let error = attempt.error {
                if let updated = updated {
                    self.draft = updated
                    self.tools = updated.tools
                }
                self.notice = ConnectorNotice(text: ConnectorControlError.localizedMessage(for: error), style: .error)
                self.render()
                return
            }
            guard let connected = updated else {
                self.notice = ConnectorNotice(text: L10n.t(.connectorErrorGeneric), style: .error)
                self.render()
                return
            }
            self.draft = connected
            self.tools = connected.tools
            self.selectedTools = Set(connected.tools.filter { $0.status == "approved" }.map { $0.digest })
            self.approvalSaved = false
            self.testToolName = connected.tools.first(where: { $0.status == "approved" })?.name
            self.testArgsText = "{}"
            self.testOutput = nil
            self.testOutputError = false
            self.tokenJustSaved = false
            self.notice = nil
            self.step = kind == .readonlyGateway ? .done : .review
            self.render()
        })
    }

    @objc private func backToCredential() {
        guard !busy else { return }
        notice = nil
        fieldErrors = [:]
        step = .credential
        render()
    }

    @objc private func backToInfo() {
        guard !busy else { return }
        validateWork?.cancel()
        guard let draft = draft else {
            notice = nil
            fieldErrors = [:]
            step = .info
            render()
            return
        }
        busy = true
        notice = ConnectorNotice(text: L10n.t(.connectorCleanupBusy), style: .info)
        render()
        cleanupDraft(draft) { [weak self] failed in
            guard let self = self, !self.closed else { return }
            self.busy = false
            self.draft = nil
            self.tools = []
            self.selectedTools = []
            self.approvalSaved = false
            self.testToolName = nil
            self.testOutput = nil
            self.testOutputError = false
            self.testArgsText = "{}"
            self.tokenText = ""
            self.tokenJustSaved = false
            self.fieldErrors = [:]
            self.notice = failed ? ConnectorNotice(text: L10n.t(.connectorCleanupFailedBack), style: .error) : nil
            self.step = .info
            self.render()
        }
    }

    private func cleanupDraft(_ draft: ConnectorInstance, completion: @escaping (Bool) -> Void) {
        let client = self.client
        let account = accountId
        let gen = generation
        DispatchQueue.global(qos: .userInitiated).async {
            var failed = false
            do {
                _ = try client.connectorDisconnect(id: draft.id, generation: gen, account: account)
            } catch {
                let code = ConnectorControlError.code(of: error) ?? ""
                if code == "not_found" {
                    // already removed
                } else if code == "revision_conflict", let fresh = try? client.agent(["op": "list"], as: AgentLibrary.self) {
                    do {
                        _ = try client.connectorDisconnect(id: draft.id, generation: fresh.catalog.generation, account: fresh.account_id)
                    } catch {
                        failed = ConnectorControlError.code(of: error) != "not_found"
                    }
                } else {
                    failed = true
                }
            }
            _ = KeychainStore.deleteToken(service: draft.keychainServiceName, account: draft.id)
            DispatchQueue.main.async { completion(failed) }
        }
    }

    @objc private func toolToggled(_ sender: NSButton) {
        guard tools.indices.contains(sender.tag), !busy else { return }
        let tool = tools[sender.tag]
        guard ConnectorLogic.isSelectableTool(tool) else {
            sender.state = .off
            return
        }
        if sender.state == .on {
            selectedTools.insert(tool.digest)
        } else {
            selectedTools.remove(tool.digest)
        }
    }

    @objc private func selectAllTools() {
        guard !busy else { return }
        selectedTools = Set(tools.filter { ConnectorLogic.isSelectableTool($0) }.map { $0.digest })
        notice = nil
        render()
    }

    @objc private func clearTools() {
        guard !busy else { return }
        selectedTools = []
        notice = nil
        render()
    }

    @objc private func testToolChanged(_ sender: NSPopUpButton) {
        testToolName = sender.selectedItem?.representedObject as? String
        testOutput = nil
        testOutputError = false
        render()
    }

    @objc private func saveApproveTapped() {
        saveApprove(thenFinish: false)
    }

    @objc private func finishFromReview() {
        guard draft != nil, !busy else { return }
        let selectable = tools.filter { ConnectorLogic.isSelectableTool($0) }
        if selectable.isEmpty {
            finishReview()
            return
        }
        let approvedDigests = Set(tools.filter { $0.status == "approved" }.map { $0.digest })
        if selectedTools != approvedDigests {
            saveApprove(thenFinish: true)
        } else {
            finishReview()
        }
    }

    private func finishReview() {
        guard !closed else { return }
        notice = nil
        step = .done
        render()
    }

    private func saveApprove(thenFinish: Bool) {
        guard let draft = draft, !busy else { return }
        let selectable = tools.filter { ConnectorLogic.isSelectableTool($0) }
        let payload = ConnectorLogic.approvalPayload(tools: tools, selectedDigests: selectedTools)
        let approvedDigests = Set(tools.filter { $0.status == "approved" }.map { $0.digest })
        if selectable.isEmpty {
            if thenFinish {
                finishReview()
            } else {
                notice = ConnectorNotice(text: L10n.t(.connectorNoSelectableTools), style: .info)
                render()
            }
            return
        }
        if payload.isEmpty && approvedDigests.isEmpty {
            if thenFinish {
                finishReview()
            } else {
                notice = ConnectorNotice(text: L10n.t(.connectorSelectToolFirst), style: .error)
                render()
            }
            return
        }
        busy = true
        notice = nil
        render()
        let client = self.client
        let account = accountId
        let gen = generation
        let id = draft.id
        background({ try client.connectorApprove(id: id, approve: payload, generation: gen, account: account) }, { [weak self] result in
            guard let self = self else { return }
            self.busy = false
            switch result {
            case .success(let lib):
                self.applyCatalogForWizard(lib)
                if let updated = lib.catalog.connections.first(where: { $0.id == id }) {
                    self.draft = updated
                    self.tools = updated.tools
                    self.selectedTools = Set(updated.tools.filter { $0.status == "approved" }.map { $0.digest })
                    let approved = updated.tools.filter { $0.status == "approved" }
                    self.testToolName = approved.first?.name ?? self.testToolName
                }
                self.approvalSaved = true
                if thenFinish {
                    self.notice = nil
                    self.finishReview()
                } else {
                    self.notice = ConnectorNotice(text: L10n.t(.connectorSaveApproveSuccessFmt, payload.count), style: .success)
                    self.render()
                }
            case .failure(let error):
                let code = ConnectorControlError.code(of: error) ?? ""
                if code == "stale_tool" {
                    self.reprobeForReview(message: L10n.t(.connectorErrorStaleTool))
                } else {
                    self.notice = ConnectorNotice(text: ConnectorControlError.localizedMessage(for: error), style: .error)
                    if code == "revision_conflict" {
                        self.refreshAccountCatalog { [weak self] in self?.render() }
                    }
                    self.render()
                }
            }
        })
    }

    private func reprobeForReview(message: String) {
        guard let draft = draft, !busy else { return }
        let id = draft.id
        busy = true
        testBusy = false
        notice = nil
        render()
        let client = self.client
        let account = accountId
        let gen = generation
        let configured = draft.requiresToken ? (KeychainStore.status(service: draft.keychainServiceName, account: id) == .present) : true
        background({
            ConnectorProbeRunner.run(client: client, id: id, account: account, generation: gen, configured: configured)
        }, { [weak self] result in
            guard let self = self else { return }
            self.busy = false
            guard case .success(let outcome) = result else { return }
            if let lib = outcome.catalog { self.applyCatalogForWizard(lib) }
            if let updated = outcome.catalog?.catalog.connections.first(where: { $0.id == id }) {
                self.draft = updated
                self.tools = updated.tools
                self.selectedTools = Set(updated.tools.filter { $0.status == "approved" }.map { $0.digest })
                self.testToolName = updated.tools.first(where: { $0.status == "approved" })?.name
            }
            if let error = outcome.error {
                self.notice = ConnectorNotice(text: ConnectorControlError.localizedMessage(for: error), style: .error)
            } else {
                self.notice = ConnectorNotice(text: message, style: .error)
            }
            self.render()
        })
    }

    @objc private func runReadOnlyTest() {
        guard let draft = draft, !busy, !testBusy else { return }
        let approved = tools.filter { $0.status == "approved" }
        guard let tool = approved.first(where: { $0.name == testToolName }) ?? approved.first else {
            notice = ConnectorNotice(text: L10n.t(.connectorTestNoApproved), style: .error)
            render()
            return
        }
        let arguments: [String: Any]
        switch ConnectorLogic.parseArguments(testArgsText) {
        case .success(let value):
            arguments = value
        case .failure(let error):
            testOutput = ConnectorLogic.argumentErrorMessage(error)
            testOutputError = true
            notice = nil
            render()
            return
        }
        testBusy = true
        testToolName = tool.name
        testOutput = nil
        testOutputError = false
        notice = nil
        render()
        let client = self.client
        let account = accountId
        let id = draft.id
        background({ try client.connectorCall(id: id, tool: tool.name, arguments: arguments, account: account) }, { [weak self] result in
            guard let self = self else { return }
            self.testBusy = false
            switch result {
            case .success(let outcome):
                self.testOutput = outcome.text.isEmpty ? L10n.t(.connectorTestEmptyOutput) : outcome.text
                self.testOutputError = outcome.isError
                if outcome.isError {
                    self.notice = ConnectorNotice(text: L10n.t(.connectorTestOutputError), style: .error)
                }
            case .failure(let error):
                self.testOutput = ConnectorControlError.localizedMessage(for: error)
                self.testOutputError = true
                let code = ConnectorControlError.code(of: error) ?? ""
                if code == "stale_tool" || code == "tool_not_approved" {
                    self.notice = ConnectorNotice(text: ConnectorLogic.errorMessage(code: code), style: .error)
                }
            }
            self.render()
        })
    }

    @objc private func cancelTapped() {
        guard !busy else { return }
        validateWork?.cancel()
        if let draft = draft {
            busy = true
            notice = ConnectorNotice(text: L10n.t(.connectorCleanupBusy), style: .info)
            render()
            cleanupDraft(draft) { [weak self] failed in
                guard let self = self, !self.closed else { return }
                self.closed = true
                self.busy = false
                self.onClose?(ConnectorOverlayOutcome(changed: true, notice: failed ? L10n.t(.connectorCancelCleanupFailed) : nil, isError: failed))
            }
        } else {
            closed = true
            onClose?(ConnectorOverlayOutcome(changed: false, notice: nil, isError: false))
        }
    }

    @objc private func completeTapped() {
        guard !closed else { return }
        validateWork?.cancel()
        closed = true
        onClose?(ConnectorOverlayOutcome(changed: true, notice: L10n.t(.connectorAddedFmt, draft?.name ?? nameText), isError: false))
    }
}


// MARK: - Manage / rotate token

final class ConnectorManageController: NSObject, NSTextFieldDelegate {
    let view = NSStackView()
    var onCatalog: ((AgentLibrary) -> Void)?
    var onClose: ((ConnectorOverlayOutcome) -> Void)?

    private struct ProbeAttempt {
        let catalog: AgentLibrary?
        let error: Error?
    }

    private let client: BrainClient
    private var connection: ConnectorInstance
    private var accountId: String
    private var generation: UInt64
    private var nameText: String
    private var tokenText = ""
    private var busy = false
    private var notice: ConnectorNotice?
    private var nameForm: ThemeFormField?
    private var tokenForm: ThemeFormField?
    private var closed = false

    init(client: BrainClient, connection: ConnectorInstance, accountId: String, generation: UInt64) {
        self.client = client
        self.connection = connection
        self.accountId = accountId
        self.generation = generation
        self.nameText = connection.name
        super.init()
        render()
    }

    private func applyCatalog(_ lib: AgentLibrary) {
        accountId = lib.account_id
        generation = lib.catalog.generation
        if let updated = lib.catalog.connections.first(where: { $0.id == connection.id }) {
            connection = updated
            nameText = updated.name
        }
        onCatalog?(lib)
    }

    private func render() {
        guard !closed else { return }
        view.arrangedSubviews.forEach { view.removeArrangedSubview($0); $0.removeFromSuperview() }
        view.translatesAutoresizingMaskIntoConstraints = false
        view.orientation = .vertical
        view.alignment = .leading
        view.spacing = 12
        nameForm = nil
        tokenForm = nil
        func append(_ item: NSView) {
            item.translatesAutoresizingMaskIntoConstraints = false
            view.addArrangedSubview(item)
            item.widthAnchor.constraint(equalTo: view.widthAnchor).isActive = true
        }
        let title = NSTextField(labelWithString: L10n.t(.connectorManageTitle))
        title.font = .systemFont(ofSize: 18, weight: .semibold)
        title.textColor = Theme.Colors.textPrimary
        title.setAccessibilityLabel(L10n.t(.connectorManageTitle))
        let closeX = NSButton(image: NSImage(systemSymbolName: "xmark", accessibilityDescription: L10n.t(.connectorClose)) ?? NSImage(), target: self, action: #selector(closeTapped))
        closeX.isBordered = false
        closeX.contentTintColor = Theme.Colors.textSecondary
        closeX.toolTip = L10n.t(.connectorClose)
        closeX.setAccessibilityLabel(L10n.t(.connectorClose))
        closeX.identifier = NSUserInterfaceItemIdentifier("connector.manage.closeX")
        closeX.isEnabled = !busy
        closeX.translatesAutoresizingMaskIntoConstraints = false
        closeX.widthAnchor.constraint(equalToConstant: 26).isActive = true
        closeX.heightAnchor.constraint(equalToConstant: 26).isActive = true
        let header = NSStackView(views: [title, connectorSpacer(), closeX])
        header.alignment = .centerY
        header.spacing = 8
        append(header)
        append(summaryCard())
        let immutable = ThemePageStyle.caption(L10n.t(.connectorImmutableHint))
        immutable.maximumNumberOfLines = 2
        append(immutable)
        if let notice = notice { append(connectorNoticeLabel(notice)) }
        append(nameSection())
        if connection.requiresToken {
            append(tokenSection())
        } else {
            let noToken = ThemePageStyle.caption(L10n.t(.connectorLocalNoToken))
            noToken.maximumNumberOfLines = 2
            append(noToken)
        }
        let close = connectorSecondaryButton(L10n.t(.connectorClose), target: self, action: #selector(closeTapped), identifier: "connector.manage.close")
        close.isEnabled = !busy
        let test = connectorPrimaryButton(L10n.t(.agentCheck), target: self, action: #selector(testTapped), identifier: "connector.manage.test")
        test.isEnabled = !busy
        let footer = NSStackView(views: [connectorSpacer(), close, test])
        footer.alignment = .centerY
        footer.spacing = 8
        append(footer)
    }

    private func summaryCard() -> NSView {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        let icon = agentIcon(connection.kindValue.symbol, color: connection.kindValue.color, size: 36)
        let name = NSTextField(labelWithString: connection.name)
        name.font = .systemFont(ofSize: 14, weight: .semibold)
        name.textColor = Theme.Colors.textPrimary
        name.lineBreakMode = .byTruncatingTail
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let badge = connectorTag(connection.kindValue.badge, color: connection.kindValue.color)
        let status = ThemeStatusTag(status: connection.statusValue.theme, customText: connection.statusValue.title)
        let titleRow = NSStackView(views: [name, badge, status, connectorSpacer()])
        titleRow.alignment = .centerY
        titleRow.spacing = 6
        let endpoint = NSTextField(labelWithString: connection.endpoint)
        endpoint.font = .systemFont(ofSize: 12)
        endpoint.textColor = Theme.Colors.textSecondary
        endpoint.lineBreakMode = .byTruncatingMiddle
        endpoint.toolTip = connection.endpoint
        endpoint.isSelectable = true
        endpoint.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let account = NSTextField(labelWithString: L10n.t(.connectorKeychainAccountFmt, connection.keychainServiceName, connection.id))
        account.font = .systemFont(ofSize: 12)
        account.textColor = Theme.Colors.textSecondary
        account.isSelectable = true
        account.lineBreakMode = .byTruncatingMiddle
        account.toolTip = connection.id
        account.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let info = NSStackView(views: [titleRow, endpoint, account])
        info.orientation = .vertical
        info.alignment = .leading
        info.spacing = 4
        info.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        info.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let detail = connection.statusDetail
        if !detail.isEmpty {
            let detailLabel = NSTextField(wrappingLabelWithString: detail)
            detailLabel.font = .systemFont(ofSize: 12)
            detailLabel.textColor = connection.statusValue == .failed ? .systemRed : (connection.statusValue == .needsAuthorization ? .systemOrange : Theme.Colors.textSecondary)
            detailLabel.maximumNumberOfLines = 2
            detailLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            info.addArrangedSubview(detailLabel)
            detailLabel.widthAnchor.constraint(equalTo: info.widthAnchor).isActive = true
        }
        let row = NSStackView(views: [icon, info])
        row.alignment = .centerY
        row.spacing = 10
        box.setContent(row, inset: 12)
        return box
    }

    private func nameSection() -> NSView {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        let form = ThemeFormField(label: L10n.t(.connectorNameLabel), placeholder: L10n.t(.connectorNamePlaceholder), helper: L10n.t(.connectorNameHint))
        let field = form.input.textField
        field.identifier = NSUserInterfaceItemIdentifier("connector.manage.name")
        field.setAccessibilityLabel(L10n.t(.connectorNameLabel))
        field.stringValue = nameText
        field.delegate = self
        field.target = self
        field.action = #selector(saveName)
        field.isEnabled = !busy
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        form.input.heightAnchor.constraint(equalToConstant: 34).isActive = true
        nameForm = form
        let save = connectorSecondaryButton(L10n.t(.connectorSaveName), target: self, action: #selector(saveName), identifier: "connector.manage.saveName")
        save.isEnabled = !busy
        let row = NSStackView(views: [connectorSpacer(), save])
        row.alignment = .centerY
        let stack = NSStackView(views: [form, row])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        form.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        box.setContent(stack, inset: 13)
        return box
    }

    private func tokenSection() -> NSView {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        let tokenStatus = KeychainStore.status(service: connection.keychainServiceName, account: connection.id)
        let statusLabel = NSTextField(labelWithString: L10n.t(.connectorKeychainStatusFmt, ConnectorLogic.keychainStatusTitle(tokenStatus)))
        statusLabel.font = .systemFont(ofSize: 12)
        statusLabel.textColor = Theme.Colors.textSecondary
        statusLabel.identifier = NSUserInterfaceItemIdentifier("connector.manage.keychainStatus")
        stack.addArrangedSubview(statusLabel)
        let helper = L10n.t(.connectorKeychainHintFmt, connection.keychainServiceName, connection.id)
        let form = ThemeFormField(label: L10n.t(.connectorTokenLabel), placeholder: L10n.t(.connectorTokenPlaceholder), helper: helper, field: NSSecureTextField())
        let field = form.input.textField
        field.identifier = NSUserInterfaceItemIdentifier("connector.manage.token")
        field.setAccessibilityLabel(L10n.t(.connectorTokenLabel))
        field.stringValue = tokenText
        field.delegate = self
        field.target = self
        field.action = #selector(saveTokenAndTest)
        field.isEnabled = !busy
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        form.input.heightAnchor.constraint(equalToConstant: 34).isActive = true
        tokenForm = form
        stack.addArrangedSubview(form)
        let saveToken = connectorPrimaryButton(L10n.t(.connectorSaveAndTest), target: self, action: #selector(saveTokenAndTest), identifier: "connector.manage.saveToken")
        saveToken.isEnabled = !busy
        let deleteToken = connectorSecondaryButton(L10n.t(.connectorTokenDelete), target: self, action: #selector(deleteTokenTapped), identifier: "connector.manage.deleteToken")
        deleteToken.isEnabled = !busy && tokenStatus == .present
        let openKeychain = connectorSecondaryButton(L10n.t(.connectorOpenKeychain), target: self, action: #selector(openKeychainTapped), identifier: "connector.manage.openKeychain")
        openKeychain.isEnabled = !busy
        let row = NSStackView(views: [saveToken, deleteToken, openKeychain, connectorSpacer()])
        row.alignment = .centerY
        row.spacing = 8
        stack.addArrangedSubview(row)
        let manual = ThemePageStyle.caption(L10n.t(.connectorKeychainManualHintFmt, connection.keychainServiceName, connection.id))
        manual.maximumNumberOfLines = 3
        stack.addArrangedSubview(manual)
        for sub in stack.arrangedSubviews {
            sub.translatesAutoresizingMaskIntoConstraints = false
            sub.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        }
        box.setContent(stack, inset: 13)
        return box
    }

    // MARK: Actions

    func controlTextDidChange(_ obj: Notification) {
        guard let field = obj.object as? NSTextField, let id = field.identifier?.rawValue else { return }
        switch id {
        case "connector.manage.name":
            nameText = field.stringValue
            nameForm?.setNormal(helper: L10n.t(.connectorNameHint))
        case "connector.manage.token":
            tokenText = field.stringValue
        default:
            break
        }
    }

    @objc private func saveName() {
        guard !busy else { return }
        let value = ConnectorLogic.trimmed(nameText)
        let errors = ConnectorLogic.validate(kind: connection.kindValue, name: value, endpoint: connection.endpoint, merchant: connection.merchant ?? "")
        if let nameError = errors.first(where: { $0.field == "name" }) {
            nameForm?.setError(ConnectorLogic.fieldMessage(field: nameError.field, code: nameError.code, kind: connection.kindValue))
            return
        }
        busy = true
        notice = nil
        render()
        let client = self.client
        let account = accountId
        let gen = generation
        let id = connection.id
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.connectorUpdate(id: id, name: value, generation: gen, account: account) }
            DispatchQueue.main.async {
                guard let self = self, !self.closed else { return }
                self.busy = false
                switch result {
                case .success(let lib):
                    self.applyCatalog(lib)
                    self.notice = ConnectorNotice(text: L10n.t(.connectorNameSaved), style: .success)
                    self.render()
                case .failure(let error):
                    let code = ConnectorControlError.code(of: error) ?? ""
                    if code == "revision_conflict" {
                        self.notice = ConnectorNotice(text: L10n.t(.connectorErrorRevisionConflict), style: .error)
                        self.refreshCatalog { [weak self] in self?.render() }
                    } else {
                        self.notice = ConnectorNotice(text: ConnectorControlError.localizedMessage(for: error), style: .error)
                    }
                    self.render()
                }
            }
        }
    }

    private func refreshCatalog(then: (() -> Void)? = nil) {
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.agent(["op": "list"], as: AgentLibrary.self) }
            DispatchQueue.main.async {
                guard let self = self, !self.closed else { return }
                if case .success(let lib) = result { self.applyCatalog(lib) }
                then?()
            }
        }
    }

    @objc private func saveTokenAndTest() {
        guard !busy else { return }
        if connection.requiresToken {
            let token = ConnectorLogic.trimmed(tokenText)
            guard !token.isEmpty else {
                notice = ConnectorNotice(text: L10n.t(.connectorTokenEmpty), style: .error)
                render()
                return
            }
            if let error = KeychainStore.saveToken(service: connection.keychainServiceName, account: connection.id, token: token) {
                notice = ConnectorNotice(text: L10n.t(.connectorTokenKeychainErrorFmt, error.message), style: .error)
                render()
                return
            }
            tokenText = ""
        }
        probe(successMessage: L10n.t(.connectorTokenSavedTestOk), errorPrefix: connection.requiresToken ? L10n.t(.connectorTokenSavedProbeFailed) : nil)
    }

    @objc private func testTapped() {
        probe(successMessage: L10n.t(.connectorTestingSuccess), errorPrefix: nil)
    }

    private func probe(successMessage: String, errorPrefix: String?) {
        guard !busy else { return }
        busy = true
        notice = ConnectorNotice(text: L10n.t(.connectorProbing), style: .info)
        render()
        let client = self.client
        let account = accountId
        let id = connection.id
        let service = connection.keychainServiceName
        let configured = connection.requiresToken ? (KeychainStore.status(service: service, account: id) == .present) : true
        let gen = generation
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let attempt = ConnectorProbeRunner.run(client: client, id: id, account: account, generation: gen, configured: configured)
            DispatchQueue.main.async {
                guard let self = self, !self.closed else { return }
                self.busy = false
                if let lib = attempt.catalog { self.applyCatalog(lib) }
                if let error = attempt.error {
                    let message = ConnectorControlError.localizedMessage(for: error)
                    let text = errorPrefix.map { $0 + " · " + message } ?? message
                    self.notice = ConnectorNotice(text: text, style: .error)
                } else {
                    self.notice = ConnectorNotice(text: successMessage, style: .success)
                }
                self.render()
            }
        }
    }

    @objc private func deleteTokenTapped() {
        guard !busy else { return }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = L10n.t(.connectorTokenDeleteConfirmTitle)
        alert.informativeText = L10n.t(.connectorTokenDeleteConfirmBody)
        let confirm = alert.addButton(withTitle: L10n.t(.connectorTokenDelete))
        confirm.hasDestructiveAction = true
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        if let error = KeychainStore.deleteToken(service: connection.keychainServiceName, account: connection.id) {
            notice = ConnectorNotice(text: L10n.t(.connectorTokenKeychainErrorFmt, error.message), style: .error)
            render()
            return
        }
        tokenText = ""
        busy = true
        notice = ConnectorNotice(text: L10n.t(.connectorTokenDeleted), style: .success)
        render()
        let client = self.client
        let account = accountId
        let id = connection.id
        let gen = generation
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var lib: AgentLibrary? = try? client.connectorSetCredentialStatus(id: id, configured: false, account: account, generation: gen)
            if lib == nil, let fresh = try? client.agent(["op": "list"], as: AgentLibrary.self) {
                lib = (try? client.connectorSetCredentialStatus(id: id, configured: false, account: fresh.account_id, generation: fresh.catalog.generation)) ?? fresh
            }
            DispatchQueue.main.async {
                guard let self = self, !self.closed else { return }
                self.busy = false
                if let lib = lib { self.applyCatalog(lib) }
                self.notice = ConnectorNotice(text: L10n.t(.connectorTokenDeleted), style: .success)
                self.render()
            }
        }
    }

    @objc private func openKeychainTapped() {
        ConnectorKeychainAccess.open()
    }

    @objc private func closeTapped() {
        guard !busy else { return }
        closed = true
        onClose?(ConnectorOverlayOutcome(changed: true, notice: nil, isError: false))
    }
}
