// BrainPage.swift: Persona, knowledge, prompt templates, bindings, and version activation management.
import Foundation
import AppKit

// MARK: - Brain Data Models

public struct BrainContextBudget: Codable, Equatable {
    public var maxInputBytes: UInt64
    public var knowledgeBytes: UInt64
    public var historyBytes: UInt64
    public var overflow: String

    enum CodingKeys: String, CodingKey {
        case maxInputBytes = "max_input_bytes"
        case knowledgeBytes = "knowledge_bytes"
        case historyBytes = "history_bytes"
        case overflow
    }

    public init(maxInputBytes: UInt64 = 49152, knowledgeBytes: UInt64 = 16384, historyBytes: UInt64 = 16384, overflow: String = "truncate_tail") {
        self.maxInputBytes = maxInputBytes
        self.knowledgeBytes = knowledgeBytes
        self.historyBytes = historyBytes
        self.overflow = overflow
    }
}

struct DynamicCodingKey: CodingKey {
    var stringValue: String
    var intValue: Int?
    init(stringValue: String) { self.stringValue = stringValue; self.intValue = nil }
    init?(intValue: Int) { self.stringValue = "\(intValue)"; self.intValue = intValue }
}

public struct BrainTemplates: Codable, Equatable {
    public static let allowedReasons = [
        "unsupported_type",
        "too_large",
        "download_failed",
        "snapshot_changed",
        "extract_failed",
        "empty",
        "transcribe_failed",
        "unknown"
    ]

    public var greeting: String?
    public var insufficientInformation: String?
    public var unreadable: [String: String]
    public var unreadableMissingLabels: String?
    public var unreadableManyItems: String?

    public var allReasonsCoverage: [String: String?] {
        var map: [String: String?] = [:]
        for reason in BrainTemplates.allowedReasons {
            map[reason] = unreadable[reason]
        }
        return map
    }

    enum CodingKeys: String, CodingKey {
        case greeting
        case insufficientInformation = "insufficient_information"
        case unreadable
        case unreadableMissingLabels = "unreadable_missing_labels"
        case unreadableManyItems = "unreadable_many_items"
    }

    public init(
        greeting: String? = nil,
        insufficientInformation: String? = nil,
        unreadable: [String: String] = [:],
        unreadableMissingLabels: String? = nil,
        unreadableManyItems: String? = nil
    ) {
        self.greeting = greeting
        self.insufficientInformation = insufficientInformation
        self.unreadable = unreadable
        self.unreadableMissingLabels = unreadableMissingLabels
        self.unreadableManyItems = unreadableManyItems
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.greeting = try container.decodeIfPresent(String.self, forKey: .greeting)
        self.insufficientInformation = try container.decodeIfPresent(String.self, forKey: .insufficientInformation)
        self.unreadableMissingLabels = try container.decodeIfPresent(String.self, forKey: .unreadableMissingLabels)
        self.unreadableManyItems = try container.decodeIfPresent(String.self, forKey: .unreadableManyItems)

        var map: [String: String] = [:]
        if let rawUnreadable = try? container.decode([String: String?].self, forKey: .unreadable) {
            for (k, v) in rawUnreadable {
                if let str = v {
                    map[k] = str
                }
            }
        }
        self.unreadable = map
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        if let g = greeting { try container.encode(g, forKey: .greeting) } else { try container.encodeNil(forKey: .greeting) }
        if let inf = insufficientInformation { try container.encode(inf, forKey: .insufficientInformation) } else { try container.encodeNil(forKey: .insufficientInformation) }
        if let m = unreadableMissingLabels { try container.encode(m, forKey: .unreadableMissingLabels) } else { try container.encodeNil(forKey: .unreadableMissingLabels) }
        if let mi = unreadableManyItems { try container.encode(mi, forKey: .unreadableManyItems) } else { try container.encodeNil(forKey: .unreadableManyItems) }

        var unreadableContainer = container.nestedContainer(keyedBy: DynamicCodingKey.self, forKey: .unreadable)
        for reason in BrainTemplates.allowedReasons {
            let key = DynamicCodingKey(stringValue: reason)
            if let val = unreadable[reason] {
                try unreadableContainer.encode(val, forKey: key)
            } else {
                try unreadableContainer.encodeNil(forKey: key)
            }
        }
    }
}

public struct BrainKnowledgeRef: Codable, Equatable {
    public var knowledgeId: String
    public var revisionId: String
    public var contentSha256: String

    enum CodingKeys: String, CodingKey {
        case knowledgeId = "knowledge_id"
        case revisionId = "revision_id"
        case contentSha256 = "content_sha256"
    }

    public init(knowledgeId: String, revisionId: String, contentSha256: String) {
        self.knowledgeId = knowledgeId
        self.revisionId = revisionId
        self.contentSha256 = contentSha256
    }
}

public struct BrainRoleRef: Codable, Equatable {
    public var roleId: String
    public var revisionId: String

    enum CodingKeys: String, CodingKey {
        case roleId = "role_id"
        case revisionId = "revision_id"
    }

    public init(roleId: String, revisionId: String) {
        self.roleId = roleId
        self.revisionId = revisionId
    }
}

/// Editable starter content is shipped as a resource, then saved through the normal role editor.
public struct BrainDefaultRoleTemplate: Decodable {
    public var name: String
    public var persona: String
    public var goals: [String]
    public var tone: String
    public var businessRules: [String]
    public var templates: BrainTemplates

    public static func load(from url: URL) throws -> BrainDefaultRoleTemplate {
        try JSONDecoder().decode(BrainDefaultRoleTemplate.self, from: Data(contentsOf: url))
    }

    public func makeRole() -> BrainRoleRevision {
        let docs = AgentDocuments(persona: persona, tone: tone, goals: goals, businessRules: businessRules)
        return BrainRoleRevision(roleId: "role_\(UUID().uuidString.prefix(8))", revisionId: "rev_1",
                                 name: name, persona: docs.persona, goals: [], tone: "",
                                 businessRules: [], templates: templates)
    }
}

public struct BrainRoleRevision: Codable, Equatable {
    public var schemaVersion: UInt32
    public var ownerAccountId: String
    public var roleId: String
    public var revisionId: String
    public var parentRevisionId: String?
    public var createdAt: UInt64
    public var origin: String
    public var name: String
    public var persona: String
    public var goals: [String]
    public var tone: String
    public var businessRules: [String]
    public var modelRef: String
    public var knowledgeRefs: [BrainKnowledgeRef]
    public var templates: BrainTemplates
    public var contextBudget: BrainContextBudget
    public var contentSha256: String

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case ownerAccountId = "owner_account_id"
        case roleId = "role_id"
        case revisionId = "revision_id"
        case parentRevisionId = "parent_revision_id"
        case createdAt = "created_at"
        case origin
        case name
        case persona
        case goals
        case tone
        case businessRules = "business_rules"
        case modelRef = "model_ref"
        case knowledgeRefs = "knowledge_refs"
        case templates
        case contextBudget = "context_budget"
        case contentSha256 = "content_sha256"
    }

    public init(
        schemaVersion: UInt32 = 1,
        ownerAccountId: String = "",
        roleId: String = "",
        revisionId: String = "",
        parentRevisionId: String? = nil,
        createdAt: UInt64 = UInt64(Date().timeIntervalSince1970),
        origin: String = "user",
        name: String = "",
        persona: String = "",
        goals: [String] = [],
        tone: String = "",
        businessRules: [String] = [],
        modelRef: String = "config.model_config",
        knowledgeRefs: [BrainKnowledgeRef] = [],
        templates: BrainTemplates = BrainTemplates(),
        contextBudget: BrainContextBudget = BrainContextBudget(),
        contentSha256: String = ""
    ) {
        self.schemaVersion = schemaVersion
        self.ownerAccountId = ownerAccountId
        self.roleId = roleId
        self.revisionId = revisionId
        self.parentRevisionId = parentRevisionId
        self.createdAt = createdAt
        self.origin = origin
        self.name = name
        self.persona = persona
        self.goals = goals
        self.tone = tone
        self.businessRules = businessRules
        self.modelRef = modelRef
        self.knowledgeRefs = knowledgeRefs
        self.templates = templates
        self.contextBudget = contextBudget
        self.contentSha256 = contentSha256
    }

    public mutating func addKnowledgeRef(from knowledge: BrainKnowledgeRevision) {
        if !knowledgeRefs.contains(where: { $0.knowledgeId == knowledge.knowledgeId }) {
            knowledgeRefs.append(BrainKnowledgeRef(
                knowledgeId: knowledge.knowledgeId,
                revisionId: knowledge.revisionId,
                contentSha256: knowledge.contentSha256
            ))
        }
    }

    public mutating func removeKnowledgeRef(knowledgeId: String) {
        knowledgeRefs.removeAll(where: { $0.knowledgeId == knowledgeId })
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(schemaVersion, forKey: .schemaVersion)
        try container.encode(ownerAccountId, forKey: .ownerAccountId)
        try container.encode(roleId, forKey: .roleId)
        try container.encode(revisionId, forKey: .revisionId)
        if let pid = parentRevisionId {
            try container.encode(pid, forKey: .parentRevisionId)
        } else {
            try container.encodeNil(forKey: .parentRevisionId)
        }
        try container.encode(createdAt, forKey: .createdAt)
        try container.encode(origin, forKey: .origin)
        try container.encode(name, forKey: .name)
        try container.encode(persona, forKey: .persona)
        try container.encode(goals, forKey: .goals)
        try container.encode(tone, forKey: .tone)
        try container.encode(businessRules, forKey: .businessRules)
        try container.encode(modelRef, forKey: .modelRef)
        try container.encode(knowledgeRefs, forKey: .knowledgeRefs)
        try container.encode(templates, forKey: .templates)
        try container.encode(contextBudget, forKey: .contextBudget)
        try container.encode(contentSha256, forKey: .contentSha256)
    }
}

public struct BrainKnowledgeRevision: Codable, Equatable {
    public var schemaVersion: UInt32
    public var ownerAccountId: String
    public var knowledgeId: String
    public var revisionId: String
    public var parentRevisionId: String?
    public var createdAt: UInt64
    public var title: String
    public var text: String
    public var contentSha256: String
    public var sourceLabel: String

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case ownerAccountId = "owner_account_id"
        case knowledgeId = "knowledge_id"
        case revisionId = "revision_id"
        case parentRevisionId = "parent_revision_id"
        case createdAt = "created_at"
        case title
        case text
        case contentSha256 = "content_sha256"
        case sourceLabel = "source_label"
    }

    public init(
        schemaVersion: UInt32 = 1,
        ownerAccountId: String = "",
        knowledgeId: String = "",
        revisionId: String = "",
        parentRevisionId: String? = nil,
        createdAt: UInt64 = UInt64(Date().timeIntervalSince1970),
        title: String = "",
        text: String = "",
        sourceLabel: String = "",
        contentSha256: String = ""
    ) {
        self.schemaVersion = schemaVersion
        self.ownerAccountId = ownerAccountId
        self.knowledgeId = knowledgeId
        self.revisionId = revisionId
        self.parentRevisionId = parentRevisionId
        self.createdAt = createdAt
        self.title = title
        self.text = text
        self.sourceLabel = sourceLabel
        self.contentSha256 = contentSha256
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(schemaVersion, forKey: .schemaVersion)
        try container.encode(ownerAccountId, forKey: .ownerAccountId)
        try container.encode(knowledgeId, forKey: .knowledgeId)
        try container.encode(revisionId, forKey: .revisionId)
        if let pid = parentRevisionId {
            try container.encode(pid, forKey: .parentRevisionId)
        } else {
            try container.encodeNil(forKey: .parentRevisionId)
        }
        try container.encode(createdAt, forKey: .createdAt)
        try container.encode(title, forKey: .title)
        try container.encode(text, forKey: .text)
        try container.encode(contentSha256, forKey: .contentSha256)
        try container.encode(sourceLabel, forKey: .sourceLabel)
    }
}

public struct BrainRoleEntry: Codable, Equatable {
    public var roleId: String
    public var draftRevisionId: String
    public var activeRevisionId: String?
    public var name: String
    public var archived: Bool
    public var activeBindingCount: Int

    enum CodingKeys: String, CodingKey {
        case roleId = "role_id"
        case draftRevisionId = "draft_revision_id"
        case activeRevisionId = "active_revision_id"
        case name
        case archived
        case activeBindingCount = "active_binding_count"
    }

    public init(
        roleId: String,
        draftRevisionId: String,
        activeRevisionId: String? = nil,
        name: String = "",
        archived: Bool = false,
        activeBindingCount: Int = 0
    ) {
        self.roleId = roleId
        self.draftRevisionId = draftRevisionId
        self.activeRevisionId = activeRevisionId
        self.name = name.isEmpty ? roleId : name
        self.archived = archived
        self.activeBindingCount = activeBindingCount
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.roleId = try container.decode(String.self, forKey: .roleId)
        self.draftRevisionId = try container.decode(String.self, forKey: .draftRevisionId)
        self.activeRevisionId = try container.decodeIfPresent(String.self, forKey: .activeRevisionId)
        let decodedName = try container.decodeIfPresent(String.self, forKey: .name)
        self.name = (decodedName != nil && !decodedName!.isEmpty) ? decodedName! : roleId
        self.archived = (try? container.decodeIfPresent(Bool.self, forKey: .archived)) ?? false
        self.activeBindingCount = (try? container.decodeIfPresent(Int.self, forKey: .activeBindingCount)) ?? 0
    }

    public var hasDraftChanges: Bool {
        return activeRevisionId == nil || activeRevisionId != draftRevisionId
    }
}

public struct BrainOverride: Codable, Equatable {
    public var contactId: String
    public var chatKind: String
    public var roleId: String
    public var revisionId: String

    enum CodingKeys: String, CodingKey {
        case contactId = "contact_id"
        case chatKind = "chat_kind"
        case roleId = "role_id"
        case revisionId = "revision_id"
    }

    public init(contactId: String, chatKind: String, roleId: String, revisionId: String) {
        self.contactId = contactId
        self.chatKind = chatKind
        self.roleId = roleId
        self.revisionId = revisionId
    }
}

public struct BrainBindingSet: Codable, Equatable {
    public var defaultRef: BrainRoleRef?
    public var overrides: [BrainOverride]

    enum CodingKeys: String, CodingKey {
        case defaultRef = "default"
        case overrides
    }

    public init(defaultRef: BrainRoleRef? = nil, overrides: [BrainOverride] = []) {
        self.defaultRef = defaultRef
        self.overrides = overrides
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        if let d = defaultRef {
            try container.encode(d, forKey: .defaultRef)
        } else {
            try container.encodeNil(forKey: .defaultRef)
        }
        try container.encode(overrides, forKey: .overrides)
    }
}

public struct BrainAllowlistContact: Codable, Equatable {
    public var contactId: String
    public var displayName: String
    public var chatKind: String

    enum CodingKeys: String, CodingKey {
        case contactId = "contact_id"
        case displayName = "display_name"
        case chatKind = "chat_kind"
    }

    public init(contactId: String, displayName: String, chatKind: String = "private") {
        self.contactId = contactId
        self.displayName = displayName
        self.chatKind = chatKind
    }
}

public enum BrainBindingError: Error, Equatable {
    case notInAllowlist
    case duplicateContact
    case overrideNotFound
    case invalidRole
}

public struct BrainModelSummary: Codable, Equatable {
    public var mode: String
    public var timeoutSeconds: Int?

    enum CodingKeys: String, CodingKey {
        case mode
        case timeoutSeconds = "timeout_seconds"
    }
}

public struct BrainListPayload: Codable, Equatable {
    public var accountId: String?
    public var generation: UInt64
    public var executionMode: String
    public var roles: [BrainRoleEntry]
    public var active: BrainBindingSet?
    public var draft: BrainBindingSet?
    public var modelSummary: BrainModelSummary?
    public var allowlistContacts: [BrainAllowlistContact]
    public var allowlistContactsStatus: String
    public var allowlistContactsError: String?

    enum CodingKeys: String, CodingKey {
        case accountId = "account_id"
        case generation
        case executionMode = "execution_mode"
        case roles
        case active
        case draft
        case modelSummary = "model_summary"
        case allowlistContacts = "allowlist_contacts"
        case allowlistContactsStatus = "allowlist_contacts_status"
        case allowlistContactsError = "allowlist_contacts_error"
    }

    public init(
        generation: UInt64,
        executionMode: String,
        roles: [BrainRoleEntry],
        active: BrainBindingSet? = nil,
        draft: BrainBindingSet? = nil,
        modelSummary: BrainModelSummary? = nil,
        allowlistContacts: [BrainAllowlistContact] = [],
        allowlistContactsStatus: String = "ready",
        allowlistContactsError: String? = nil,
        accountId: String? = nil
    ) {
        self.accountId = accountId
        self.generation = generation
        self.executionMode = executionMode
        self.roles = roles
        self.active = active
        self.draft = draft
        self.modelSummary = modelSummary
        self.allowlistContacts = allowlistContacts
        self.allowlistContactsStatus = allowlistContactsStatus
        self.allowlistContactsError = allowlistContactsError
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.accountId = try container.decodeIfPresent(String.self, forKey: .accountId)
        self.generation = try container.decode(UInt64.self, forKey: .generation)
        self.executionMode = try container.decode(String.self, forKey: .executionMode)
        self.roles = try container.decode([BrainRoleEntry].self, forKey: .roles)
        self.active = try container.decodeIfPresent(BrainBindingSet.self, forKey: .active)
        self.draft = try container.decodeIfPresent(BrainBindingSet.self, forKey: .draft)
        self.modelSummary = try container.decodeIfPresent(BrainModelSummary.self, forKey: .modelSummary)
        self.allowlistContacts = (try? container.decodeIfPresent([BrainAllowlistContact].self, forKey: .allowlistContacts)) ?? []
        // 兼容旧服务端响应缺失字段的情况：缺省按 unavailable 处理
        self.allowlistContactsStatus = (try? container.decodeIfPresent(String.self, forKey: .allowlistContactsStatus)) ?? "unavailable"
        self.allowlistContactsError = try container.decodeIfPresent(String.self, forKey: .allowlistContactsError)
    }
}

// MARK: - Brain History Models（issue-2 历史版本，字段对齐后端 brain-history）
// 新增文案暂用中文硬编码，后续统一迁入 L10n。

/// 代次记录。字段取自后端 `brain-history` 的 `generations`：
/// generation/at/operation/role_id/revision_id/is_activation/active/draft。
/// `draft` 只有当前代次快照才有值；为空表示后端没有该代次的完整草稿，
/// 界面必须如实标注「未保存完整草稿」，不得补全或编造。
public struct BrainHistoryGeneration: Codable, Equatable {
    public let generation: UInt64
    public let at: UInt64?
    public let operation: String?
    public let roleId: String?
    public let revisionId: String?
    public let isActivation: Bool?
    public let active: BrainBindingSet?
    public let draft: BrainBindingSet?

    enum CodingKeys: String, CodingKey {
        case generation
        case at
        case operation
        case roleId = "role_id"
        case revisionId = "revision_id"
        case isActivation = "is_activation"
        case active
        case draft
    }

    public init(
        generation: UInt64,
        at: UInt64? = nil,
        operation: String? = nil,
        roleId: String? = nil,
        revisionId: String? = nil,
        isActivation: Bool? = nil,
        active: BrainBindingSet? = nil,
        draft: BrainBindingSet? = nil
    ) {
        self.generation = generation
        self.at = at
        self.operation = operation
        self.roleId = roleId
        self.revisionId = revisionId
        self.isActivation = isActivation
        self.active = active
        self.draft = draft
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.generation = try container.decode(UInt64.self, forKey: .generation)
        self.at = try container.decodeIfPresent(UInt64.self, forKey: .at)
        self.operation = try container.decodeIfPresent(String.self, forKey: .operation)
        self.roleId = try container.decodeIfPresent(String.self, forKey: .roleId)
        self.revisionId = try container.decodeIfPresent(String.self, forKey: .revisionId)
        self.isActivation = try container.decodeIfPresent(Bool.self, forKey: .isActivation)
        // 绑定快照结构异常时按「未记录」处理，避免整份历史读取失败。
        self.active = try? container.decodeIfPresent(BrainBindingSet.self, forKey: .active)
        self.draft = try? container.decodeIfPresent(BrainBindingSet.self, forKey: .draft)
    }

    /// 后端是否为该代次保留了完整草稿快照。
    public var hasCompleteDraft: Bool {
        return draft != nil
    }

    public var runDefaultRoleId: String? {
        return active?.defaultRef?.roleId ?? draft?.defaultRef?.roleId
    }

    public var runDefaultRevisionId: String? {
        return active?.defaultRef?.revisionId ?? draft?.defaultRef?.revisionId
    }

    public var overrideCount: Int {
        return active?.overrides.count ?? draft?.overrides.count ?? 0
    }
}

/// 版本记录。字段取自后端 `brain-history` 的 `versions`：
/// role_id/revision_id/created_at/is_active/is_draft/content。
/// `content` 是后端保存的完整角色修订；解析失败只置空，绝不补造字段。
/// 历史版本内容：所有字段可选。旧代次只保存了部分字段（persona/goals/rules 可能为 null），
/// 对比时必须能区分「字段缺失」和「空值」，所以单独用一个宽容类型来解码。
public struct BrainHistoryVersionContent: Codable, Equatable {
    public let name: String?
    public let persona: String?
    public let tone: String?
    public let goals: [String]?
    public let rules: [String]?
    public let knowledgeRefs: [BrainKnowledgeRef]?
    public let templates: BrainTemplates?
    public let budget: BrainContextBudget?

    enum CodingKeys: String, CodingKey {
        case name, persona, tone, goals, rules
        case businessRules = "business_rules"
        case knowledgeRefs = "knowledge_refs"
        case templates
        case budget
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decodeIfPresent(String.self, forKey: .name)
        persona = try c.decodeIfPresent(String.self, forKey: .persona)
        tone = try c.decodeIfPresent(String.self, forKey: .tone)
        goals = try c.decodeIfPresent([String].self, forKey: .goals)
        if c.contains(.rules) {
            rules = try c.decodeIfPresent([String].self, forKey: .rules)
        } else {
            rules = try c.decodeIfPresent([String].self, forKey: .businessRules)
        }
        knowledgeRefs = try c.decodeIfPresent([BrainKnowledgeRef].self, forKey: .knowledgeRefs)
        templates = try c.decodeIfPresent(BrainTemplates.self, forKey: .templates)
        budget = try c.decodeIfPresent(BrainContextBudget.self, forKey: .budget)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encodeIfPresent(name, forKey: .name)
        try c.encodeIfPresent(persona, forKey: .persona)
        try c.encodeIfPresent(tone, forKey: .tone)
        try c.encodeIfPresent(goals, forKey: .goals)
        try c.encodeIfPresent(rules, forKey: .businessRules)
        try c.encodeIfPresent(knowledgeRefs, forKey: .knowledgeRefs)
        try c.encodeIfPresent(templates, forKey: .templates)
        try c.encodeIfPresent(budget, forKey: .budget)
    }
}

public struct BrainHistoryVersion: Codable, Equatable {
    public let roleId: String?
    public let revisionId: String
    public let createdAt: UInt64?
    public let isActive: Bool?
    public let isDraft: Bool?
    public let content: BrainRoleRevision?
    /// 同一份 content 的宽容解析，只用于版本对比（缺失字段与空值必须可区分）。
    public let diffContent: BrainHistoryVersionContent?

    enum CodingKeys: String, CodingKey {
        case roleId = "role_id"
        case revisionId = "revision_id"
        case createdAt = "created_at"
        case isActive = "is_active"
        case isDraft = "is_draft"
        case content
    }

    public init(
        roleId: String? = nil,
        revisionId: String,
        createdAt: UInt64? = nil,
        isActive: Bool? = nil,
        isDraft: Bool? = nil,
        content: BrainRoleRevision? = nil,
        diffContent: BrainHistoryVersionContent? = nil
    ) {
        self.roleId = roleId
        self.revisionId = revisionId
        self.createdAt = createdAt
        self.isActive = isActive
        self.isDraft = isDraft
        self.content = content
        self.diffContent = diffContent
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.revisionId = try container.decode(String.self, forKey: .revisionId)
        self.roleId = try container.decodeIfPresent(String.self, forKey: .roleId)
        self.createdAt = try container.decodeIfPresent(UInt64.self, forKey: .createdAt)
        self.isActive = try container.decodeIfPresent(Bool.self, forKey: .isActive)
        self.isDraft = try container.decodeIfPresent(Bool.self, forKey: .isDraft)
        self.content = try? container.decodeIfPresent(BrainRoleRevision.self, forKey: .content)
        self.diffContent = try? container.decodeIfPresent(BrainHistoryVersionContent.self, forKey: .content)
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(revisionId, forKey: .revisionId)
        try container.encodeIfPresent(roleId, forKey: .roleId)
        try container.encodeIfPresent(createdAt, forKey: .createdAt)
        try container.encodeIfPresent(isActive, forKey: .isActive)
        try container.encodeIfPresent(isDraft, forKey: .isDraft)
        try container.encodeIfPresent(content, forKey: .content)
    }
}

public struct BrainHistoryPayload: Codable, Equatable {
    public let accountId: String?
    public let generation: UInt64?
    public let active: BrainBindingSet?
    public let draft: BrainBindingSet?
    public let generations: [BrainHistoryGeneration]?
    public let versions: [BrainHistoryVersion]?
    public let historyScope: String?

    enum CodingKeys: String, CodingKey {
        case accountId = "account_id"
        case generation
        case active
        case draft
        case generations
        case versions
        case historyScope = "history_scope"
    }

    public init(
        accountId: String? = nil,
        generation: UInt64? = nil,
        active: BrainBindingSet? = nil,
        draft: BrainBindingSet? = nil,
        generations: [BrainHistoryGeneration]? = nil,
        versions: [BrainHistoryVersion]? = nil,
        historyScope: String? = nil
    ) {
        self.accountId = accountId
        self.generation = generation
        self.active = active
        self.draft = draft
        self.generations = generations
        self.versions = versions
        self.historyScope = historyScope
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.accountId = try container.decodeIfPresent(String.self, forKey: .accountId)
        self.generation = try container.decodeIfPresent(UInt64.self, forKey: .generation)
        self.active = try? container.decodeIfPresent(BrainBindingSet.self, forKey: .active)
        self.draft = try? container.decodeIfPresent(BrainBindingSet.self, forKey: .draft)
        self.generations = try? container.decodeIfPresent([BrainHistoryGeneration].self, forKey: .generations)
        self.versions = try? container.decodeIfPresent([BrainHistoryVersion].self, forKey: .versions)
        self.historyScope = try container.decodeIfPresent(String.self, forKey: .historyScope)
    }
}

public struct BrainControlError: Codable, Equatable {
    public var code: String
    public var message: String
    public var retryable: Bool?
    public var details: [String: AnyCodable]?

    public init(code: String, message: String, retryable: Bool? = nil, details: [String: AnyCodable]? = nil) {
        self.code = code
        self.message = message
        self.retryable = retryable
        self.details = details
    }

    public static func == (lhs: BrainControlError, rhs: BrainControlError) -> Bool {
        return lhs.code == rhs.code && lhs.message == rhs.message && lhs.retryable == rhs.retryable
    }
}

public struct BrainControlResponse<T: Codable>: Codable {
    public var ok: Bool
    public var data: T?
    public var error: BrainControlError?

    public init(ok: Bool, data: T? = nil, error: BrainControlError? = nil) {
        self.ok = ok
        self.data = data
        self.error = error
    }
}

public struct BrainPreviewBudget: Codable, Equatable {
    public var algorithm: String?
    public var maxInputBytes: UInt64?
    public var includedBytes: UInt64?
    public var omittedHistoryCount: Int?

    enum CodingKeys: String, CodingKey {
        case algorithm
        case maxInputBytes = "max_input_bytes"
        case includedBytes = "included_bytes"
        case omittedHistoryCount = "omitted_history_count"
    }

    public var originalBytes: UInt64? { return maxInputBytes }
    public var truncated: Bool? { return (omittedHistoryCount ?? 0) > 0 }
}

public struct BrainPreviewSnapshot: Codable, Equatable {
    public var assemblySha256: String?
    public var systemConstraints: String?
    public var persona: String?
    public var compiled: String?
    public var budget: BrainPreviewBudget?

    enum CodingKeys: String, CodingKey {
        case assemblySha256 = "assembly_sha256"
        case systemConstraints = "system_constraints"
        case persona
        case compiled
        case budget
    }

    public var compiledText: String {
        return compiled ?? ""
    }

    public static func == (lhs: BrainPreviewSnapshot, rhs: BrainPreviewSnapshot) -> Bool {
        return lhs.assemblySha256 == rhs.assemblySha256 && lhs.persona == rhs.persona && lhs.compiled == rhs.compiled
    }
}

public struct BrainPreviewCost: Codable, Equatable {
    public var incurred: Bool
    public var note: String?
}

public struct BrainPreviewResult: Codable, Equatable {
    public var previewId: String?
    public var snapshotId: String?
    public var snapshot: BrainPreviewSnapshot?
    public var decision: [String: AnyCodable]?
    public var cost: BrainPreviewCost?

    enum CodingKeys: String, CodingKey {
        case previewId = "preview_id"
        case snapshotId = "snapshot_id"
        case snapshot
        case decision
        case cost
    }

    public var costIncurred: Bool {
        return cost?.incurred == true
    }

    public var costNote: String {
        return cost?.note ?? L10n.t(.brainCostNotePreviewOnly)
    }

    public var budgetTruncated: Bool {
        return snapshot?.budget?.truncated == true
    }

    public static func == (lhs: BrainPreviewResult, rhs: BrainPreviewResult) -> Bool {
        return lhs.previewId == rhs.previewId && lhs.snapshotId == rhs.snapshotId && lhs.cost == rhs.cost
    }
}

public struct BrainTurnDetail: Codable, Equatable {
    public var turnId: String
    public var contactId: String
    public var snapshotId: String?
    public var snapshot: [String: AnyCodable]?
    public var decision: [String: AnyCodable]?
    public var model: [String: AnyCodable]?
    public var sendKey: String?
    public var execution: [String: AnyCodable]?

    enum CodingKeys: String, CodingKey {
        case turnId = "turn_id"
        case contactId = "contact_id"
        case snapshotId = "snapshot_id"
        case snapshot
        case decision
        case model
        case sendKey = "send_key"
        case execution
    }

    public static func == (lhs: BrainTurnDetail, rhs: BrainTurnDetail) -> Bool {
        return lhs.turnId == rhs.turnId && lhs.contactId == rhs.contactId && lhs.sendKey == rhs.sendKey
    }

    public var hasProvenance: Bool {
        return snapshotId != nil || (snapshot != nil && !snapshot!.isEmpty)
    }

    public var provenanceDisplayText: String {
        return hasProvenance ? L10n.t(.brainProvenanceComplete) : L10n.t(.brainProvenanceLegacyNotRecorded)
    }

    public var roleId: String? {
        return snapshot?["role_id"]?.value as? String
    }

    public var phaseLabels: [String] {
        var labels: [String] = []
        if decision != nil {
            labels.append(L10n.t(.brainPhaseModelGenerated))
        }
        if let exec = execution {
            if let phase = exec["phase"]?.value as? String {
                if phase == "triggered" {
                    labels.append(L10n.t(.brainPhaseSendTriggered))
                } else if phase == "sent" {
                    labels.append(L10n.t(.termSent))
                }
            }
            if let delivery = exec["delivery"]?.value as? String {
                if delivery == "echo_observed" {
                    labels.append(L10n.t(.brainPhaseEchoObserved))
                    labels.append(L10n.t(.brainDeliveryUnknown))
                } else if delivery == "unknown" {
                    labels.append(L10n.t(.brainDeliveryUnknown))
                } else {
                    labels.append(L10n.t(.brainDeliveryStatusFmt, String(describing: delivery)))
                }
            } else {
                labels.append(L10n.t(.brainDeliveryUnknown))
            }
        }
        return labels.isEmpty ? [L10n.t(.modelStateUnknown)] : labels
    }
}

// MARK: - BrainPageLogic Pure Logic

public struct BrainPageLogic {
    public static func parseBrainList(jsonString: String) throws -> BrainListPayload {
        guard let data = jsonString.data(using: .utf8) else {
            throw NSError(domain: "BrainPage", code: 1, userInfo: [NSLocalizedDescriptionKey: L10n.t(.brainErrInvalidUtf8)])
        }
        let decoder = JSONDecoder()
        do {
            let resp = try decoder.decode(BrainControlResponse<BrainListPayload>.self, from: data)
            guard resp.ok, let payload = resp.data else {
                let msg = resp.error?.message ?? L10n.t(.uiBrain001)
                throw NSError(domain: "BrainPage", code: 2, userInfo: [NSLocalizedDescriptionKey: msg])
            }
            return payload
        } catch {
            if let direct = try? decoder.decode(BrainListPayload.self, from: data) {
                return direct
            }
            throw error
        }
    }

    public static func parsePreviewResult(jsonString: String) throws -> BrainPreviewResult {
        guard let data = jsonString.data(using: .utf8) else {
            throw NSError(domain: "BrainPage", code: 1, userInfo: [NSLocalizedDescriptionKey: L10n.t(.brainErrInvalidUtf8)])
        }
        let decoder = JSONDecoder()
        if let resp = try? decoder.decode(BrainControlResponse<BrainPreviewResult>.self, from: data) {
            guard resp.ok, let payload = resp.data else {
                let msg = resp.error?.message ?? L10n.t(.brainPreviewFailed)
                throw NSError(domain: "BrainPage", code: 2, userInfo: [NSLocalizedDescriptionKey: msg])
            }
            return payload
        }
        return try decoder.decode(BrainPreviewResult.self, from: data)
    }

    /// 人话版本号展示转换：如 rev_1 -> 第 1 版草稿 / 第 1 版，取不到序号时显示「草稿」/「运行中版本」，绝不露出 rev_ 原值
    public static func humanFriendlyRevision(_ rev: String?, isDraft: Bool = false) -> String {
        guard let r = rev, !r.isEmpty else {
            return isDraft ? L10n.t(.brainRoleStateUnsavedDraft) : L10n.t(.brainStatusNotActive)
        }
        let digits = r.hasPrefix("rev_v") ? r.dropFirst(5) : (r.hasPrefix("rev_") ? r.dropFirst(4) : r[...])
        if digits.allSatisfy({ $0.isNumber }), let n = Int(digits), n > 0 {
            return isDraft ? L10n.t(.brainVersionDraftHumanFmt, String(n)) : L10n.t(.brainVersionActiveHumanFmt, String(n))
        }
        return isDraft ? L10n.t(.brainRoleStateUnsavedDraft) : L10n.t(.brainStatusActive)
    }

    // MARK: - 历史版本（issue-2）

    public static func parseHistoryPayload(jsonString: String) throws -> BrainHistoryPayload {
        guard let data = jsonString.data(using: .utf8) else {
            throw NSError(domain: "BrainPage", code: 1, userInfo: [NSLocalizedDescriptionKey: L10n.t(.brainErrInvalidUtf8)])
        }
        let decoder = JSONDecoder()
        if let resp = try? decoder.decode(BrainControlResponse<BrainHistoryPayload>.self, from: data), resp.ok, let payload = resp.data {
            return payload
        }
        return try decoder.decode(BrainHistoryPayload.self, from: data)
    }

    /// 后端 `at` 是 Unix 秒；0/缺省表示初始代次。
    public static func historyTimestampText(_ at: UInt64?) -> String {
        guard let ts = at, ts > 0 else { return L10n.t(.brainGenInitial) }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone.current
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        return formatter.string(from: Date(timeIntervalSince1970: TimeInterval(ts)))
    }

    /// 后端 operation 是写入动作名；未知动作原样展示，便于排查，不臆造含义。
    public static func operationDisplayName(_ operation: String?) -> String {
        guard let op = operation, !op.isEmpty else { return L10n.t(.uiBrain002) }
        switch op {
        case "brain-save-role": return L10n.t(.uiBrain003)
        case "brain-save-knowledge": return L10n.t(.uiBrain004)
        case "brain-copy-role": return L10n.t(.brainActionCopyRole)
        case "brain-archive-role": return L10n.t(.brainBtnDeleteRole)
        case "brain-save-bindings": return L10n.t(.brainBtnSaveBindingsDraft)
        case "brain-activate": return L10n.t(.brainActionActivateConfig)
        case "brain-rollback": return L10n.t(.uiBrain005)
        default: return op
        }
    }

    /// 版本对比：只展示后端实际返回的字段；任一侧没有完整内容时如实说明，不补造。
    public static func compareVersions(v1: BrainHistoryVersion, v2: BrainHistoryVersion) -> String {
        var lines: [String] = []
        let missing = L10n.t(.brainPageMissingFieldIndicator)
        lines.append(L10n.t(.brainDiffHeaderFmt, v1.revisionId, v2.revisionId))
        lines.append(String(repeating: "-", count: 50))

        // 旧代次没有完整草稿：如实标注，只展示已保存的内容。
        if v1.diffContent == nil || v1.isDraft != true {
            lines.append(L10n.t(.brainDiffLegacyVerAFmt, v1.revisionId))
        }
        if v2.diffContent == nil || v2.isDraft != true {
            lines.append(L10n.t(.brainDiffLegacyVerBFmt, v2.revisionId))
        }

        let c1 = v1.diffContent
        let c2 = v2.diffContent

        func desc(_ value: String?) -> String {
            guard let value = value, !value.isEmpty else { return missing }
            return value
        }
        func listDesc(_ items: [String]?) -> String {
            guard let items = items else { return missing }
            return "[" + items.joined(separator: ", ") + "]"
        }

        // 角色名称
        let n1 = desc(c1?.name)
        let n2 = desc(c2?.name)
        if c1?.name != c2?.name {
            lines.append(L10n.t(.brainDiffNameChangedFmt, n1, n2))
        } else {
            lines.append(L10n.t(.brainDiffNameNoChangeFmt, n1))
        }

        // 语气（新版本已归并进 SOUL.md；仅在仍然存在旧字段时显示兼容信息）
        let rawTone1 = c1?.tone ?? ""
        let rawTone2 = c2?.tone ?? ""
        if !rawTone1.isEmpty || !rawTone2.isEmpty {
            let t1 = desc(c1?.tone)
            let t2 = desc(c2?.tone)
            if c1?.tone != c2?.tone {
                lines.append(L10n.t(.brainDiffToneChangedFmt, t1, t2))
            } else {
                lines.append(L10n.t(.brainDiffToneNoChangeFmt, t1))
            }
        }

        // 人设（长文本：缺失时标 [缺失]，两侧都有才对比）
        let p1 = c1?.persona
        let p2 = c2?.persona
        if p1 == nil && p2 == nil {
            lines.append(L10n.t(.brainDiffPersonaBothMissing))
        } else if let p1 = p1, let p2 = p2 {
            if p1 != p2 {
                lines.append(L10n.t(.brainDiffPersonaTitle))
                let before = AgentDocuments(persona: p1, tone: c1?.tone ?? "", goals: c1?.goals ?? [], businessRules: c1?.rules ?? [])
                let after = AgentDocuments(persona: p2, tone: c2?.tone ?? "", goals: c2?.goals ?? [], businessRules: c2?.rules ?? [])
                for file in AgentFile.allCases where before.files[file] != after.files[file] {
                    let left = before.files[file] ?? "", right = after.files[file] ?? ""
                    lines.append(file.title + " · " + file.rawValue)
                    let common = zip(left, right).prefix { $0 == $1 }.count
                    let start = max(0, common - 25)
                    func excerpt(_ value: String) -> String {
                        (start > 0 ? "…" : "") + String(value.dropFirst(start).prefix(120)) + (value.count > start + 120 ? "…" : "")
                    }
                    lines.append(L10n.t(.brainDiffLeftFmt, excerpt(left)))
                    lines.append(L10n.t(.brainDiffRightFmt, excerpt(right)))
                }
            } else {
                lines.append(L10n.t(.brainDiffPersonaNoChangeFmt, String(p1.count)))
            }
        } else {
            let left = p1.map { String($0.prefix(120)) } ?? missing
            let right = p2.map { String($0.prefix(120)) } ?? missing
            lines.append(L10n.t(.brainDiffPersonaTitle))
            lines.append(L10n.t(.brainDiffLeftFmt, left))
            lines.append(L10n.t(.brainDiffRightFmt, right))
        }

        // 目标（同上，新版本已归并进 IDENTITY.md）
        let emptyGoals = c1?.goals != nil && c2?.goals != nil && c1!.goals!.isEmpty && c2!.goals!.isEmpty
        if !emptyGoals {
            if c1?.goals == nil && c2?.goals == nil {
                lines.append(L10n.t(.brainDiffGoalsBothMissing))
            } else if c1?.goals != c2?.goals {
                lines.append(L10n.t(.brainDiffGoalsChangedFmt, listDesc(c1?.goals), listDesc(c2?.goals)))
            } else {
                lines.append(L10n.t(.brainDiffGoalsNoChangeFmt, listDesc(c1?.goals)))
            }
        }

        // 规则（同上，新版本已归并进 AGENTS.md）
        let emptyRules = c1?.rules != nil && c2?.rules != nil && c1!.rules!.isEmpty && c2!.rules!.isEmpty
        if !emptyRules {
            if c1?.rules == nil && c2?.rules == nil {
                lines.append(L10n.t(.brainDiffRulesBothMissing))
            } else if c1?.rules != c2?.rules {
                lines.append(L10n.t(.brainDiffRulesChangedFmt, listDesc(c1?.rules), listDesc(c2?.rules)))
            } else {
                lines.append(L10n.t(.brainDiffRulesNoChangeFmt, listDesc(c1?.rules)))
            }
        }

        // 知识库引用
        if c1?.knowledgeRefs == nil && c2?.knowledgeRefs == nil {
            lines.append(L10n.t(.brainDiffKnowledgeBothMissing))
        } else {
            let k1 = c1?.knowledgeRefs.map { "[" + $0.map { $0.knowledgeId }.joined(separator: ", ") + "]" } ?? missing
            let k2 = c2?.knowledgeRefs.map { "[" + $0.map { $0.knowledgeId }.joined(separator: ", ") + "]" } ?? missing
            if c1?.knowledgeRefs != c2?.knowledgeRefs {
                lines.append(L10n.t(.brainDiffKnowledgeChangedFmt, k1, k2))
            } else {
                lines.append(L10n.t(.brainDiffKnowledgeNoChangeFmt, String(c1?.knowledgeRefs?.count ?? 0)))
            }
        }

        // 模板
        if c1?.templates != nil || c2?.templates != nil {
            let t1 = c1?.templates != nil ? L10n.t(.brainDiffSavedIndicator) : missing
            let t2 = c2?.templates != nil ? L10n.t(.brainDiffSavedIndicator) : missing
            if t1 != t2 {
                lines.append(L10n.t(.brainDiffTemplatesChangedFmt, t1, t2))
            }
        }

        // 预算
        if c1?.budget != nil || c2?.budget != nil {
            let b1 = c1?.budget.map { "\($0.maxInputBytes)B" } ?? missing
            let b2 = c2?.budget.map { "\($0.maxInputBytes)B" } ?? missing
            if b1 != b2 {
                lines.append(L10n.t(.brainDiffBudgetChangedFmt, b1, b2))
            }
        }

        return lines.joined(separator: "\n")
    }

    /// 试一试：只有后端真的返回 decision.reply 才展示回复；否则返回 nil，由界面明确提示不可用。
    public static func previewReplyText(_ result: BrainPreviewResult) -> String? {
        guard let decision = result.decision else { return nil }
        guard let raw = decision["reply"]?.value as? String else { return nil }
        let reply = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return reply.isEmpty ? nil : reply
    }

    /// 试一试：从组装内容中解析后端固定的系统约束；解析不到就返回 nil（不伪造）。
    public static func systemContractText(fromCompiled compiled: String?) -> String? {
        guard let compiled = compiled, !compiled.isEmpty, let data = compiled.data(using: .utf8) else { return nil }
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        guard let contract = object["system_contract"] as? String, !contract.isEmpty else { return nil }
        return contract
    }

    public static func isMigratedRole(_ entry: BrainRoleEntry) -> Bool {
        return entry.name.contains(L10n.t(.brainMigratedFromLegacy)) || entry.roleId.hasPrefix("migrated_")
    }

    public static func handleSaveConflict(localDraft: BrainRoleRevision, error: BrainControlError) -> (preservedDraft: BrainRoleRevision, errorMessage: String) {
        let errDesc = L10n.t(.brainCasRoleConflictFmt, String(describing: error.message))
        return (localDraft, errDesc)
    }

    public static func prepareRoleCopy(from source: BrainRoleRevision, newRoleId: String, newName: String) -> BrainRoleRevision {
        var copy = source
        copy.roleId = newRoleId
        copy.revisionId = "rev_\(UUID().uuidString.prefix(8))"
        copy.parentRevisionId = source.revisionId
        copy.name = newName
        copy.createdAt = UInt64(Date().timeIntervalSince1970)
        copy.origin = "user"
        return copy
    }

    public static func canArchiveRole(_ entry: BrainRoleEntry) -> Bool {
        return entry.activeBindingCount == 0
    }

    public static func validateOverridesAgainstAllowlist(overrides: [BrainOverride], allowlist: [[String: Any]]) -> Bool {
        let authorizedRecipients = Set(allowlist.compactMap { $0["recipient"] as? String })
        for ov in overrides {
            if !authorizedRecipients.contains(ov.contactId) {
                return false
            }
        }
        return true
    }

    public static func setDefaultRole(in bindings: BrainBindingSet, roleId: String, revisionId: String) -> BrainBindingSet {
        var copy = bindings
        copy.defaultRef = BrainRoleRef(roleId: roleId, revisionId: revisionId)
        return copy
    }

    public static func addOverride(
        to bindings: BrainBindingSet,
        contact: BrainAllowlistContact,
        roleId: String,
        revisionId: String,
        allowlist: [BrainAllowlistContact]
    ) -> Result<BrainBindingSet, BrainBindingError> {
        let isAllowed = allowlist.contains {
            $0.contactId == contact.contactId && ($0.chatKind == contact.chatKind || contact.chatKind.isEmpty)
        }
        guard isAllowed else {
            return .failure(.notInAllowlist)
        }
        guard !bindings.overrides.contains(where: { $0.contactId == contact.contactId }) else {
            return .failure(.duplicateContact)
        }
        var copy = bindings
        copy.overrides.append(BrainOverride(
            contactId: contact.contactId,
            chatKind: contact.chatKind,
            roleId: roleId,
            revisionId: revisionId
        ))
        return .success(copy)
    }

    public static func updateOverride(
        in bindings: BrainBindingSet,
        contactId: String,
        newRoleId: String,
        newRevisionId: String
    ) -> Result<BrainBindingSet, BrainBindingError> {
        guard let idx = bindings.overrides.firstIndex(where: { $0.contactId == contactId }) else {
            return .failure(.overrideNotFound)
        }
        var copy = bindings
        let old = copy.overrides[idx]
        copy.overrides[idx] = BrainOverride(
            contactId: old.contactId,
            chatKind: old.chatKind,
            roleId: newRoleId,
            revisionId: newRevisionId
        )
        return .success(copy)
    }

    public static func activationBindings(role: BrainRoleRevision, bindings: BrainBindingSet) -> BrainBindingSet {
        var result = bindings
        let referenced = result.defaultRef?.roleId == role.roleId || result.overrides.contains { $0.roleId == role.roleId }
        if !referenced || result.defaultRef?.roleId == role.roleId {
            result.defaultRef = BrainRoleRef(roleId: role.roleId, revisionId: role.revisionId)
        }
        for index in result.overrides.indices where result.overrides[index].roleId == role.roleId {
            result.overrides[index].revisionId = role.revisionId
        }
        return result
    }

    public static func deleteOverride(from bindings: BrainBindingSet, contactId: String) -> BrainBindingSet {
        var copy = bindings
        copy.overrides.removeAll(where: { $0.contactId == contactId })
        return copy
    }

    public static func handleBindingsConflict(
        localDraft: BrainBindingSet,
        error: BrainControlError
    ) -> (preservedBindings: BrainBindingSet, errorMessage: String) {
        let msg = L10n.t(.brainCasBindingsConflictFmt, String(describing: error.code), String(describing: error.message))
        return (preservedBindings: localDraft, errorMessage: msg)
    }
}

// MARK: - BrainClient

public final class BrainClient {
    public typealias CommandExecutor = (String, [String], Double) -> ControlRun

    private let configPath: String
    private let executor: CommandExecutor

    public func getConfigPath() -> String {
        return configPath
    }

    public init(configPath: String? = nil, executor: @escaping CommandExecutor = runControlCommand) {
        self.configPath = configPath ?? (FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".WeChatRPABot/config.json").path)
        self.executor = executor
    }

    func executeAction(_ action: String, requestObj: [String: Any]? = nil) -> ControlRun {
        var args = ["control", action, "--config", configPath]
        if let req = requestObj, let data = try? JSONSerialization.data(withJSONObject: req, options: [.sortedKeys]), let jsonStr = String(data: data, encoding: .utf8) {
            args.append("--request-json")
            args.append(jsonStr)
        }
        return executor(controlBinaryPath(), args, action == "brain-learning-compose" ? 90.0 : 15.0)
    }

    public func fetchList() throws -> BrainListPayload {
        let run = executeAction("brain-list")
        guard run.status == 0 else {
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainErrorUnknown)
            throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: errStr])
        }
        let outStr = String(data: run.output, encoding: .utf8) ?? "{}"
        var payload = try BrainPageLogic.parseBrainList(jsonString: outStr)
        for index in payload.roles.indices {
            let entry = payload.roles[index]
            if entry.archived { continue }
            let role = try getRole(roleId: entry.roleId, revisionId: entry.draftRevisionId)
            payload.roles[index].name = role.name
            var revisions: [String] = []
            if let ref = payload.active?.defaultRef, ref.roleId == entry.roleId { revisions.append(ref.revisionId) }
            for ref in payload.active?.overrides ?? [] where ref.roleId == entry.roleId { revisions.append(ref.revisionId) }
            payload.roles[index].activeBindingCount = revisions.count
            payload.roles[index].activeRevisionId = revisions.contains(entry.draftRevisionId) ? entry.draftRevisionId : revisions.first
        }
        return payload
    }

    public func getRole(roleId: String, revisionId: String? = nil) throws -> BrainRoleRevision {
        var req: [String: Any] = ["role_id": roleId]
        if let r = revisionId { req["revision_id"] = r }
        let run = executeAction("brain-get", requestObj: req)
        guard run.status == 0 else {
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainErrorUnknown)
            throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: errStr])
        }
        let resp = try JSONDecoder().decode(BrainControlResponse<BrainRoleRevision>.self, from: run.output)
        guard resp.ok, let role = resp.data else {
            throw NSError(domain: "BrainClient", code: 2, userInfo: [NSLocalizedDescriptionKey: resp.error?.message ?? L10n.t(.brainErrFetchRoleFailed)])
        }
        return role
    }

    private func parseGenerationResponse(_ run: ControlRun, actionName: String) throws -> UInt64 {
        guard run.status == 0 else {
            if let errResp = try? JSONDecoder().decode(BrainControlResponse<[String: AnyCodable]>.self, from: run.output),
               let err = errResp.error {
                throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: err.message, "error_code": err.code])
            }
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainErrActionFailedFmt, String(describing: actionName), String(describing: run.status))
            throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: errStr])
        }
        guard let json = try? JSONSerialization.jsonObject(with: run.output) as? [String: Any],
              json["ok"] as? Bool == true,
              let data = json["data"] as? [String: Any],
              let gen = (data["generation"] as? NSNumber)?.uint64Value else {
            throw NSError(domain: "BrainClient", code: 2, userInfo: [NSLocalizedDescriptionKey: L10n.t(.brainActionInvalidGenerationFmt, String(describing: actionName))])
        }
        return gen
    }

    public func initialize(installation: String = "fresh") throws -> UInt64 {
        let req: [String: Any] = ["installation": installation]
        let run = executeAction("brain-initialize", requestObj: req)
        return try parseGenerationResponse(run, actionName: L10n.t(.uiBrain041))
    }

    /// 只读版本历史（后端 brain-history）。失败时抛出可展示的中文错误。
    public func fetchHistory(roleId: String? = nil) throws -> BrainHistoryPayload {
        var req: [String: Any] = [:]
        if let rid = roleId, !rid.isEmpty {
            req["role_id"] = rid
        }
        let run = executeAction("brain-history", requestObj: req)
        guard run.status == 0, !run.timedOut else {
            let fallback = run.timedOut ? L10n.t(.uiBrain042) : L10n.t(.uiBrain043, String(describing: run.status))
            let errStr = String(data: run.output, encoding: .utf8) ?? fallback
            throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: errStr])
        }
        let outStr = String(data: run.output, encoding: .utf8) ?? "{}"
        return try BrainPageLogic.parseHistoryPayload(jsonString: outStr)
    }

    public func saveRole(_ role: BrainRoleRevision, expectedGeneration: UInt64, requestId: String = UUID().uuidString.lowercased(), agentSelection: [String: Any]? = nil, account: String? = nil) throws -> UInt64 {
        let roleData = try JSONEncoder().encode(role)
        let roleDict = try JSONSerialization.jsonObject(with: roleData)
        var req: [String: Any] = [
            "expected_generation": expectedGeneration,
            "request_id": requestId.lowercased(),
            "role": roleDict
        ]
        req["agent"] = agentSelection
        req["account_id"] = account
        let run = executeAction("brain-save-role", requestObj: req)
        return try parseGenerationResponse(run, actionName: L10n.t(.brainActionSaveRole))
    }

    public struct SavedKnowledgeResult {
        public let generation: UInt64
        public let knowledgeId: String
        public let revisionId: String
        public let contentSha256: String
    }

    public func saveKnowledge(_ knowledge: BrainKnowledgeRevision, expectedGeneration: UInt64, requestId: String = UUID().uuidString.lowercased()) throws -> SavedKnowledgeResult {
        let kData = try JSONEncoder().encode(knowledge)
        let kDict = try JSONSerialization.jsonObject(with: kData)
        let req: [String: Any] = [
            "expected_generation": expectedGeneration,
            "request_id": requestId.lowercased(),
            "knowledge": kDict
        ]
        let run = executeAction("brain-save-knowledge", requestObj: req)
        guard run.status == 0 else {
            if let errResp = try? JSONDecoder().decode(BrainControlResponse<[String: AnyCodable]>.self, from: run.output),
               let err = errResp.error {
                throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: err.message, "error_code": err.code])
            }
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainErrSaveKnowledgeFailed)
            throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: errStr])
        }
        guard let json = try? JSONSerialization.jsonObject(with: run.output) as? [String: Any],
              json["ok"] as? Bool == true,
              let data = json["data"] as? [String: Any],
              let gen = (data["generation"] as? NSNumber)?.uint64Value,
              let kid = data["knowledge_id"] as? String,
              let rev = data["revision_id"] as? String,
              let sha = data["content_sha256"] as? String else {
            throw NSError(domain: "BrainClient", code: 2, userInfo: [NSLocalizedDescriptionKey: L10n.t(.brainErrSaveKnowledgeInvalidResp)])
        }
        return SavedKnowledgeResult(generation: gen, knowledgeId: kid, revisionId: rev, contentSha256: sha)
    }

    public func copyRole(roleId: String, revisionId: String, newRoleId: String? = nil, expectedGeneration: UInt64, requestId: String = UUID().uuidString.lowercased()) throws -> UInt64 {
        var req: [String: Any] = [
            "expected_generation": expectedGeneration,
            "request_id": requestId.lowercased(),
            "role_id": roleId,
            "revision_id": revisionId
        ]
        if let nid = newRoleId { req["new_role_id"] = nid }
        let run = executeAction("brain-copy-role", requestObj: req)
        return try parseGenerationResponse(run, actionName: L10n.t(.brainActionCopyRole))
    }

    public func archiveRole(roleId: String, expectedGeneration: UInt64, requestId: String = UUID().uuidString.lowercased()) throws -> UInt64 {
        let req: [String: Any] = [
            "expected_generation": expectedGeneration,
            "request_id": requestId.lowercased(),
            "role_id": roleId
        ]
        let run = executeAction("brain-archive-role", requestObj: req)
        return try parseGenerationResponse(run, actionName: L10n.t(.brainActionArchiveRole))
    }

    public func saveBindings(draft: BrainBindingSet, expectedGeneration: UInt64, requestId: String = UUID().uuidString.lowercased()) throws -> UInt64 {
        let draftData = try JSONEncoder().encode(draft)
        let draftDict = try JSONSerialization.jsonObject(with: draftData)
        let req: [String: Any] = [
            "expected_generation": expectedGeneration,
            "request_id": requestId.lowercased(),
            "draft": draftDict
        ]
        let run = executeAction("brain-save-bindings", requestObj: req)
        return try parseGenerationResponse(run, actionName: L10n.t(.brainActionSaveBindings))
    }

    public func activate(expectedGeneration: UInt64, requestId: String = UUID().uuidString.lowercased()) throws -> UInt64 {
        let req: [String: Any] = [
            "expected_generation": expectedGeneration,
            "request_id": requestId.lowercased()
        ]
        let run = executeAction("brain-activate", requestObj: req)
        return try parseGenerationResponse(run, actionName: L10n.t(.brainActionActivateConfig))
    }

    public func rollback(targetGeneration: UInt64, expectedGeneration: UInt64, requestId: String = UUID().uuidString.lowercased()) throws -> UInt64 {
        let req: [String: Any] = [
            "expected_generation": expectedGeneration,
            "request_id": requestId.lowercased(),
            "target_generation": targetGeneration
        ]
        let run = executeAction("brain-rollback", requestObj: req)
        return try parseGenerationResponse(run, actionName: L10n.t(.brainActionRollbackConfig))
    }

    public func preview(roleId: String, revisionId: String? = nil, text: String, chatKind: String = "private") throws -> BrainPreviewResult {
        var req: [String: Any] = [
            "role_id": roleId,
            "execution": "assemble_only",
            "cost_consent": false,
            "input": [
                "text": text,
                "chat_kind": chatKind,
                "files": [],
                "images": [],
                "failed": [],
                "context": []
            ]
        ]
        if let r = revisionId { req["revision_id"] = r }
        let run = executeAction("brain-preview", requestObj: req)
        guard run.status == 0 else {
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainPreviewFailed)
            throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: errStr])
        }
        let outStr = String(data: run.output, encoding: .utf8) ?? "{}"
        return try BrainPageLogic.parsePreviewResult(jsonString: outStr)
    }

    public func turnDetail(turnId: String) throws -> BrainTurnDetail {
        let req: [String: Any] = ["turn_id": turnId]
        let run = executeAction("brain-turn-detail", requestObj: req)
        guard run.status == 0 else {
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainErrFetchTurnFailed)
            throw NSError(domain: "BrainClient", code: Int(run.status), userInfo: [NSLocalizedDescriptionKey: errStr])
        }
        let resp = try JSONDecoder().decode(BrainControlResponse<BrainTurnDetail>.self, from: run.output)
        guard resp.ok, let detail = resp.data else {
            throw NSError(domain: "BrainClient", code: 2, userInfo: [NSLocalizedDescriptionKey: resp.error?.message ?? L10n.t(.brainErrTurnNotFound)])
        }
        return detail
    }
}

/// 客服角色页专用高保真主按钮（白字绿底圆角 8，自绘兜底保证 cacheDisplay 截屏与窗口渲染一致）
public final class BrainPrimaryButton: NSButton {
    public override var isEnabled: Bool {
        didSet { updateAppearance() }
    }

    public override var title: String {
        didSet { updateAppearance() }
    }

    public init(title: String, target: AnyObject? = nil, action: Selector? = nil) {
        super.init(frame: .zero)
        self.target = target
        self.action = action
        self.title = title
        setup()
    }

    public required init?(coder: NSCoder) {
        super.init(coder: coder)
        setup()
    }

    private func setup() {
        wantsLayer = true
        isBordered = false
        bezelStyle = .regularSquare
        setButtonType(.momentaryPushIn)
        focusRingType = .none
        updateAppearance()
    }

    public override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        let bg = isEnabled ? Theme.Colors.primaryButtonDefault : Theme.Colors.primaryButtonDisabledBg
        bg.setFill()
        path.fill()

        let textColor = isEnabled ? Theme.Colors.primaryButtonText : Theme.Colors.primaryButtonDisabledText
        let p = NSMutableParagraphStyle()
        p.alignment = .center
        let attr = NSAttributedString(string: title, attributes: [
            .foregroundColor: textColor,
            .font: NSFont.systemFont(ofSize: 13, weight: .medium),
            .paragraphStyle: p
        ])
        let size = attr.size()
        let rect = NSRect(x: 0, y: (bounds.height - size.height) / 2, width: bounds.width, height: size.height)
        attr.draw(in: rect)
    }

    private func updateAppearance() {
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.masksToBounds = true
        layer?.backgroundColor = isEnabled ? Theme.Colors.primaryButtonDefault.cgColor : Theme.Colors.primaryButtonDisabledBg.cgColor
        let textColor = isEnabled ? Theme.Colors.primaryButtonText : Theme.Colors.primaryButtonDisabledText
        let p = NSMutableParagraphStyle()
        p.alignment = .center
        attributedTitle = NSAttributedString(string: title, attributes: [
            .foregroundColor: textColor,
            .font: NSFont.systemFont(ofSize: 13, weight: .medium),
            .paragraphStyle: p
        ])
        needsDisplay = true
    }

    public override var intrinsicContentSize: NSSize {
        let base = super.intrinsicContentSize
        return NSSize(width: max(base.width + 24, 76), height: 32)
    }
}

/// 次要按钮沿用 Theme 的统一实现（历史上曾单独实现一套，现统一为同一外观与尺寸）。
public typealias BrainSecondaryButton = ThemeSecondaryButton

// MARK: - BrainPageController (AppKit View Controller)

final class AgentNotice: NSTextField {
    override var stringValue: String {
        didSet { isHidden = stringValue.isEmpty }
    }
}

public final class BrainPageController: NSViewController, ShellPageActionProviding, NSTableViewDataSource, NSTableViewDelegate, NSTextFieldDelegate, NSTextViewDelegate {
    private let context: StatusPanelController
    private var client: BrainClient
    lazy var agentPanel = AgentPanel(.editor, client: client)
    lazy var memoryPanel = FriendMemoryPanel(client: client)
    lazy var learningPanel = SalesLearningPanel(client: client)
    lazy var workspacePanel = AgentWorkspace(client: client)
    private let tabOrder = [0, 7, 1, 6, 8, 2, 3, 4, 5, 9, 10]
    public override func viewDidLayout() {
        super.viewDidLayout()
        agentPanel.wide = tabContainer.bounds.width >= 695
        updateTabsLayout(scrollToSelection: true)
    }
    public override func viewWillAppear() {
        super.viewWillAppear()
        agentPanel.refresh()
        if currentDraftRole != nil {
            modelPicker.bind(modelPicker.reference, raw: context.currentRawConfig)
        }
    }
    private var listPayload: BrainListPayload?
    private var selectedRoleIndex: Int = -1
    private var preferredRoleId: String?
    // Editor navigation only. Never publish a role or change contact bindings here.
    private func selectionKey(_ account: String?) -> String? {
        guard let account, !account.isEmpty else { return nil }
        return "Wbot.lastViewedAgent." + Data((client.getConfigPath() + "\0" + account).utf8).base64EncodedString()
    }

    private func replaceRoleList(_ payload: BrainListPayload) {
        if let previous = listPayload, previous.accountId != payload.accountId {
            currentSaveToken += 1
            hasUnsavedBindingsChanges = false
            preferredRoleId = nil
            clearDeletedRole()
        }
        listPayload = payload
        updateUIWithList(payload)
    }

    private var roleLoadToken = UUID()
    private var hasStoredRoles = false
    private var activationInFlight = false
    private var currentDraftRole: BrainRoleRevision?
    private var localUnsavedChanges: Bool = false { didSet { updateDirtyLabel() } }
    private func updateDirtyLabel() {
        dirtyLabel.isHidden = !localUnsavedChanges && !hasUnsavedBindingsChanges
    }

    private let picker = NSButton()
    private var canArchive = false
    private var tabButtons: [NSButton] = []
    private var currentTab = 0
    private let debugButton = BrainSecondaryButton(title: L10n.t(.brainPageTabPreview))
    private let dirtyLabel = NSTextField(labelWithString: L10n.t(.brainRoleUnsavedModifiedNotice))
    private let overrideScroll = NSScrollView()
    // 11 个标签在窄窗口或长文案语言下会超出可用宽度：放进横向滚动容器，选中项自动滚入可视区。
    private let tabsScroll = NSScrollView()
    private let tabsStack = NSStackView()
    private let tabsDocument = FlippedView()

    // UI - Header Area
    public let accountLabel = NSTextField(labelWithString: L10n.t(.brainCurrentAccountNone))
    private let modeLabel = NSTextField(labelWithString: L10n.t(.brainReplyModeLoading))
    private let statusMessageLabel = AgentNotice(wrappingLabelWithString: "")
    private let loadErrorLabel = AgentNotice(wrappingLabelWithString: "")

    // UI - Role Management Buttons
    private let saveDraftButton = BrainSecondaryButton(title: L10n.t(.brainBtnSaveDraft))
    private let activateButton = BrainPrimaryButton(title: L10n.t(.brainActionActivateConfig))
    private let rollbackButton = BrainSecondaryButton(title: L10n.t(.brainBtnRollbackConfig))

    // Publication badge
    private let publicationPill = NSView()
    private let publicationLabel = NSTextField(labelWithString: "")

    private let tabContainer = NSView()

    // Tab Views
    private let definitionView = NSView()
    private lazy var knowledgePanel = AgentWorkspace(client: client, page: .knowledge)
    private let templatesView = NSView()
    private let bindingsView = NSView()
    private let versionView = NSView()
    private let previewView = NSView()

    // 历史版本（issue-2）状态与控件（文案暂用中文硬编码，后续统一迁入 L10n）
    private var historyGenerations: [BrainHistoryGeneration] = []
    private var historyVersions: [BrainHistoryVersion] = []
    private var historyLoadToken = UUID()
    private let historyTable = NSTableView()
    private let historyEmptyLabel = NSTextField(wrappingLabelWithString: "")
    private let historyStatusLabel = NSTextField(wrappingLabelWithString: L10n.t(.uiBrain044))
    private let historyDetailNoticeLabel = NSTextField(wrappingLabelWithString: "")
    private let diffVerAPopup = NSPopUpButton()
    private let diffVerBPopup = NSPopUpButton()
    private let runDiffButton = BrainSecondaryButton(title: L10n.t(.brainBtnDiff))
    private let diffTextView = NSTextView()
    private let rollbackPicker = NSPopUpButton()
    private let rollbackToVersionButton = BrainSecondaryButton(title: L10n.t(.brainBtnRollbackSelected), isDestructive: true)

    // 试一试（issue-2）状态与控件

    // Form Inputs - Definition
    let modelPicker = AgentModelPicker()
    private let roleNameField = NSTextField()
    let documentEditor = AgentDocumentEditor()

    // Form Inputs - Templates
    private let greetingField = NSTextField()
    private let insufficientInfoField = NSTextField()
    private let unreadableTypeField = NSTextField()
    private let unreadableLargeField = NSTextField()

    // Form Inputs - Bindings
    public private(set) var currentDraftBindings: BrainBindingSet = BrainBindingSet()
    public private(set) var hasUnsavedBindingsChanges: Bool = false { didSet { updateDirtyLabel() } }
    public private(set) var allowlistContacts: [BrainAllowlistContact] = []
    public private(set) var allowlistContactsStatus: String = "ready"
    public private(set) var allowlistContactsError: String? = nil
    public private(set) var currentSaveToken: UInt64 = 0
    public var onSaveBindingsFinished: (() -> Void)? = nil

    public func isAddOverrideButtonEnabled() -> Bool {
        return addOverrideButton.isEnabled
    }
    public func isUpdateOverrideButtonEnabled() -> Bool {
        return updateOverrideButton.isEnabled
    }
    public func isDeleteOverrideButtonEnabled() -> Bool {
        return deleteOverrideButton.isEnabled
    }
    public func bumpSaveTokenForTest() {
        currentSaveToken += 1
    }
    public func triggerSaveBindingsDraftAction() {
        handleSaveBindingsDraft()
    }
    public func updateDraftBindingsForTest(_ draft: BrainBindingSet) {
        self.currentDraftBindings = draft
    }
    public func updateUIWithListForTest(_ payload: BrainListPayload) {
        replaceRoleList(payload)
    }

    private let defaultRolePopup = NSPopUpButton()
    private let overridesTableView = NSTableView()
    private let overrideContactPopup = NSPopUpButton()
    private let overrideRolePopup = NSPopUpButton()
    private let addOverrideButton = BrainSecondaryButton(title: L10n.t(.brainAddOverride))
    private let updateOverrideButton = BrainSecondaryButton(title: L10n.t(.brainBtnUpdateOverride))
    private let deleteOverrideButton = BrainSecondaryButton(title: L10n.t(.brainBtnDeleteOverride), isDestructive: true)
    private let saveBindingsDraftButton = BrainSecondaryButton(title: L10n.t(.brainBtnSaveBindingsDraft))
    private let bindingsStatusLabel = NSTextField(wrappingLabelWithString: "")
    private let defaultRoleHintLabel = NSTextField(wrappingLabelWithString: "")

    // Button and UI Styling Helpers
    private func setupPublicationPill() {
        publicationPill.wantsLayer = true
        publicationPill.layer?.cornerRadius = 4
        publicationPill.layer?.masksToBounds = true
        publicationLabel.font = NSFont.systemFont(ofSize: 11, weight: .medium)
        publicationLabel.isBezeled = false
        publicationLabel.drawsBackground = false
        publicationLabel.isEditable = false
        publicationLabel.translatesAutoresizingMaskIntoConstraints = false
        publicationPill.addSubview(publicationLabel)
        NSLayoutConstraint.activate([
            publicationLabel.leadingAnchor.constraint(equalTo: publicationPill.leadingAnchor, constant: 6),
            publicationLabel.trailingAnchor.constraint(equalTo: publicationPill.trailingAnchor, constant: -6),
            publicationLabel.topAnchor.constraint(equalTo: publicationPill.topAnchor, constant: 2),
            publicationLabel.bottomAnchor.constraint(equalTo: publicationPill.bottomAnchor, constant: -2)
        ])
    }

    private func updatePublicationPill(text: String, isActive: Bool) {
        publicationLabel.stringValue = text
        publicationPill.wantsLayer = true
        publicationPill.layer?.cornerRadius = 4
        publicationPill.layer?.masksToBounds = true
        if isActive {
            publicationPill.layer?.backgroundColor = Theme.Colors.brandLight.cgColor
            publicationLabel.textColor = Theme.Colors.statusNormalText
        } else {
            publicationPill.layer?.backgroundColor = Theme.Colors.statusInactiveBg.cgColor
            publicationLabel.textColor = Theme.Colors.statusInactiveText
        }
    }

    private func configurePrimaryButton(_ button: NSButton, title: String, action: Selector?) {
        button.title = title
        button.target = self
        button.action = action
    }

    private func configureSecondaryButton(_ button: NSButton, title: String, action: Selector?, isDestructive: Bool = false) {
        button.title = title
        button.target = self
        button.action = action
        if let sec = button as? BrainSecondaryButton {
            sec.isDestructive = isDestructive
        }
    }

    // Form Inputs - Preview
    private let previewInputField = NSTextField()
    private let previewChatKindPopup = NSPopUpButton()
    private let runPreviewButton = BrainPrimaryButton(title: L10n.t(.brainAssemblePreview))
    private let previewResultTextView = NSTextView()

    public init(context: StatusPanelController, client: BrainClient? = nil) {
        self.context = context
        self.client = client ?? BrainClient()
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        self.view = NSView(frame: NSRect(x: 0, y: 0, width: 720, height: 760))
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        agentPanel.onChange = { [weak self] in
            self?.localUnsavedChanges = true
            self?.statusMessageLabel.stringValue = ""
        }
        setupUI()
        reloadBrainData()
    }

    public func shellPageActionViews() -> [NSView] {
        [dirtyLabel, debugButton, saveDraftButton, saveBindingsDraftButton, activateButton]
    }

    func agentMenu() -> NSMenu {
        let menu = NSMenu()
        for entry in displayedRoles {
            let item = menu.addItem(withTitle: entry.name, action: #selector(chooseAgent(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = entry.roleId
            item.state = currentDraftRole?.roleId == entry.roleId ? .on : .off
            if entry.roleId == listPayload?.active?.defaultRef?.roleId {
                item.image = NSImage(systemSymbolName: "star.fill", accessibilityDescription: L10n.t(.brainRoleStateDefaultPrefix))
            }
        }
        if !menu.items.isEmpty { menu.addItem(.separator()) }
        menu.addItem(withTitle: L10n.t(.brainBtnNewRole), action: #selector(handleNewRole), keyEquivalent: "").target = self
        return menu
    }

    func actionsMenu() -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        func add(_ key: L10nKey, _ action: Selector, _ enabled: Bool = true) {
            let item = menu.addItem(withTitle: L10n.t(key), action: action, keyEquivalent: "")
            item.target = self
            item.isEnabled = enabled
        }
        add(.brainActionCopyRole, #selector(handleCopyRole), currentDraftRole != nil && !localUnsavedChanges)
        add(.brainBtnSetDefaultRole, #selector(handleUseAsDefault), currentDraftRole != nil)
        add(.brainBtnModelAndConn, #selector(handleToMcp))
        add(.agentContext, #selector(openContext))
        add(.wsFiles, #selector(openLocalFiles), listPayload?.roles.contains {
            $0.roleId == currentDraftRole?.roleId && !$0.archived
        } == true)
        menu.addItem(.separator())
        add(.brainBtnDeleteRole, #selector(handleArchiveRole), canArchive)
        return menu
    }

    @objc private func showMenu(_ sender: NSButton) {
        let menu = sender === picker ? agentMenu() : actionsMenu()
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: sender.isFlipped ? sender.bounds.height + 4 : -4), in: sender)
    }

    @objc private func chooseAgent(_ item: NSMenuItem) {
        guard let id = item.representedObject as? String, currentDraftRole?.roleId != id,
              let index = listPayload?.roles.firstIndex(where: { $0.roleId == id }) else { return }
        guard !localUnsavedChanges else {
            statusMessageLabel.stringValue = L10n.t(.brainSaveCurrentBeforeNew)
            return
        }
        statusMessageLabel.stringValue = ""
        loadSelectedRole(at: index)
    }

    @objc private func openContext() { selectTab(index: 5) }
    @objc private func openLocalFiles() { selectTab(index: 9) }

    @objc private func debugSkills() {
        let opening = currentTab != 6 || !agentPanel.debugOpen
        agentPanel.debugOpen = opening
        selectTab(index: 6)
    }

    private func setupUI() {
        dirtyLabel.font = .systemFont(ofSize: 12)
        dirtyLabel.textColor = Theme.Colors.textSecondary
        dirtyLabel.isHidden = true
        configureSecondaryButton(debugButton, title: L10n.t(.brainPageTabPreview), action: #selector(debugSkills))
        configureSecondaryButton(saveDraftButton, title: L10n.t(.brainBtnSaveDraft), action: #selector(handleSaveDraft))
        configurePrimaryButton(activateButton, title: L10n.t(.brainActionActivateConfig), action: #selector(handleActivate))
        setupPublicationPill()
        let avatar = agentIcon("bubble.left.and.bubble.right.fill", color: Theme.Colors.brand, size: 42)
        picker.isBordered = false
        picker.font = .systemFont(ofSize: 19, weight: .semibold)
        picker.title = L10n.t(.termPersona)
        picker.image = NSImage(systemSymbolName: "chevron.down", accessibilityDescription: nil)
        picker.image = picker.image?.withSymbolConfiguration(.init(pointSize: 11, weight: .semibold))
        picker.imagePosition = .imageTrailing
        picker.imageScaling = .scaleProportionallyDown
        picker.target = self
        picker.action = #selector(showMenu(_:))
        picker.toolTip = L10n.t(.brainRoleListTitle)
        picker.cell?.lineBreakMode = .byTruncatingTail
        picker.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let name = NSStackView(views: [picker, publicationPill])
        name.alignment = .centerY
        let meta = NSStackView(views: [accountLabel, ThemePageStyle.caption("·"), modeLabel])
        for field in [accountLabel, modeLabel] {
            field.font = .systemFont(ofSize: 12)
            field.textColor = Theme.Colors.textSecondary
            field.lineBreakMode = .byTruncatingMiddle
            field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        }
        let identity = NSStackView(views: [name, meta])
        identity.orientation = .vertical
        identity.alignment = .leading
        identity.spacing = 3
        let create = BrainSecondaryButton(title: L10n.t(.brainBtnNewRole), target: self, action: #selector(handleNewRole))
        let more = NSButton(image: NSImage(systemSymbolName: "ellipsis", accessibilityDescription: L10n.t(.agentMore)) ?? NSImage(), target: self, action: #selector(showMenu(_:)))
        more.isBordered = false
        more.toolTip = L10n.t(.agentMore)
        more.widthAnchor.constraint(equalToConstant: 32).isActive = true
        more.heightAnchor.constraint(equalToConstant: 32).isActive = true
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        let header = NSStackView(views: [avatar, identity, spacer, create, more])
        header.alignment = .centerY
        header.spacing = 12

        let tabs = tabsStack
        tabs.orientation = .horizontal
        tabs.spacing = 16
        tabs.alignment = .centerY
        tabs.translatesAutoresizingMaskIntoConstraints = true
        tabsDocument.translatesAutoresizingMaskIntoConstraints = true
        tabsDocument.addSubview(tabs)
        tabsScroll.translatesAutoresizingMaskIntoConstraints = false
        tabsScroll.drawsBackground = false
        tabsScroll.hasHorizontalScroller = true
        tabsScroll.hasVerticalScroller = false
        tabsScroll.autohidesScrollers = true
        tabsScroll.scrollerStyle = .overlay
        tabsScroll.borderType = .noBorder
        tabsScroll.horizontalScrollElasticity = .automatic
        tabsScroll.verticalScrollElasticity = .none
        tabsScroll.identifier = NSUserInterfaceItemIdentifier("brain.tabs")
        tabsScroll.documentView = tabsDocument
        let keys: [L10nKey] = [.brainPageTabRoleDefinition, .docMemory, .brainPageTabKnowledge, .agentSkills, .wsTab,
                               .brainPageTabTemplates, .brainPageTabBindings, .brainPageTabHistory, .agentContext, .wsFiles,
                               .learningTab]
        for (id, key) in zip(tabOrder, keys) {
            let tab = NSButton(title: L10n.t(key), target: self, action: #selector(pickTab(_:)))
            tab.isBordered = false
            tab.tag = id
            tab.identifier = NSUserInterfaceItemIdentifier("brain.tab.\(id)")
            tab.font = .systemFont(ofSize: 13, weight: .medium)
            tab.heightAnchor.constraint(equalToConstant: 39).isActive = true
            tab.cell?.lineBreakMode = .byTruncatingTail
            tab.setContentHuggingPriority(.required, for: .horizontal)
            tab.setContentCompressionResistancePriority(.required, for: .horizontal)
            tab.toolTip = tab.title
            let line = NSView()
            line.wantsLayer = true
            line.layer?.backgroundColor = Theme.Colors.brand.cgColor
            line.translatesAutoresizingMaskIntoConstraints = false
            tab.addSubview(line)
            NSLayoutConstraint.activate([
                line.leadingAnchor.constraint(equalTo: tab.leadingAnchor),
                line.trailingAnchor.constraint(equalTo: tab.trailingAnchor),
                line.bottomAnchor.constraint(equalTo: tab.bottomAnchor),
                line.heightAnchor.constraint(equalToConstant: 2)
            ])
            tabButtons.append(tab)
            tabs.addArrangedSubview(tab)
        }
        let notices = NSStackView(views: [statusMessageLabel, loadErrorLabel])
        notices.orientation = .vertical
        notices.alignment = .leading
        notices.spacing = 2
        for field in [statusMessageLabel, loadErrorLabel] {
            field.font = .systemFont(ofSize: 12)
            field.maximumNumberOfLines = 2
            field.isHidden = true

        }
        statusMessageLabel.textColor = Theme.Colors.textSecondary
        loadErrorLabel.textColor = .systemRed
        let rule = NSBox()
        rule.boxType = .separator
        for v in [header, tabsScroll, rule, notices, tabContainer] as [NSView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(v)
            v.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 26).isActive = true
            v.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -26).isActive = true
        }
        picker.widthAnchor.constraint(lessThanOrEqualTo: view.widthAnchor, multiplier: 0.38).isActive = true
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: view.topAnchor, constant: 18),
            tabsScroll.topAnchor.constraint(equalTo: header.bottomAnchor, constant: 14),
            tabsScroll.heightAnchor.constraint(equalToConstant: 39),
            rule.topAnchor.constraint(equalTo: tabsScroll.bottomAnchor),
            notices.topAnchor.constraint(equalTo: rule.bottomAnchor, constant: 8),
            tabContainer.topAnchor.constraint(equalTo: notices.bottomAnchor, constant: 10),
            tabContainer.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -16)
        ])
        setupTabViews()
        switchTab(index: 0)
    }

    @objc private func pickTab(_ sender: NSButton) { selectTab(index: sender.tag) }

    private func setupTabViews() {
        memoryPanel.onEditSharedDocument = { [weak self] in
            self?.switchTab(index: 0)
            self?.documentEditor.select(.memory)
        }
        // Tab 0: 定义
        setupDefinitionTab()
        // Tab 1: 知识
        // Tab 2: 话术
        setupTemplatesTab()
        // Tab 3: 绑定
        setupBindingsTab()
        // Tab 4: 历史版本
        setupVersionTab()
        // Tab 5: 试一试
        setupPreviewTab()
    }

    private func field(_ title: L10nKey, _ control: NSView) -> NSStackView {
        let label = ThemePageStyle.body(L10n.t(title))
        label.font = .systemFont(ofSize: 12, weight: .medium)
        let group = NSStackView(views: [label, agentInput(control)])
        group.orientation = .vertical
        group.alignment = .leading
        group.spacing = 7
        group.arrangedSubviews[1].widthAnchor.constraint(equalTo: group.widthAnchor).isActive = true
        return group
    }

    private func setupDefinitionTab() {
        definitionView.translatesAutoresizingMaskIntoConstraints = false
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false

        let first = field(.brainRoleNameFieldLabel, roleNameField)
        stack.spacing = 15
        stack.addArrangedSubview(first)
        modelPicker.onChange = { [weak self] in
            self?.localUnsavedChanges = true
            self?.statusMessageLabel.stringValue = ""
        }
        let label = ThemePageStyle.body(L10n.t(.navModel))
        label.font = .systemFont(ofSize: 12, weight: .medium)
        let modelRow = NSStackView(views: [label, modelPicker.row])
        modelRow.orientation = .vertical
        modelRow.alignment = .leading
        modelRow.spacing = 7
        modelPicker.row.widthAnchor.constraint(equalTo: modelRow.widthAnchor).isActive = true
        stack.addArrangedSubview(modelRow)
        documentEditor.onChange = { [weak self] in
            self?.localUnsavedChanges = true
            self?.statusMessageLabel.stringValue = ""
        }
        let docsHint = ThemePageStyle.caption(L10n.t(.docMigrationNotice))
        docsHint.maximumNumberOfLines = 2
        stack.addArrangedSubview(docsHint)
        stack.addArrangedSubview(documentEditor.view)
        for row in stack.arrangedSubviews { row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }

        definitionView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: definitionView.topAnchor),
            stack.leadingAnchor.constraint(equalTo: definitionView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: definitionView.trailingAnchor),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: definitionView.bottomAnchor)
        ])
    }

    private func setupTemplatesTab() {
        templatesView.translatesAutoresizingMaskIntoConstraints = false
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false

        stack.spacing = 16
        let fields: [(L10nKey, NSTextField)] = [(.uiBrain046, greetingField), (.uiBrain047, insufficientInfoField),
                                                (.uiBrain048, unreadableTypeField), (.uiBrain049, unreadableLargeField)]
        for (key, input) in fields {
            let row = field(key, input)
            stack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        }

        templatesView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: templatesView.topAnchor),
            stack.leadingAnchor.constraint(equalTo: templatesView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: templatesView.trailingAnchor),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: templatesView.bottomAnchor)
        ])
    }

    private func setupBindingsTab() {
        bindingsView.translatesAutoresizingMaskIntoConstraints = false
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false

        defaultRolePopup.widthAnchor.constraint(greaterThanOrEqualToConstant: 240).isActive = true
        defaultRolePopup.target = self
        defaultRolePopup.action = #selector(handleDefaultRoleChanged)

        defaultRoleHintLabel.font = NSFont.systemFont(ofSize: 12)
        defaultRoleHintLabel.textColor = Theme.Colors.textSecondary
        defaultRoleHintLabel.maximumNumberOfLines = 0
        defaultRoleHintLabel.lineBreakMode = .byWordWrapping

        let defaultRow = NSStackView(views: [NSTextField(labelWithString: L10n.t(.brainDefaultRoleLabel)), defaultRolePopup, defaultRoleHintLabel])
        defaultRow.alignment = .centerY
        defaultRow.spacing = 8
        stack.addArrangedSubview(defaultRow)

        // 覆盖规则管理框
        let ovBox = NSBox()
        ThemePageStyle.styleCard(ovBox)
        let ovTitle = ThemePageStyle.sectionTitle(L10n.t(.brainOverridesBoxTitle))
        let ovStack = NSStackView()
        ovStack.orientation = .vertical
        ovStack.alignment = .leading
        ovStack.spacing = 10

        ovStack.addArrangedSubview(ovTitle)

        // 覆盖规则表格
        overridesTableView.delegate = self
        overridesTableView.dataSource = self
        overridesTableView.headerView = NSTableHeaderView()
        overridesTableView.rowHeight = 28
        overridesTableView.columnAutoresizingStyle = .uniformColumnAutoresizingStyle

        let colContact = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_contact"))
        colContact.title = L10n.t(.brainColContactAllowlist)
        colContact.width = 160
        colContact.minWidth = 90

        let colKind = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_kind"))
        colKind.title = L10n.t(.brainColKind)
        colKind.width = 70
        colKind.minWidth = 45

        let colRole = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_role"))
        colRole.title = L10n.t(.brainColBoundRole)
        colRole.width = 140
        colRole.minWidth = 80

        let colRev = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_rev"))
        colRev.title = L10n.t(.diagVersion)
        colRev.width = 90
        colRev.minWidth = 50

        overridesTableView.addTableColumn(colContact)
        overridesTableView.addTableColumn(colKind)
        overridesTableView.addTableColumn(colRole)
        overridesTableView.addTableColumn(colRev)

        let scroll = overrideScroll
        scroll.documentView = overridesTableView
        scroll.hasVerticalScroller = true
        scroll.heightAnchor.constraint(equalToConstant: 120).isActive = true
        scroll.widthAnchor.constraint(greaterThanOrEqualToConstant: 320).isActive = true
        scroll.translatesAutoresizingMaskIntoConstraints = false

        ovStack.addArrangedSubview(scroll)

        // 表单输入区
        let contactLbl = NSTextField(labelWithString: L10n.t(.brainAllowlistContactLabel))
        contactLbl.font = NSFont.systemFont(ofSize: 12)
        contactLbl.widthAnchor.constraint(equalToConstant: 90).isActive = true
        overrideContactPopup.widthAnchor.constraint(greaterThanOrEqualToConstant: 260).isActive = true
        let rowContact = NSStackView(views: [contactLbl, overrideContactPopup])
        rowContact.alignment = .centerY
        rowContact.spacing = 8
        ovStack.addArrangedSubview(rowContact)

        let roleLbl = NSTextField(labelWithString: L10n.t(.uiBrain050))
        roleLbl.font = NSFont.systemFont(ofSize: 12)
        roleLbl.widthAnchor.constraint(equalToConstant: 90).isActive = true
        overrideRolePopup.widthAnchor.constraint(greaterThanOrEqualToConstant: 260).isActive = true
        let rowRole = NSStackView(views: [roleLbl, overrideRolePopup])
        rowRole.alignment = .centerY
        rowRole.spacing = 8
        ovStack.addArrangedSubview(rowRole)

        // 按钮行：添加(次要)、更新(次要)、删除(次要+红字)
        configureSecondaryButton(addOverrideButton, title: L10n.t(.brainAddOverride), action: #selector(handleAddOverride))
        configureSecondaryButton(updateOverrideButton, title: L10n.t(.brainBtnUpdateOverride), action: #selector(handleUpdateOverride))
        configureSecondaryButton(deleteOverrideButton, title: L10n.t(.brainBtnDeleteOverride), action: #selector(handleDeleteOverride), isDestructive: true)

        let btnRow = NSStackView(views: [
            addOverrideButton,
            updateOverrideButton,
            deleteOverrideButton
        ])
        btnRow.alignment = .centerY
        btnRow.spacing = 8
        ovStack.addArrangedSubview(btnRow)

        ovBox.setContent(ovStack, inset: 12)
        ovBox.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(ovBox)

        // The range tab uses the shared toolbar save slot.
        configureSecondaryButton(saveBindingsDraftButton, title: L10n.t(.brainBtnSaveBindingsDraft), action: #selector(handleSaveBindingsDraft))
        bindingsStatusLabel.font = NSFont.systemFont(ofSize: 11)
        bindingsStatusLabel.maximumNumberOfLines = 0
        bindingsStatusLabel.lineBreakMode = .byWordWrapping

        stack.addArrangedSubview(bindingsStatusLabel)

        bindingsView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: bindingsView.topAnchor, constant: 6),
            stack.leadingAnchor.constraint(equalTo: bindingsView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: bindingsView.trailingAnchor),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: bindingsView.bottomAnchor),
            ovBox.widthAnchor.constraint(equalTo: stack.widthAnchor)
        ])
    }

    private func setupVersionTab() {
        versionView.translatesAutoresizingMaskIntoConstraints = false
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false

        let intro = ThemePageStyle.caption(L10n.t(.uiBrain051))
        intro.toolTip = L10n.t(.uiBrain052)
        stack.addArrangedSubview(intro)

        // 1. 代次与版本历史（只读 brain-history）
        let tableBox = NSBox()
        ThemePageStyle.styleCard(tableBox)
        let tableTitle = ThemePageStyle.sectionTitle(L10n.t(.brainHistoryTableBoxTitle))
        let tableStack = NSStackView()
        tableStack.orientation = .vertical
        tableStack.alignment = .leading
        tableStack.spacing = 6
        tableStack.addArrangedSubview(tableTitle)

        historyStatusLabel.font = NSFont.systemFont(ofSize: 11)
        historyStatusLabel.textColor = Theme.Colors.textSecondary
        historyStatusLabel.maximumNumberOfLines = 0
        historyStatusLabel.lineBreakMode = .byWordWrapping
        tableStack.addArrangedSubview(historyStatusLabel)

        historyTable.delegate = self
        historyTable.dataSource = self
        historyTable.headerView = NSTableHeaderView()
        historyTable.rowHeight = 24
        historyTable.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
        historyTable.setAccessibilityLabel(L10n.t(.brainHistoryTableBoxTitle))

        let colGen = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_gen"))
        colGen.title = L10n.t(.brainColGen)
        colGen.width = 60
        let colAt = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_at"))
        colAt.title = L10n.t(.diagTime)
        colAt.width = 110
        let colOp = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_op"))
        colOp.title = L10n.t(.uiBrain057)
        colOp.width = 95
        let colRev = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_rev"))
        colRev.title = L10n.t(.brainDefaultRoleLabel)
        colRev.width = 130
        let colStatus = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("col_status"))
        colStatus.title = L10n.t(.brainColStatus)
        colStatus.width = 110

        historyTable.addTableColumn(colGen)
        historyTable.addTableColumn(colAt)
        historyTable.addTableColumn(colOp)
        historyTable.addTableColumn(colRev)
        historyTable.addTableColumn(colStatus)

        let scroll = NSScrollView()
        scroll.documentView = historyTable
        scroll.hasHorizontalScroller = true
        scroll.autohidesScrollers = true
        scroll.hasVerticalScroller = true
        scroll.heightAnchor.constraint(equalToConstant: 120).isActive = true
        scroll.translatesAutoresizingMaskIntoConstraints = false

        historyEmptyLabel.translatesAutoresizingMaskIntoConstraints = false
        historyEmptyLabel.font = NSFont.systemFont(ofSize: 12)
        historyEmptyLabel.textColor = Theme.Colors.textSecondary
        historyEmptyLabel.alignment = .center
        historyEmptyLabel.stringValue = L10n.t(.uiBrain044)
        historyEmptyLabel.isHidden = true
        scroll.addSubview(historyEmptyLabel)

        NSLayoutConstraint.activate([
            historyEmptyLabel.centerXAnchor.constraint(equalTo: scroll.centerXAnchor),
            historyEmptyLabel.centerYAnchor.constraint(equalTo: scroll.centerYAnchor),
            historyEmptyLabel.widthAnchor.constraint(lessThanOrEqualTo: scroll.widthAnchor, constant: -20)
        ])

        tableStack.addArrangedSubview(scroll)
        scroll.widthAnchor.constraint(equalTo: tableStack.widthAnchor).isActive = true

        historyDetailNoticeLabel.font = NSFont.systemFont(ofSize: 11)
        historyDetailNoticeLabel.textColor = Theme.Colors.textSecondary
        historyDetailNoticeLabel.maximumNumberOfLines = 0
        historyDetailNoticeLabel.lineBreakMode = .byWordWrapping
        tableStack.addArrangedSubview(historyDetailNoticeLabel)

        tableBox.setContent(tableStack, inset: 12)
        stack.addArrangedSubview(tableBox)

        // 2. 版本差异对比
        let diffBox = NSBox()
        ThemePageStyle.styleCard(diffBox)
        let diffTitle = ThemePageStyle.sectionTitle(L10n.t(.brainDiffBoxTitle))
        let diffStack = NSStackView()
        diffStack.orientation = .vertical
        diffStack.alignment = .leading
        diffStack.spacing = 8
        diffStack.addArrangedSubview(diffTitle)

        configureSecondaryButton(runDiffButton, title: L10n.t(.brainBtnDiff), action: #selector(handleRunDiff))

        let diffRow = NSStackView(views: [
            NSTextField(labelWithString: L10n.t(.brainDiffLabelVerA)),
            diffVerAPopup,
            NSTextField(labelWithString: L10n.t(.brainDiffLabelVerB)),
            diffVerBPopup,
            runDiffButton
        ])
        diffRow.alignment = .centerY
        diffRow.spacing = 8
        diffVerAPopup.widthAnchor.constraint(equalToConstant: 130).isActive = true
        diffVerBPopup.widthAnchor.constraint(equalToConstant: 130).isActive = true
        diffStack.addArrangedSubview(diffRow)

        let diffScroll = NSScrollView()
        diffScroll.hasVerticalScroller = true
        diffTextView.isEditable = false
        diffTextView.font = NSFont.userFixedPitchFont(ofSize: 11)
        diffScroll.documentView = diffTextView
        diffScroll.heightAnchor.constraint(equalToConstant: 100).isActive = true
        diffScroll.translatesAutoresizingMaskIntoConstraints = false
        diffStack.addArrangedSubview(diffScroll)
        diffScroll.widthAnchor.constraint(equalTo: diffStack.widthAnchor).isActive = true
        diffBox.setContent(diffStack, inset: 12)
        stack.addArrangedSubview(diffBox)

        // 3. 回滚到历史版本（二次确认）
        let rollbackBox = NSBox()
        ThemePageStyle.styleCard(rollbackBox)
        let rollbackTitle = ThemePageStyle.sectionTitle(L10n.t(.uiBrain059))
        let rbStack = NSStackView()
        rbStack.orientation = .vertical
        rbStack.alignment = .leading
        rbStack.spacing = 8
        rbStack.addArrangedSubview(rollbackTitle)

        rollbackPicker.widthAnchor.constraint(equalToConstant: 160).isActive = true
        configureSecondaryButton(rollbackToVersionButton, title: L10n.t(.brainBtnRollbackSelected), action: #selector(handleRollbackToSelected), isDestructive: true)
        configureSecondaryButton(rollbackButton, title: L10n.t(.brainBtnRollbackConfig), action: #selector(handleRollback))

        let rbRow = NSStackView(views: [
            NSTextField(labelWithString: L10n.t(.brainRollbackTargetGenLabel)),
            rollbackPicker,
            rollbackToVersionButton,
            rollbackButton
        ])
        rbRow.alignment = .centerY
        rbRow.spacing = 8
        rbStack.addArrangedSubview(rbRow)
        rollbackBox.setContent(rbStack, inset: 12)
        stack.addArrangedSubview(rollbackBox)

        versionView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: versionView.topAnchor),
            stack.leadingAnchor.constraint(equalTo: versionView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: versionView.trailingAnchor),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: versionView.bottomAnchor),
            intro.widthAnchor.constraint(equalTo: stack.widthAnchor),
            tableBox.widthAnchor.constraint(equalTo: stack.widthAnchor),
            diffBox.widthAnchor.constraint(equalTo: stack.widthAnchor),
            rollbackBox.widthAnchor.constraint(equalTo: stack.widthAnchor)
        ])
    }

    private func setupPreviewTab() {
        previewView.translatesAutoresizingMaskIntoConstraints = false
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false

        let notice = NSTextField(wrappingLabelWithString: L10n.t(.uiBrain060))
        notice.font = ThemePageStyle.bodyFont
        notice.textColor = Theme.Colors.textSecondary
        notice.maximumNumberOfLines = 0
        notice.lineBreakMode = .byWordWrapping
        stack.addArrangedSubview(notice)

        previewChatKindPopup.addItems(withTitles: [L10n.t(.brainChatKindPrivateOption), L10n.t(.brainChatKindGroupOption)])
        previewInputField.placeholderString = L10n.t(.uiBrain061)
        let inputRow = NSStackView(views: [
            NSTextField(labelWithString: L10n.t(.uiBrain062)),
            agentInput(previewInputField)
        ])
        inputRow.distribution = .fill
        previewInputField.setContentHuggingPriority(.defaultLow, for: .horizontal)
        configurePrimaryButton(runPreviewButton, title: L10n.t(.brainAssemblePreview), action: #selector(handleRunPreview))
        stack.addArrangedSubview(inputRow)
        inputRow.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        let previewActions = NSStackView(views: [previewChatKindPopup, runPreviewButton])
        previewActions.spacing = 10
        stack.addArrangedSubview(previewActions)

        stack.addArrangedSubview(NSTextField(labelWithString: L10n.t(.uiBrain063)))
        let resScroll = NSScrollView()
        resScroll.hasVerticalScroller = true
        previewResultTextView.isEditable = false
        previewResultTextView.textContainerInset = NSSize(width: 6, height: 8)
        previewResultTextView.font = NSFont.userFixedPitchFont(ofSize: 11)
        resScroll.documentView = previewResultTextView
        resScroll.heightAnchor.constraint(equalToConstant: 240).isActive = true
        resScroll.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(resScroll)
        resScroll.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true

        previewView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: previewView.topAnchor),
            stack.leadingAnchor.constraint(equalTo: previewView.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: previewView.trailingAnchor),
            stack.bottomAnchor.constraint(lessThanOrEqualTo: previewView.bottomAnchor)
        ])
    }

    private func switchTab(index: Int) {
        if currentTab == 1 && index != 1 { knowledgePanel.bind(account: nil, role: nil) }
        currentTab = index
        saveBindingsDraftButton.isHidden = index != 3
        saveDraftButton.isHidden = index == 3
        saveBindingsDraftButton.keyEquivalent = index == 3 ? "s" : ""
        saveDraftButton.keyEquivalent = index == 3 ? "" : "s"
        for tab in tabButtons {
            let chosen = tab.tag == index
            tab.isHidden = (tab.tag == 5 || tab.tag == 9) && !chosen
            tab.contentTintColor = chosen ? Theme.Colors.brand : Theme.Colors.textSecondary
            tab.attributedTitle = NSAttributedString(string: tab.title, attributes: [
                .font: NSFont.systemFont(ofSize: 13, weight: chosen ? .semibold : .regular),
                .foregroundColor: chosen ? Theme.Colors.brand : Theme.Colors.textSecondary
            ])
            tab.subviews.first?.isHidden = !chosen
            tab.setAccessibilityValue(chosen ? 1 : 0)
        }
        tabContainer.subviews.forEach { $0.removeFromSuperview() }
        let targetView: NSView
        switch index {
        case 0: targetView = definitionView
        case 1:
            bindKnowledge()
            targetView = knowledgePanel.view
        case 2: targetView = templatesView
        case 3: targetView = bindingsView
        case 4: targetView = versionView
        case 5: targetView = previewView
        case 6:
            agentPanel.wide = tabContainer.bounds.width >= 695
            targetView = agentPanel.view
        case 7:
            targetView = memoryPanel.view
            memoryPanel.refresh()
        case 8, 9:
            workspacePanel.show(index == 8 ? .directories : .files)
            targetView = workspacePanel.view
        case 10:
            learningPanel.updateContacts(allowlistContacts, status: allowlistContactsStatus)
            targetView = learningPanel.view
            learningPanel.refresh()
        default: targetView = definitionView
        }
        let scroll = NSScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = false
        scroll.drawsBackground = false
        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(targetView)
        scroll.documentView = document
        tabContainer.addSubview(scroll)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: tabContainer.topAnchor),
            scroll.leadingAnchor.constraint(equalTo: tabContainer.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: tabContainer.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: tabContainer.bottomAnchor),
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            targetView.topAnchor.constraint(equalTo: document.topAnchor),
            targetView.leadingAnchor.constraint(equalTo: document.leadingAnchor),
            targetView.trailingAnchor.constraint(equalTo: document.trailingAnchor),
            targetView.bottomAnchor.constraint(equalTo: document.bottomAnchor)
        ])
        updateTabsLayout(scrollToSelection: true)
    }

    /// 标签栏是 frame 布局的横向滚动文档：视口内放不下时按标签实际宽度撑开 documentView，
    /// 并把当前选中标签滚入可视区；窄窗口只滚动标签栏，不影响下方正文。
    private func updateTabsLayout(scrollToSelection: Bool) {
        let fallbackWidth = max(0, view.bounds.width - 52)
        let measuredWidth = max(tabsScroll.contentView.bounds.width, tabsScroll.bounds.width)
        let viewportWidth = measuredWidth > 0 ? measuredWidth : fallbackWidth
        let height = max(39, tabsScroll.contentSize.height)
        // 逐项累加可见标签的固有宽度，避免 NSStackView.fittingSize 受上一次被压缩的 frame 影响，
        // 使英文等长文案在窄窗口下保持完整文字并交给滚动容器展示，而不是把首个标签压成「R…」。
        let visibleTabs = tabButtons.filter { !$0.isHidden }
        let gaps = tabsStack.spacing * CGFloat(max(0, visibleTabs.count - 1))
        let intrinsicWidth = visibleTabs.reduce(CGFloat(0)) { $0 + ceil($1.intrinsicContentSize.width) } + gaps
        let neededWidth = max(1, intrinsicWidth)
        let docWidth = max(viewportWidth, neededWidth)
        if abs(tabsDocument.frame.width - docWidth) > 0.5 || abs(tabsDocument.frame.height - height) > 0.5 {
            tabsDocument.frame = NSRect(x: 0, y: 0, width: docWidth, height: height)
        }
        if abs(tabsStack.frame.width - neededWidth) > 0.5 || abs(tabsStack.frame.height - height) > 0.5 {
            tabsStack.frame = NSRect(x: 0, y: 0, width: neededWidth, height: height)
        }
        tabsStack.needsLayout = true
        tabsStack.layoutSubtreeIfNeeded()
        guard scrollToSelection,
              let selected = tabButtons.first(where: { $0.tag == currentTab && !$0.isHidden }) else { return }
        let frameInDocument = selected.convert(selected.bounds, to: tabsDocument)
        let clipView = tabsScroll.contentView
        let visible = clipView.bounds
        let padding: CGFloat = 8
        let maxOriginX = max(0, docWidth - viewportWidth)
        var targetX = visible.origin.x
        if frameInDocument.minX < visible.minX + padding {
            targetX = max(0, frameInDocument.minX - padding)
        } else if frameInDocument.maxX > visible.maxX - padding {
            targetX = min(maxOriginX, frameInDocument.maxX - viewportWidth + padding)
        }
        targetX = min(max(0, targetX), maxOriginX)
        if abs(targetX - visible.origin.x) > 0.5 {
            clipView.scroll(to: NSPoint(x: targetX, y: 0))
            tabsScroll.reflectScrolledClipView(clipView)
        }
    }

    @objc private func handleToMcp() {
        // 跳转到 MCP 页面
        if let shell = view.window?.contentViewController as? ShellViewController {
            shell.selectPage(id: "mcp")
        }
    }

    public func reloadBrainData() {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                var payload = try self.client.fetchList()
                let hasStoredRoles = !payload.roles.isEmpty
                payload.roles.removeAll { $0.archived }
                DispatchQueue.main.async {
                    self.hasStoredRoles = hasStoredRoles
                    self.replaceRoleList(payload)
                }
            } catch {
                DispatchQueue.main.async {
                    self.loadErrorLabel.stringValue = L10n.t(.uiBrain064, String(describing: error.localizedDescription))
                }
            }
        }
        loadHistory()
    }

    /// 只读加载版本历史；任何失败都落到界面状态，不抛到主线程之外。
    /// 用令牌丢弃过期响应，避免回滚后旧请求覆盖新状态。
    private func loadHistory() {
        let token = UUID()
        historyLoadToken = token
        historyStatusLabel.textColor = .secondaryLabelColor
        historyStatusLabel.stringValue = L10n.t(.uiBrain065)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                let payload = try self.client.fetchHistory()
                DispatchQueue.main.async {
                    guard self.historyLoadToken == token else { return }
                    self.updateHistoryUI(payload, error: nil)
                }
            } catch {
                DispatchQueue.main.async {
                    guard self.historyLoadToken == token else { return }
                    self.updateHistoryUI(nil, error: error.localizedDescription)
                }
            }
        }
    }

    private func updateHistoryUI(_ payload: BrainHistoryPayload?, error: String?) {
        guard let payload = payload else {
            historyGenerations = []
            historyVersions = []
            historyTable.reloadData()
            historyEmptyLabel.stringValue = L10n.t(.brainPageHistoryUnavailable)
            historyEmptyLabel.isHidden = false
            historyDetailNoticeLabel.stringValue = ""
            diffVerAPopup.removeAllItems()
            diffVerBPopup.removeAllItems()
            rollbackPicker.removeAllItems()
            diffTextView.string = ""
            historyStatusLabel.textColor = .systemRed
            historyStatusLabel.stringValue = L10n.t(.uiResidualHistoryUnavailableFmt, String(describing: error ?? L10n.t(.uiResidualUnknownReason)))
            return
        }

        historyGenerations = (payload.generations ?? []).sorted { $0.generation > $1.generation }
        historyVersions = payload.versions ?? []
        historyTable.reloadData()
        historyEmptyLabel.isHidden = !historyGenerations.isEmpty
        if historyGenerations.isEmpty {
            historyEmptyLabel.stringValue = L10n.t(.uiBrain066)
        }

        historyStatusLabel.textColor = .secondaryLabelColor
        let currentGenText = payload.generation.map { L10n.t(.brainGenOrdinalFmt, String(describing: $0)) } ?? L10n.t(.statusUnknown)
        var status = L10n.t(.uiBrain067, String(describing: currentGenText), String(describing: historyGenerations.count), String(describing: historyVersions.count))
        if let scope = payload.historyScope, !scope.isEmpty {
            status += L10n.t(.uiBrain068, String(describing: scope))
        }
        historyStatusLabel.stringValue = status

        diffVerAPopup.removeAllItems()
        diffVerBPopup.removeAllItems()
        rollbackPicker.removeAllItems()

        for version in historyVersions {
            var title = BrainPageLogic.humanFriendlyRevision(version.revisionId, isDraft: version.isDraft == true)
            if version.isActive == true { title += L10n.t(.brainVerRunningSuffix) }
            if version.isDraft == true { title += L10n.t(.brainVerDraftSuffix) }
            diffVerAPopup.addItem(withTitle: title)
            diffVerAPopup.lastItem?.representedObject = version.revisionId
            diffVerBPopup.addItem(withTitle: title)
            diffVerBPopup.lastItem?.representedObject = version.revisionId
        }
        if diffVerBPopup.numberOfItems > 1 { diffVerBPopup.selectItem(at: 1) }
        diffTextView.string = diffVerAPopup.numberOfItems > 0 ? L10n.t(.uiBrain069) : L10n.t(.uiBrain070)

        for generation in historyGenerations {
            var title = L10n.t(.brainGenOrdinalFmt, String(describing: generation.generation))
            if let current = payload.generation, current == generation.generation { title += L10n.t(.brainGenCurrentSuffix) }
            rollbackPicker.addItem(withTitle: title)
            rollbackPicker.lastItem?.representedObject = generation.generation
        }
        if let current = payload.generation, let index = historyGenerations.firstIndex(where: { $0.generation == current }) {
            rollbackPicker.selectItem(at: index)
        } else if rollbackPicker.numberOfItems > 0 {
            rollbackPicker.selectItem(at: 0)
        }
        historyDetailNoticeLabel.stringValue = ""
    }

    private func updateUIWithList(_ payload: BrainListPayload) {
        accountLabel.stringValue = L10n.t(.brainCurrentAccountFmt, String(describing: payload.accountId ?? L10n.t(.uiResidualUnknown)))
        if let summary = payload.modelSummary {
            modeLabel.stringValue = L10n.t(summary.mode == "builtin" ? .uiResidualBuiltinBrain : .agentExternal)
        } else {
            modeLabel.stringValue = L10n.t(.brainReplyModeLoading)
        }
        loadErrorLabel.stringValue = ""

        updateBindingsUI()
        if localUnsavedChanges && preferredRoleId == nil {
            selectedRoleIndex = displayedRoles.firstIndex { $0.roleId == currentDraftRole?.roleId } ?? -1
            return
        }
        if !payload.roles.isEmpty {
            let saved = selectionKey(payload.accountId).flatMap { UserDefaults.standard.string(forKey: $0) }
            let choices = [preferredRoleId, currentDraftRole?.roleId, saved, payload.active?.defaultRef?.roleId]
            let index = choices.compactMap { $0 }.compactMap { id in
                payload.roles.firstIndex { $0.roleId == id && !$0.archived }
            }.first ?? 0
            preferredRoleId = nil
            loadSelectedRole(at: index)
        } else {
            if currentDraftRole == nil && !hasStoredRoles { handleAddDefaultRole() }
            selectLocalDraft()
        }
    }

    private func updateBindingsUI() {
        guard let payload = listPayload else { return }
        defaultRolePopup.removeAllItems()

        let placeholderTitle = L10n.t(.brainSelectDefaultRolePlaceholder)
        defaultRolePopup.addItem(withTitle: placeholderTitle)
        defaultRolePopup.item(at: 0)?.representedObject = nil

        for role in payload.roles {
            let title = role.name
            defaultRolePopup.addItem(withTitle: title)
            defaultRolePopup.lastItem?.representedObject = role.roleId
        }

        if !hasUnsavedBindingsChanges {
            currentDraftBindings = payload.draft ?? payload.active ?? BrainBindingSet(defaultRef: nil, overrides: [])
        }

        if let defaultRoleId = currentDraftBindings.defaultRef?.roleId {
            var found = false
            for (index, item) in defaultRolePopup.itemArray.enumerated() {
                if (item.representedObject as? String) == defaultRoleId {
                    defaultRolePopup.selectItem(at: index)
                    found = true
                    break
                }
            }
            if !found {
                defaultRolePopup.selectItem(at: 0)
                defaultRoleHintLabel.stringValue = L10n.t(.brainDefaultRoleUnsetNotice)
            } else {
                defaultRoleHintLabel.stringValue = ""
            }
        } else {
            defaultRolePopup.selectItem(at: 0)
            defaultRoleHintLabel.stringValue = L10n.t(.brainDefaultRoleUnsetNotice)
        }

        overrideRolePopup.removeAllItems()
        for role in payload.roles {
            let title = role.name
            overrideRolePopup.addItem(withTitle: title)
            overrideRolePopup.lastItem?.representedObject = role.roleId
        }

        // 白名单联系人来源状态处理（由核心只读投影权威提供，绝不在前端凭 recipient 造 ID 或用已有 override 扩权）
        self.allowlistContacts = payload.allowlistContacts
        self.allowlistContactsStatus = payload.allowlistContactsStatus
        self.allowlistContactsError = payload.allowlistContactsError
        learningPanel.updateContacts(allowlistContacts, status: allowlistContactsStatus)

        overrideContactPopup.removeAllItems()
        if allowlistContactsStatus == "unavailable" {
            // 来源不可用：必须禁用新增/编辑表单，不得拿既有覆盖扩权
            overrideContactPopup.isEnabled = false
            overrideRolePopup.isEnabled = false
            addOverrideButton.isEnabled = false
            updateOverrideButton.isEnabled = false
            deleteOverrideButton.isEnabled = !currentDraftBindings.overrides.isEmpty
            let errText = allowlistContactsError ?? L10n.t(.brainNotReady)
            bindingsStatusLabel.stringValue = L10n.t(.brainAllowlistUnavailableFmt, String(describing: errText))
            bindingsStatusLabel.textColor = .systemRed
        } else {
            // ready 状态：下拉只显示「名字 · 群聊/私聊」，不显示内部 ID
            for c in allowlistContacts {
                let kindStr = c.chatKind == "group" ? L10n.t(.kindGroup) : L10n.t(.kindPrivate)
                let title = "\(c.displayName) · \(kindStr)"
                overrideContactPopup.addItem(withTitle: title)
                overrideContactPopup.lastItem?.representedObject = c.contactId
            }
            if allowlistContacts.isEmpty {
                overrideContactPopup.isEnabled = false
                overrideRolePopup.isEnabled = false
                addOverrideButton.isEnabled = false
                updateOverrideButton.isEnabled = false
                deleteOverrideButton.isEnabled = !currentDraftBindings.overrides.isEmpty
                if !hasUnsavedBindingsChanges {
                    bindingsStatusLabel.stringValue = L10n.t(.brainNoAllowlistContactsNotice)
                    bindingsStatusLabel.textColor = .secondaryLabelColor
                }
            } else {
                overrideContactPopup.isEnabled = true
                overrideRolePopup.isEnabled = true
                addOverrideButton.isEnabled = true
                updateOverrideButton.isEnabled = true
                deleteOverrideButton.isEnabled = true
                if !hasUnsavedBindingsChanges {
                    bindingsStatusLabel.stringValue = ""
                }
            }
        }

        updateOverridesListUI()
    }

    private func updateOverridesListUI() {
        overridesTableView.reloadData()
        let hasOverrides = !currentDraftBindings.overrides.isEmpty
        overrideScroll.isHidden = !hasOverrides
        updateOverrideButton.isHidden = !hasOverrides
        deleteOverrideButton.isHidden = !hasOverrides
        if allowlistContactsStatus == "unavailable" || allowlistContacts.isEmpty {
            deleteOverrideButton.isEnabled = !currentDraftBindings.overrides.isEmpty
        }
    }

    // MARK: - Bindings Form Actions & Fixtures

    public func setAllowlistContacts(_ contacts: [BrainAllowlistContact], status: String = "ready", error: String? = nil) {
        self.allowlistContacts = contacts
        self.allowlistContactsStatus = status
        self.allowlistContactsError = error
        if let p = listPayload {
            var copy = p
            copy.allowlistContacts = contacts
            copy.allowlistContactsStatus = status
            copy.allowlistContactsError = error
            self.listPayload = copy
        }
        updateBindingsUI()
    }

    public func addOverrideDraft(contact: BrainAllowlistContact, roleId: String, revisionId: String) {
        guard allowlistContactsStatus != "unavailable" else { return }
        let res = BrainPageLogic.addOverride(to: currentDraftBindings, contact: contact, roleId: roleId, revisionId: revisionId, allowlist: allowlistContacts)
        if case .success(let b) = res {
            currentDraftBindings = b
            hasUnsavedBindingsChanges = true
            updateOverridesListUI()
        }
    }

    public func updateOverrideDraft(contactId: String, roleId: String, revisionId: String) {
        guard allowlistContactsStatus != "unavailable" else { return }
        let res = BrainPageLogic.updateOverride(in: currentDraftBindings, contactId: contactId, newRoleId: roleId, newRevisionId: revisionId)
        if case .success(let b) = res {
            currentDraftBindings = b
            hasUnsavedBindingsChanges = true
            updateOverridesListUI()
        }
    }

    public func deleteOverrideDraft(contactId: String) {
        currentDraftBindings = BrainPageLogic.deleteOverride(from: currentDraftBindings, contactId: contactId)
        hasUnsavedBindingsChanges = true
        updateOverridesListUI()
    }

    public func selectDefaultRoleDraft(roleId: String) {
        guard let payload = listPayload, let role = payload.roles.first(where: { $0.roleId == roleId }) else { return }
        currentDraftBindings = BrainPageLogic.setDefaultRole(in: currentDraftBindings, roleId: roleId, revisionId: role.draftRevisionId)
        hasUnsavedBindingsChanges = true
        updateBindingsUI()
    }

    public func setBindingsConflictFixture(message: String) {
        bindingsStatusLabel.stringValue = message
        bindingsStatusLabel.textColor = .systemRed
    }

    @objc private func handleDefaultRoleChanged() {
        if defaultRolePopup.indexOfSelectedItem == 0 {
            currentDraftBindings.defaultRef = nil
            hasUnsavedBindingsChanges = true
            defaultRoleHintLabel.stringValue = L10n.t(.brainDefaultRoleUnsetNotice)
            updateOverridesListUI()
            return
        }
        guard let selectedRoleId = defaultRolePopup.selectedItem?.representedObject as? String,
              let payload = listPayload,
              let roleEntry = payload.roles.first(where: { $0.roleId == selectedRoleId }) else { return }
        let rev = roleEntry.draftRevisionId
        currentDraftBindings = BrainPageLogic.setDefaultRole(in: currentDraftBindings, roleId: selectedRoleId, revisionId: rev)
        hasUnsavedBindingsChanges = true
        defaultRoleHintLabel.stringValue = ""
        bindingsStatusLabel.stringValue = L10n.t(.brainDefaultRoleDraftSelectedFmt, String(describing: roleEntry.name))
        bindingsStatusLabel.textColor = .labelColor
        updateOverridesListUI()
    }

    private func selectedAllowlistContactFromPopup() -> BrainAllowlistContact? {
        guard let contactId = overrideContactPopup.selectedItem?.representedObject as? String else {
            return nil
        }
        return allowlistContacts.first(where: { $0.contactId == contactId })
    }

    private func selectedRoleRefFromOverridePopup() -> BrainRoleRef? {
        guard let roleId = overrideRolePopup.selectedItem?.representedObject as? String,
              let payload = listPayload,
              let role = payload.roles.first(where: { $0.roleId == roleId }) else {
            return nil
        }
        return BrainRoleRef(roleId: roleId, revisionId: role.draftRevisionId)
    }

    @objc private func handleAddOverride() {
        guard let contact = selectedAllowlistContactFromPopup() else {
            bindingsStatusLabel.stringValue = L10n.t(.brainAddOverrideErrContact)
            bindingsStatusLabel.textColor = .systemRed
            return
        }
        guard let roleRef = selectedRoleRefFromOverridePopup() else {
            bindingsStatusLabel.stringValue = L10n.t(.brainAddOverrideErrRole)
            bindingsStatusLabel.textColor = .systemRed
            return
        }
        let res = BrainPageLogic.addOverride(
            to: currentDraftBindings,
            contact: contact,
            roleId: roleRef.roleId,
            revisionId: roleRef.revisionId,
            allowlist: allowlistContacts
        )
        switch res {
        case .success(let newBindings):
            currentDraftBindings = newBindings
            hasUnsavedBindingsChanges = true
            bindingsStatusLabel.stringValue = L10n.t(.brainOverrideDraftAddedFmt, String(describing: contact.displayName))
            bindingsStatusLabel.textColor = .labelColor
            updateOverridesListUI()
        case .failure(let err):
            switch err {
            case .duplicateContact:
                bindingsStatusLabel.stringValue = L10n.t(.brainAddOverrideErrExistsFmt, String(describing: contact.displayName))
            case .notInAllowlist:
                bindingsStatusLabel.stringValue = L10n.t(.brainAddOverrideErrMustAllowlist)
            default:
                bindingsStatusLabel.stringValue = L10n.t(.brainAddOverrideErrGeneral)
            }
            bindingsStatusLabel.textColor = .systemRed
        }
    }

    @objc private func handleUpdateOverride() {
        guard let contact = selectedAllowlistContactFromPopup() else {
            bindingsStatusLabel.stringValue = L10n.t(.brainUpdateOverrideErrContact)
            bindingsStatusLabel.textColor = .systemRed
            return
        }
        guard let roleRef = selectedRoleRefFromOverridePopup() else {
            bindingsStatusLabel.stringValue = L10n.t(.brainUpdateOverrideErrRole)
            bindingsStatusLabel.textColor = .systemRed
            return
        }
        let res = BrainPageLogic.updateOverride(
            in: currentDraftBindings,
            contactId: contact.contactId,
            newRoleId: roleRef.roleId,
            newRevisionId: roleRef.revisionId
        )
        switch res {
        case .success(let newBindings):
            currentDraftBindings = newBindings
            hasUnsavedBindingsChanges = true
            bindingsStatusLabel.stringValue = L10n.t(.brainOverrideDraftUpdatedFmt, String(describing: contact.displayName))
            bindingsStatusLabel.textColor = .labelColor
            updateOverridesListUI()
        case .failure:
            bindingsStatusLabel.stringValue = L10n.t(.brainOverrideNotFoundForUpdate)
            bindingsStatusLabel.textColor = .systemRed
        }
    }

    @objc private func handleDeleteOverride() {
        let contactIdToDelete: String?
        if let contact = selectedAllowlistContactFromPopup() {
            contactIdToDelete = contact.contactId
        } else {
            let row = overridesTableView.selectedRow
            if row >= 0 && row < currentDraftBindings.overrides.count {
                contactIdToDelete = currentDraftBindings.overrides[row].contactId
            } else {
                contactIdToDelete = nil
            }
        }
        guard let cid = contactIdToDelete else {
            bindingsStatusLabel.stringValue = L10n.t(.brainDeleteOverrideErrSelect)
            bindingsStatusLabel.textColor = .systemRed
            return
        }
        currentDraftBindings = BrainPageLogic.deleteOverride(from: currentDraftBindings, contactId: cid)
        hasUnsavedBindingsChanges = true
        bindingsStatusLabel.stringValue = L10n.t(.brainOverrideDeletedDraftFmt, String(describing: cid))
        bindingsStatusLabel.textColor = .labelColor
        updateOverridesListUI()
    }

    @objc private func handleSaveBindingsDraft() {
        guard let payload = listPayload else { return }
        guard !localUnsavedChanges else {
            selectTab(index: 0)
            statusMessageLabel.stringValue = L10n.t(.brainPageSaveDraftFirstNotice)
            return
        }
        currentSaveToken += 1
        let token = currentSaveToken

        saveBindingsDraftButton.isEnabled = false
        addOverrideButton.isEnabled = false
        updateOverrideButton.isEnabled = false
        deleteOverrideButton.isEnabled = false

        bindingsStatusLabel.stringValue = L10n.t(.brainSavingBindingsDraft)
        bindingsStatusLabel.textColor = .labelColor
        let gen = payload.generation
        let draft = currentDraftBindings
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                _ = try self.client.saveBindings(draft: draft, expectedGeneration: gen)
                DispatchQueue.main.async {
                    defer { self.onSaveBindingsFinished?() }
                    guard self.currentSaveToken == token else { return }
                    self.saveBindingsDraftButton.isEnabled = true
                    self.addOverrideButton.isEnabled = (self.allowlistContactsStatus == "ready" && !self.allowlistContacts.isEmpty)
                    self.updateOverrideButton.isEnabled = (self.allowlistContactsStatus == "ready" && !self.allowlistContacts.isEmpty)
                    self.deleteOverrideButton.isEnabled = true
                    self.hasUnsavedBindingsChanges = false
                    self.bindingsStatusLabel.stringValue = L10n.t(.brainBindingsDraftSavedSuccess)
                    self.bindingsStatusLabel.textColor = .systemGreen
                    self.reloadBrainData()
                }
            } catch {
                DispatchQueue.main.async {
                    defer { self.onSaveBindingsFinished?() }
                    guard self.currentSaveToken == token else { return }
                    self.saveBindingsDraftButton.isEnabled = true
                    self.addOverrideButton.isEnabled = (self.allowlistContactsStatus == "ready" && !self.allowlistContacts.isEmpty)
                    self.updateOverrideButton.isEnabled = (self.allowlistContactsStatus == "ready" && !self.allowlistContacts.isEmpty)
                    self.deleteOverrideButton.isEnabled = true
                    let handled = BrainPageLogic.handleBindingsConflict(
                        localDraft: draft,
                        error: BrainControlError(code: "conflict", message: error.localizedDescription)
                    )
                    self.currentDraftBindings = handled.preservedBindings
                    self.bindingsStatusLabel.stringValue = handled.errorMessage
                    self.bindingsStatusLabel.textColor = .systemRed
                    self.updateOverridesListUI()
                }
            }
        }
    }

    private var displayedRoles: [BrainRoleEntry] {
        var roles = listPayload?.roles ?? []
        if let role = currentDraftRole, !roles.contains(where: { $0.roleId == role.roleId }) {
            roles.append(BrainRoleEntry(roleId: role.roleId, draftRevisionId: role.revisionId, name: role.name))
        }
        return roles
    }

    private func selectLocalDraft() {
        roleLoadToken = UUID()
        guard let role = currentDraftRole,
              let index = displayedRoles.firstIndex(where: { $0.roleId == role.roleId }) else { return }
        selectedRoleIndex = index
        canArchive = true
    }

    private func loadSelectedRole(at requestedIndex: Int? = nil) {
        let index = requestedIndex ?? selectedRoleIndex
        if index == (listPayload?.roles.count ?? 0), let role = currentDraftRole {
            populateRoleForm(role, entry: BrainRoleEntry(roleId: role.roleId, draftRevisionId: role.revisionId, name: role.name))
            localUnsavedChanges = true
            return
        }
        guard let payload = listPayload, payload.roles.indices.contains(index) else {
            return
        }
        let entry = payload.roles[index]
        let loadToken = UUID()
        roleLoadToken = loadToken
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                let role = try self.client.getRole(roleId: entry.roleId, revisionId: entry.draftRevisionId)
                DispatchQueue.main.async {
                    guard self.roleLoadToken == loadToken else { return }
                    guard !self.localUnsavedChanges, self.listPayload?.accountId == payload.accountId,
                          role.roleId == entry.roleId, !entry.archived else { return }
                    if let key = self.selectionKey(payload.accountId) {
                        UserDefaults.standard.set(role.roleId, forKey: key)
                    }
                    self.selectedRoleIndex = index
                    self.currentDraftRole = role
                    self.loadErrorLabel.stringValue = ""
                    self.populateRoleForm(role, entry: entry)
                }
            } catch {
                DispatchQueue.main.async {
                    guard self.roleLoadToken == loadToken else { return }
                    self.loadErrorLabel.stringValue = L10n.t(.brainLoadRoleDraftFailedFmt, String(describing: error.localizedDescription))
                }
            }
        }
    }

    public func selectTab(index: Int) {
        switchTab(index: index)
    }

    public func setPreviewFixture(input: String, result: String) {
        previewInputField.stringValue = input
        previewResultTextView.string = result
    }

    public func applyFixtureState(payload: BrainListPayload, role: BrainRoleRevision, accountId: String = "wx_fixture_account") {
        self.listPayload = payload
        self.currentDraftRole = role
        self.loadErrorLabel.stringValue = ""
        self.accountLabel.stringValue = L10n.t(.brainCurrentAccountFmt, String(describing: accountId))
        if let summary = payload.modelSummary {
            self.modeLabel.stringValue = L10n.t(summary.mode == "builtin" ? .uiResidualBuiltinBrain : .agentExternal)
        } else {
            modeLabel.stringValue = L10n.t(.brainReplyModeLoading)
        }
        self.statusMessageLabel.stringValue = ""
        self.loadErrorLabel.stringValue = ""
        self.updateBindingsUI()
        self.selectedRoleIndex = displayedRoles.firstIndex { $0.roleId == role.roleId } ?? 0
        self.populateRoleForm(role, entry: displayedRoles[selectedRoleIndex])
    }

    private func bindKnowledge() {
        let saved = listPayload?.roles.first { $0.roleId == currentDraftRole?.roleId && !$0.archived }
        knowledgePanel.contacts = listPayload?.allowlistContacts ?? []
        knowledgePanel.didChangePolicy = { [weak self] in self?.workspacePanel.invalidateSettings() }
        knowledgePanel.bind(account: listPayload?.accountId, role: saved?.roleId)
        knowledgePanel.refreshIfNeeded()
    }

    private func populateRoleForm(_ role: BrainRoleRevision, entry: BrainRoleEntry) {
        localUnsavedChanges = false
        let saved = listPayload?.roles.contains { $0.roleId == role.roleId && !$0.archived } == true
        agentPanel.bind(role, account: listPayload?.accountId, saved: saved)
        workspacePanel.bind(account: listPayload?.accountId, role: saved ? role.roleId : nil)
        if currentTab == 1 { bindKnowledge() }
        if currentTab == 8 || currentTab == 9 { workspacePanel.refreshIfNeeded() }
        for field in [roleNameField, greetingField, insufficientInfoField, unreadableTypeField, unreadableLargeField] { field.delegate = self }
        modelPicker.bind(role.modelRef, raw: context.currentRawConfig)
        roleNameField.stringValue = role.name
        documentEditor.bind(AgentDocuments(persona: role.persona, tone: role.tone, goals: role.goals, businessRules: role.businessRules))
        if listPayload?.roles.contains(where: { $0.roleId == role.roleId }) == true {
            memoryPanel.bind(roleId: role.roleId, roleName: role.name, accountId: listPayload?.accountId)
            learningPanel.updateContacts(listPayload?.allowlistContacts ?? [], status: listPayload?.allowlistContactsStatus ?? "ready")
            learningPanel.bind(roleId: role.roleId, roleName: role.name, accountId: listPayload?.accountId)
        } else {
            memoryPanel.clear()
            learningPanel.clear()
        }

        greetingField.stringValue = role.templates.greeting ?? ""
        insufficientInfoField.stringValue = role.templates.insufficientInformation ?? ""
        unreadableTypeField.stringValue = (role.templates.unreadable["unsupported_type"] ?? nil) ?? ""
        unreadableLargeField.stringValue = (role.templates.unreadable["too_large"] ?? nil) ?? ""

        picker.title = role.name
        picker.toolTip = role.name + " · " + L10n.t(.brainRoleListTitle)
        picker.setAccessibilityLabel(role.name)
        let published = entry.activeRevisionId == role.revisionId && !entry.hasDraftChanges
        updatePublicationPill(text: L10n.t(published ? .brainStatusActive : .agentDraft), isActive: published)
        canArchive = BrainPageLogic.canArchiveRole(entry)

    }

    public func controlTextDidChange(_ notification: Notification) {
        localUnsavedChanges = true
        statusMessageLabel.stringValue = ""
    }

    public func textDidChange(_ notification: Notification) {
        localUnsavedChanges = true
        statusMessageLabel.stringValue = ""
    }

    @objc private func handleAddDefaultRole() {
        guard !localUnsavedChanges else {
            statusMessageLabel.stringValue = L10n.t(.brainSaveCurrentBeforeDefault)
            return
        }
        guard let url = Bundle.main.url(forResource: "brain-default-role", withExtension: "json") else {
            statusMessageLabel.stringValue = L10n.t(.brainDefaultTemplateMissing)
            return
        }
        do {
            let role = try BrainDefaultRoleTemplate.load(from: url).makeRole()
            currentDraftRole = role
            populateRoleForm(role, entry: BrainRoleEntry(roleId: role.roleId, draftRevisionId: role.revisionId, name: role.name))
            localUnsavedChanges = true
            switchTab(index: 0)
            selectLocalDraft()
            statusMessageLabel.stringValue = ""
        } catch {
            statusMessageLabel.stringValue = L10n.t(.brainReadDefaultTemplateFailedFmt, String(describing: error.localizedDescription))
        }
    }

    @objc private func handleUseAsDefault() {
        guard let role = currentDraftRole, !localUnsavedChanges,
              listPayload?.roles.contains(where: { $0.roleId == role.roleId }) == true else {
            statusMessageLabel.stringValue = L10n.t(.brainSaveDraftBeforeSetDefault)
            return
        }
        selectDefaultRoleDraft(roleId: role.roleId)
        switchTab(index: 3)
        bindingsStatusLabel.stringValue = L10n.t(.brainDefaultRoleSelectedFmt, String(describing: role.name))
        statusMessageLabel.stringValue = ""
    }

    @objc private func handleNewRole() {
        guard !localUnsavedChanges else {
            statusMessageLabel.stringValue = L10n.t(.brainSaveCurrentBeforeNew)
            return
        }
        let newRole = BrainRoleRevision(
            roleId: "role_\(UUID().uuidString.prefix(8))",
            revisionId: "rev_1",
            name: L10n.t(.brainNewAssistantDefaultName),
            persona: AgentDocuments().persona,
            goals: [],
            tone: "",
            businessRules: []
        )
        currentDraftRole = newRole
        populateRoleForm(newRole, entry: BrainRoleEntry(roleId: newRole.roleId, draftRevisionId: newRole.revisionId, name: newRole.name))
        localUnsavedChanges = true
        switchTab(index: 0)
        selectLocalDraft()
        view.window?.makeFirstResponder(roleNameField)
        statusMessageLabel.stringValue = ""
    }

    @objc private func handleCopyRole() {
        guard !localUnsavedChanges, let current = currentDraftRole else { return }
        let copy = BrainPageLogic.prepareRoleCopy(from: current, newRoleId: "role_\(UUID().uuidString.prefix(8))", newName: L10n.t(.brainRoleCopyNameFmt, String(describing: current.name)))
        currentDraftRole = copy
        populateRoleForm(copy, entry: BrainRoleEntry(roleId: copy.roleId, draftRevisionId: copy.revisionId, name: copy.name))
        localUnsavedChanges = true
        selectLocalDraft()
        switchTab(index: 0)
        statusMessageLabel.stringValue = ""
    }

    @objc private func handleArchiveRole() {
        guard let payload = listPayload, selectedRoleIndex >= 0,
              selectedRoleIndex < displayedRoles.count else { return }
        let entry = displayedRoles[selectedRoleIndex]
        guard entry.roleId == currentDraftRole?.roleId else { return }
        let isSaved = payload.roles.contains { $0.roleId == entry.roleId }
        let inUse = [payload.active, payload.draft, Optional(currentDraftBindings)].compactMap { $0 }.contains {
            $0.defaultRef?.roleId == entry.roleId || $0.overrides.contains { $0.roleId == entry.roleId }
        }
        guard !inUse else {
            statusMessageLabel.stringValue = L10n.t(.brainRoleCannotDeleteBound)
            return
        }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = L10n.t(.brainDeleteRoleConfirmTitleFmt, String(describing: entry.name))
        alert.informativeText = isSaved
            ? L10n.t(.brainDeleteRoleActivePrompt)
            : L10n.t(.brainDeleteRoleDialogInfoUnsaved)
        alert.addButton(withTitle: L10n.t(.cancel))
        alert.addButton(withTitle: L10n.t(.brainBtnDeleteRole))
        guard alert.runModal() == .alertSecondButtonReturn else { return }
        if !isSaved {
            clearDeletedRole()
            if !payload.roles.isEmpty { loadSelectedRole(at: 0) }
            statusMessageLabel.stringValue = L10n.t(.brainDeleteDraftSuccess)
            return
        }
        canArchive = false
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                _ = try self.client.archiveRole(roleId: entry.roleId, expectedGeneration: payload.generation)
                DispatchQueue.main.async {
                    self.clearDeletedRole()
                    self.statusMessageLabel.stringValue = L10n.t(.brainDeleteRoleSuccess)
                    self.reloadBrainData()
                }
            } catch {
                DispatchQueue.main.async {
                    self.canArchive = true
                    self.statusMessageLabel.stringValue = L10n.t(.uiBrain076, String(describing: error.localizedDescription))
                }
            }
        }
    }

    private func clearDeletedRole() {
        roleLoadToken = UUID()
        currentDraftRole = nil
        modelPicker.bind(ModelLibrary.follow, raw: context.currentRawConfig)
        selectedRoleIndex = -1
        localUnsavedChanges = false
        for field in [roleNameField, greetingField, insufficientInfoField, unreadableTypeField, unreadableLargeField] {
            field.stringValue = ""
        }
        documentEditor.bind(AgentDocuments(legacy: ""))
        memoryPanel.clear()
        learningPanel.clear()
        workspacePanel.bind(account: nil, role: nil)
        knowledgePanel.bind(account: nil, role: nil)
        picker.title = L10n.t(.brainPleaseSelectRolePrompt)
        picker.setAccessibilityLabel(picker.title)
        picker.toolTip = L10n.t(.brainRoleListTitle)
        updatePublicationPill(text: L10n.t(.brainStatusNotActive), isActive: false)
        canArchive = false
    }

    @objc private func handleSaveDraft() {
        guard var draft = currentDraftRole, let payload = listPayload else { return }
        guard agentPanel.canSave else {
            statusMessageLabel.stringValue = L10n.t(.agentFail)
            return
        }
        if let error = modelPicker.error {
            statusMessageLabel.stringValue = error
            return
        }
        draft.modelRef = modelPicker.reference
        let selection = agentPanel.pins.request
        draft.name = roleNameField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let docs = documentEditor.documents
        guard docs.files.count == AgentFile.allCases.count else {
            statusMessageLabel.stringValue = L10n.t(.brainDefaultTemplateMissing)
            return
        }
        let persona = docs.persona
        let excess = persona.unicodeScalars.count - 8000
        if excess > 0 {
            statusMessageLabel.stringValue = L10n.t(.docLimit, excess)
            return
        }
        draft.persona = persona
        draft.goals = []
        draft.tone = ""
        draft.businessRules = []

        var t = draft.templates
        let g = greetingField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        t.greeting = g.isEmpty ? nil : g
        let inf = insufficientInfoField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        t.insufficientInformation = inf.isEmpty ? nil : inf
        let ut = unreadableTypeField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        t.unreadable["unsupported_type"] = ut.isEmpty ? nil : ut
        let ul = unreadableLargeField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        t.unreadable["too_large"] = ul.isEmpty ? nil : ul
        draft.templates = t

        if let existing = payload.roles.first(where: { $0.roleId == draft.roleId }) {
            draft.parentRevisionId = existing.draftRevisionId
            draft.revisionId = "rev_\(UUID().uuidString.lowercased())"
            draft.createdAt = UInt64(Date().timeIntervalSince1970)
            draft.contentSha256 = ""
        }
        statusMessageLabel.stringValue = L10n.t(.brainSavingDraft)
        let gen = payload.generation
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                _ = try self.client.saveRole(draft, expectedGeneration: gen, agentSelection: selection, account: payload.accountId)
                DispatchQueue.main.async {
                    self.localUnsavedChanges = false
                    self.preferredRoleId = draft.roleId
                    self.statusMessageLabel.stringValue = L10n.t(.brainDraftSavedNotice)
                    self.reloadBrainData()
                }
            } catch {
                DispatchQueue.main.async {
                    let handled = BrainPageLogic.handleSaveConflict(localDraft: draft, error: BrainControlError(code: "conflict", message: error.localizedDescription))
                    self.statusMessageLabel.stringValue = handled.errorMessage
                }
            }
        }
    }

    @objc private func handleActivate() {
        guard !activationInFlight, let payload = listPayload, let role = currentDraftRole else { return }
        guard !localUnsavedChanges, !hasUnsavedBindingsChanges,
              payload.roles.contains(where: { $0.roleId == role.roleId && $0.draftRevisionId == role.revisionId }) else {
            statusMessageLabel.stringValue = L10n.t(.brainUnsavedBeforeActivatePrompt)
            return
        }
        let savedBindings = payload.draft ?? BrainBindingSet(defaultRef: nil, overrides: [])
        let bindings = BrainPageLogic.activationBindings(role: role, bindings: savedBindings)
        let wasReferenced = savedBindings.defaultRef?.roleId == role.roleId || savedBindings.overrides.contains { $0.roleId == role.roleId }
        let alert = NSAlert()
        alert.messageText = L10n.t(.brainActivateRoleConfirmTitleFmt, String(describing: role.name))
        alert.informativeText = wasReferenced
            ? L10n.t(.brainActivateRoleDialogBodyExisting)
            : L10n.t(.brainActivateRoleDialogBodyDefault)
        if !agentPanel.summary.isEmpty {
            alert.informativeText += "\n\n" + agentPanel.summary
            if payload.modelSummary?.mode == "external" { alert.informativeText += "\n" + L10n.t(.agentExternal) }
        }
        alert.addButton(withTitle: L10n.t(.brainBtnConfirmActivate))
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        activationInFlight = true
        activateButton.isEnabled = false
        statusMessageLabel.stringValue = L10n.t(.brainActivatingRole)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                var generation = payload.generation
                if bindings != savedBindings {
                    generation = try self.client.saveBindings(draft: bindings, expectedGeneration: generation)
                }
                _ = try self.client.activate(expectedGeneration: generation)
                var verified = try self.client.fetchList()
                guard verified.active == bindings else {
                    throw NSError(domain: "BrainClient", code: 3, userInfo: [NSLocalizedDescriptionKey: L10n.t(.brainActivationScopeMismatch)])
                }
                let hasStoredRoles = !verified.roles.isEmpty
                verified.roles.removeAll { $0.archived }
                DispatchQueue.main.async {
                    self.activationInFlight = false
                    self.activateButton.isEnabled = true
                    self.hasStoredRoles = hasStoredRoles
                    self.preferredRoleId = role.roleId
                    self.replaceRoleList(verified)
                    let friendlyRev = BrainPageLogic.humanFriendlyRevision(role.revisionId, isDraft: false)
                    self.statusMessageLabel.stringValue = L10n.t(.uiBrain077, String(describing: role.name), friendlyRev)
                }
            } catch {
                DispatchQueue.main.async {
                    self.activationInFlight = false
                    self.activateButton.isEnabled = true
                    self.statusMessageLabel.stringValue = L10n.t(.uiBrain078, String(describing: error.localizedDescription))
                    self.reloadBrainData()
                }
            }
        }
    }

    @objc private func handleRollback() {
        guard let payload = listPayload else {
            statusMessageLabel.stringValue = L10n.t(.uiBrain079)
            statusMessageLabel.textColor = .systemRed
            return
        }
        let targetGen = payload.generation > 1 ? payload.generation - 1 : 1
        let target = historyGenerations.first(where: { $0.generation == targetGen })
        confirmAndRollback(targetGeneration: targetGen, currentGeneration: payload.generation, historyTarget: target)
    }

    @objc private func handleRollbackToSelected() {
        guard let payload = listPayload else {
            statusMessageLabel.stringValue = L10n.t(.uiBrain079)
            statusMessageLabel.textColor = .systemRed
            return
        }
        guard let selected = rollbackPicker.selectedItem?.representedObject as? UInt64 else {
            statusMessageLabel.stringValue = L10n.t(.brainRollbackSelectGenPrompt)
            statusMessageLabel.textColor = .systemRed
            return
        }
        if selected == payload.generation {
            statusMessageLabel.stringValue = L10n.t(.brainRollbackAlreadyCurrent)
            statusMessageLabel.textColor = .systemOrange
            return
        }
        let target = historyGenerations.first(where: { $0.generation == selected })
        confirmAndRollback(targetGeneration: selected, currentGeneration: payload.generation, historyTarget: target)
    }

    /// 回滚统一走二次确认：弹窗列出目标代次后端实际记录的内容与草稿完整性，
    /// 勾选确认后才执行；缺失内容如实标注，不补全。
    private func confirmAndRollback(targetGeneration: UInt64, currentGeneration: UInt64, historyTarget: BrainHistoryGeneration?) {
        let missing = L10n.t(.brainPageMissingFieldIndicator)
        let alert = NSAlert()
        alert.messageText = L10n.t(.uiBrain080, String(describing: targetGeneration))
        alert.alertStyle = .warning

        var info = L10n.t(.uiBrain081, String(describing: targetGeneration))
        if let target = historyTarget {
            let draftText = target.hasCompleteDraft ? L10n.t(.brainRollbackDraftSavedFull) : L10n.t(.uiBrain082)
            let activeText = target.active == nil ? L10n.t(.uiBrain083) : L10n.t(.uiBrain084)
            info += L10n.t(.uiBrain085, String(describing: target.generation), String(describing: BrainPageLogic.historyTimestampText(target.at)), String(describing: BrainPageLogic.operationDisplayName(target.operation)))
            info += L10n.t(.uiBrain086, String(describing: target.runDefaultRoleId ?? missing), String(describing: target.runDefaultRevisionId ?? missing), String(describing: target.overrideCount), String(describing: activeText))
            info += L10n.t(.uiBrain087, String(describing: draftText))
        } else {
            info += L10n.t(.uiBrain088)
        }
        alert.informativeText = info

        let checkbox = NSButton(checkboxWithTitle: L10n.t(.brainPageRollbackCheckboxPrompt), target: nil, action: nil)
        checkbox.font = NSFont.systemFont(ofSize: 12)
        alert.accessoryView = checkbox
        alert.addButton(withTitle: L10n.t(.brainPageRollbackConfirmButton))
        alert.addButton(withTitle: L10n.t(.cancel))

        guard alert.runModal() == .alertFirstButtonReturn else {
            statusMessageLabel.stringValue = L10n.t(.uiBrain089)
            statusMessageLabel.textColor = .secondaryLabelColor
            return
        }
        guard checkbox.state == .on else {
            statusMessageLabel.stringValue = L10n.t(.brainRollbackCancelledCheckbox)
            statusMessageLabel.textColor = .systemRed
            return
        }

        statusMessageLabel.textColor = .labelColor
        statusMessageLabel.stringValue = L10n.t(.brainRollingBackToGenFmt, String(describing: targetGeneration))
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                _ = try self.client.rollback(targetGeneration: targetGeneration, expectedGeneration: currentGeneration)
                DispatchQueue.main.async {
                    var msg = L10n.t(.uiBrain090, String(describing: targetGeneration))
                    if let target = historyTarget, !target.hasCompleteDraft {
                        msg += L10n.t(.uiBrain091)
                    }
                    self.statusMessageLabel.stringValue = msg
                    self.statusMessageLabel.textColor = .systemGreen
                    self.reloadBrainData()
                }
            } catch {
                DispatchQueue.main.async {
                    self.statusMessageLabel.stringValue = L10n.t(.brainRestoreFailedFmt, String(describing: error.localizedDescription))
                    self.statusMessageLabel.textColor = .systemRed
                }
            }
        }
    }

    @objc private func handleRunDiff() {
        guard let revA = diffVerAPopup.selectedItem?.representedObject as? String,
              let revB = diffVerBPopup.selectedItem?.representedObject as? String,
              let versionA = historyVersions.first(where: { $0.revisionId == revA }),
              let versionB = historyVersions.first(where: { $0.revisionId == revB }) else {
            diffTextView.string = L10n.t(.brainPageDiffSelectHint)
            return
        }
        diffTextView.string = BrainPageLogic.compareVersions(v1: versionA, v2: versionB)
    }

    @objc private func handleRunPreview() {
        // 草稿没保存时不拿旧版本去预览：明确要求先保存。
        guard !localUnsavedChanges else {
            previewResultTextView.string = L10n.t(.brainPageSaveDraftFirstNotice)
            return
        }
        guard let role = currentDraftRole else {
            previewResultTextView.string = L10n.t(.uiBrain093)
            return
        }
        let text = previewInputField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else {
            previewResultTextView.string = L10n.t(.uiBrain094)
            return
        }
        let kind = (previewChatKindPopup.indexOfSelectedItem == 1) ? "group" : "private"
        previewResultTextView.string = L10n.t(.brainPreviewAssembling)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                let res = try self.client.preview(roleId: role.roleId, revisionId: role.revisionId, text: text, chatKind: kind)
                DispatchQueue.main.async {
                    self.previewResultTextView.string = self.renderTryItResult(res, customerText: text)
                }
            } catch {
                DispatchQueue.main.async {
                    var msg = L10n.t(.uiBrain095, String(describing: error.localizedDescription))
                    msg += L10n.t(.uiBrain096)
                    self.previewResultTextView.string = msg
                }
            }
        }
    }

    /// 试一试结果：只有后端真的返回 decision.reply 才展示回复，否则明确标注不可用。
    private func renderTryItResult(_ result: BrainPreviewResult, customerText: String) -> String {
        var out = L10n.t(.uiBrain097)
        out += L10n.t(.uiBrain098, String(describing: customerText))
        out += L10n.t(.uiResidualModelCalledFmt, result.costIncurred ? L10n.t(.uiResidualYes) : L10n.t(.uiResidualNo))
        out += L10n.t(.uiBrain099, String(describing: result.costNote))
        out += L10n.t(.brainTryItSnapshotShaFmt, String(describing: result.snapshot?.assemblySha256 ?? "-"))
        if let budget = result.snapshot?.budget {
            out += L10n.t(.uiResidualBudgetFmt, String(describing: budget.originalBytes ?? 0), String(describing: budget.includedBytes ?? 0), budget.truncated == true ? L10n.t(.uiResidualYes) : L10n.t(.uiResidualNo))
        }
        out += L10n.t(.uiBrain100)
        if let reply = BrainPageLogic.previewReplyText(result) {
            out += "\(reply)\n"
        } else if result.decision != nil {
            out += L10n.t(.uiBrain101)
        } else {
            out += L10n.t(.uiBrain102)
        }
        out += L10n.t(.uiBrain103)
        if let contract = BrainPageLogic.systemContractText(fromCompiled: result.snapshot?.compiled) {
            out += "\(contract)\n"
        } else {
            out += L10n.t(.uiBrain104)
        }
        out += L10n.t(.uiBrain105)
        out += (result.snapshot?.compiled ?? L10n.t(.uiResidualNoCompiled)) + "\n"
        return out
    }

    // MARK: - NSTableViewDataSource & Delegate

    public func numberOfRows(in tableView: NSTableView) -> Int {
        if tableView == overridesTableView {
            return currentDraftBindings.overrides.count
        }
        if tableView == historyTable {
            return historyGenerations.count
        }
        return 0
    }

    public func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        if tableView == historyTable {
            guard row >= 0, row < historyGenerations.count else { return nil }
            let generation = historyGenerations[row]
            let colId = tableColumn?.identifier.rawValue ?? ""
            let text: String
            switch colId {
            case "col_gen":
                text = L10n.t(.brainGenOrdinalFmt, String(describing: generation.generation))
            case "col_at":
                text = BrainPageLogic.historyTimestampText(generation.at)
            case "col_op":
                text = BrainPageLogic.operationDisplayName(generation.operation)
            case "col_rev":
                if let id = generation.runDefaultRoleId {
                    text = listPayload?.roles.first { $0.roleId == id }?.name ?? L10n.t(.uiResidualUnknown)
                } else { text = "—" }
            case "col_status":
                if let current = listPayload?.generation, current == generation.generation {
                    text = generation.hasCompleteDraft ? L10n.t(.brainGenActiveWithDraft) : L10n.t(.brainGenActiveNoDraft)
                } else if generation.hasCompleteDraft {
                    text = L10n.t(.brainGenSavedDraft)
                } else {
                    text = L10n.t(.uiBrain106)
                }
            default:
                text = "-"
            }
            let field = NSTextField(labelWithString: text)
            field.font = NSFont.systemFont(ofSize: 11)
            field.lineBreakMode = .byTruncatingTail
            field.toolTip = text
            if colId == "col_status" {
                field.textColor = generation.hasCompleteDraft ? .secondaryLabelColor : .systemOrange
            }
            return field
        }

        if tableView == overridesTableView {
            guard row < currentDraftBindings.overrides.count else { return nil }
            let ov = currentDraftBindings.overrides[row]
            let colId = tableColumn?.identifier.rawValue ?? ""
            let text: String
            switch colId {
            case "col_contact":
                let match = allowlistContacts.first(where: { $0.contactId == ov.contactId })
                text = match != nil ? match!.displayName : ov.contactId
            case "col_kind":
                text = ov.chatKind == "group" ? L10n.t(.kindGroup) : L10n.t(.kindPrivate)
            case "col_role":
                let role = listPayload?.roles.first(where: { $0.roleId == ov.roleId })
                text = role != nil ? role!.name : ov.roleId
            case "col_rev":
                text = BrainPageLogic.humanFriendlyRevision(ov.revisionId, isDraft: false)
            default:
                text = "-"
            }
            let tf = NSTextField(labelWithString: text)
            tf.font = NSFont.systemFont(ofSize: 12)
            tf.lineBreakMode = .byTruncatingTail
            tf.textColor = Theme.Colors.textPrimary
            return tf
        }

        return nil
    }

    public func tableViewSelectionDidChange(_ notification: Notification) {
        if let tbl = notification.object as? NSTableView, tbl == historyTable {
            let row = historyTable.selectedRow
            if row >= 0, row < historyGenerations.count {
                let generation = historyGenerations[row]
                let missing = L10n.t(.brainPageMissingFieldIndicator)
                var lines: [String] = []
                lines.append(L10n.t(.uiBrain107, String(describing: generation.generation), String(describing: BrainPageLogic.historyTimestampText(generation.at)), String(describing: BrainPageLogic.operationDisplayName(generation.operation))))
                if let roleId = generation.roleId, !roleId.isEmpty {
                    lines.append(L10n.t(.uiBrain108, String(describing: roleId), String(describing: generation.revisionId ?? missing)))
                }
                if generation.active == nil && generation.draft == nil {
                    lines.append(L10n.t(.uiBrain109))
                } else {
                    lines.append(L10n.t(.uiBrain110, String(describing: generation.runDefaultRoleId ?? missing), String(describing: generation.runDefaultRevisionId ?? missing), String(describing: generation.overrideCount)))
                }
                if generation.hasCompleteDraft {
                    lines.append(L10n.t(.uiBrain111))
                    historyDetailNoticeLabel.textColor = .secondaryLabelColor
                } else {
                    lines.append(L10n.t(.uiBrain112))
                    historyDetailNoticeLabel.textColor = .systemOrange
                }
                historyDetailNoticeLabel.stringValue = lines.joined(separator: "\n")
            } else {
                historyDetailNoticeLabel.stringValue = ""
            }
            return
        }

        if let tbl = notification.object as? NSTableView, tbl == overridesTableView {
            let row = overridesTableView.selectedRow
            if row >= 0 && row < currentDraftBindings.overrides.count {
                let ov = currentDraftBindings.overrides[row]
                for (i, item) in overrideContactPopup.itemArray.enumerated() {
                    if (item.representedObject as? String) == ov.contactId {
                        overrideContactPopup.selectItem(at: i)
                        break
                    }
                }
                for (i, item) in overrideRolePopup.itemArray.enumerated() {
                    if (item.representedObject as? String) == ov.roleId {
                        overrideRolePopup.selectItem(at: i)
                        break
                    }
                }
            }
            return
        }

    }
}
