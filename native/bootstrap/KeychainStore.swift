import Foundation
import Security

// Generic-password storage for connector tokens.
//
// Items live in the login Keychain under service "Wbot.ReadOnly" (built-in
// read-only gateway) or "Wbot.MCP" (remote MCP), with the connector instance
// id as the account. The Rust core reads the same item through
// /usr/bin/security; tokens never go through the control channel, logs,
// UserDefaults or the model.

enum KeychainTokenStatus: Equatable {
    case present
    case missing
    case unavailable
}

enum KeychainStoreError: Error, Equatable {
    case emptyToken
    case osStatus(OSStatus)

    var message: String {
        switch self {
        case .emptyToken:
            return "empty token"
        case .osStatus(let status):
            if let message = SecCopyErrorMessageString(status, nil) as String? {
                return message
            }
            return "OSStatus \(status)"
        }
    }
}

enum KeychainStore {
    static let readOnlyService = "Wbot.ReadOnly"
    static let mcpService = "Wbot.MCP"

    static func service(for kind: ConnectorKind) -> String {
        kind == .mcp ? mcpService : readOnlyService
    }

    private static func baseQuery(service: String, account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    /// Adds or replaces the generic password for service/account. The token is
    /// trimmed of surrounding whitespace; an empty token is rejected.
    @discardableResult
    static func saveToken(service: String, account: String, token: String) -> KeychainStoreError? {
        guard !service.isEmpty, !account.isEmpty else { return .osStatus(errSecParam) }
        let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .emptyToken }
        let data = Data(trimmed.utf8)
        let query = baseQuery(service: service, account: account)
        let attributes: [String: Any] = [kSecValueData as String: data]
        var status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound {
            var item = query
            item[kSecValueData as String] = data
            item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
            item[kSecAttrLabel as String] = "Wbot connector token"
            item[kSecAttrDescription as String] = "Read-only connector access token"
            status = SecItemAdd(item as CFDictionary, nil)
        }
        return status == errSecSuccess ? nil : .osStatus(status)
    }

    /// Removes the generic password. A missing item counts as success.
    @discardableResult
    static func deleteToken(service: String, account: String) -> KeychainStoreError? {
        let status = SecItemDelete(baseQuery(service: service, account: account) as CFDictionary)
        return (status == errSecSuccess || status == errSecItemNotFound) ? nil : .osStatus(status)
    }

    /// Presence check that never reads the secret bytes.
    static func status(service: String, account: String) -> KeychainTokenStatus {
        var query = baseQuery(service: service, account: account)
        query[kSecReturnAttributes as String] = kCFBooleanTrue
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecSuccess { return .present }
        if status == errSecItemNotFound { return .missing }
        return .unavailable
    }

    static func hasToken(service: String, account: String) -> Bool {
        status(service: service, account: account) == .present
    }
}
