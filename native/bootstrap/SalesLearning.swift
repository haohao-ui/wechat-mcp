import AppKit
import Foundation
import UniformTypeIdentifiers

// MARK: - Sales Learning Models

public struct LearningSetup: Codable, Equatable {
    public var roleId: String
    public var accountId: String
    public var workspaceId: String
    public var operatorId: String
    public var operatorConfirmed: Bool
    public var enabled: Bool
    public var paused: Bool
    public var autoHabits: Bool? = nil
    public var styleEnabled: Bool
    public var scope: [String]
    public var activeVersion: Int
    public var updatedAt: Int64

    enum CodingKeys: String, CodingKey {
        case roleId = "role_id"
        case accountId = "account_id"
        case workspaceId = "workspace_id"
        case operatorId = "operator_id"
        case operatorConfirmed = "operator_confirmed"
        case enabled, paused
        case autoHabits = "auto_habits"
        case styleEnabled = "style_enabled"
        case scope
        case activeVersion = "active_version"
        case updatedAt = "updated_at"
    }

    public init(roleId: String = "", accountId: String = "", workspaceId: String = "",
                operatorId: String = "", operatorConfirmed: Bool = false, enabled: Bool = false,
                paused: Bool = false, styleEnabled: Bool = false, scope: [String] = [],
                activeVersion: Int = 0, updatedAt: Int64 = 0) {
        self.roleId = roleId
        self.accountId = accountId
        self.workspaceId = workspaceId
        self.operatorId = operatorId
        self.operatorConfirmed = operatorConfirmed
        self.enabled = enabled
        self.paused = paused
        self.styleEnabled = styleEnabled
        self.scope = scope
        self.activeVersion = activeVersion
        self.updatedAt = updatedAt
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        roleId = (try? c.decode(String.self, forKey: .roleId)) ?? ""
        accountId = (try? c.decode(String.self, forKey: .accountId)) ?? ""
        workspaceId = (try? c.decode(String.self, forKey: .workspaceId)) ?? ""
        operatorId = (try? c.decode(String.self, forKey: .operatorId)) ?? ""
        operatorConfirmed = (try? c.decode(Bool.self, forKey: .operatorConfirmed)) ?? false
        enabled = (try? c.decode(Bool.self, forKey: .enabled)) ?? false
        paused = (try? c.decode(Bool.self, forKey: .paused)) ?? false
        autoHabits = try? c.decode(Bool.self, forKey: .autoHabits)
        styleEnabled = (try? c.decode(Bool.self, forKey: .styleEnabled)) ?? false
        scope = (try? c.decode([String].self, forKey: .scope)) ?? []
        activeVersion = (try? c.decode(Int.self, forKey: .activeVersion)) ?? 0
        updatedAt = (try? c.decode(Int64.self, forKey: .updatedAt)) ?? 0
    }
}

public struct LearningProfileItem: Codable {
    public var candidateId: String
    public var kind: String
    public var scene: String
    public var title: String
    public var description: String
    public var instruction: String?
    public var rule: [String: AnyCodable]?

    enum CodingKeys: String, CodingKey {
        case candidateId = "candidate_id"
        case kind, scene, title, description, instruction, rule
    }

    public init(candidateId: String = "", kind: String = "", scene: String = "", title: String = "",
                description: String = "", instruction: String? = nil, rule: [String: AnyCodable]? = nil) {
        self.candidateId = candidateId
        self.kind = kind
        self.scene = scene
        self.title = title
        self.description = description
        self.instruction = instruction
        self.rule = rule
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        candidateId = (try? c.decode(String.self, forKey: .candidateId)) ?? ""
        kind = (try? c.decode(String.self, forKey: .kind)) ?? ""
        scene = (try? c.decode(String.self, forKey: .scene)) ?? ""
        title = (try? c.decode(String.self, forKey: .title)) ?? ""
        description = (try? c.decode(String.self, forKey: .description)) ?? ""
        instruction = try? c.decode(String.self, forKey: .instruction)
        rule = try? c.decode([String: AnyCodable].self, forKey: .rule)
    }
}

public struct LearningProfile: Codable {
    public var version: Int
    public var publishedAt: Int64
    public var summary: String
    public var items: [LearningProfileItem]

    enum CodingKeys: String, CodingKey {
        case version
        case publishedAt = "published_at"
        case summary, items
    }

    public init(version: Int = 0, publishedAt: Int64 = 0, summary: String = "", items: [LearningProfileItem] = []) {
        self.version = version
        self.publishedAt = publishedAt
        self.summary = summary
        self.items = items
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        version = (try? c.decode(Int.self, forKey: .version)) ?? 0
        publishedAt = (try? c.decode(Int64.self, forKey: .publishedAt)) ?? 0
        summary = (try? c.decode(String.self, forKey: .summary)) ?? ""
        items = (try? c.decode([LearningProfileItem].self, forKey: .items)) ?? []
    }
}

public struct LearningItem: Codable {
    public var candidateId: String
    public var kind: String
    public var scene: String
    public var title: String
    public var description: String
    public var status: String
    public var support: Int
    public var oppose: Int
    public var distinctFriends: Int
    public var activeDays: Int
    public var risk: String
    public var rule: [String: AnyCodable]?
    public var evidence: [String]
    public var updatedAt: Int64

    enum CodingKeys: String, CodingKey {
        case candidateId = "candidate_id"
        case kind, scene, title, description, status, support, oppose, risk, rule, evidence
        case distinctFriends = "distinct_friends"
        case activeDays = "active_days"
        case updatedAt = "updated_at"
    }

    public init(candidateId: String = "", kind: String = "", scene: String = "", title: String = "",
                description: String = "", status: String = "candidate", support: Int = 0, oppose: Int = 0,
                distinctFriends: Int = 0, activeDays: Int = 0, risk: String = "",
                rule: [String: AnyCodable]? = nil, evidence: [String] = [], updatedAt: Int64 = 0) {
        self.candidateId = candidateId
        self.kind = kind
        self.scene = scene
        self.title = title
        self.description = description
        self.status = status
        self.support = support
        self.oppose = oppose
        self.distinctFriends = distinctFriends
        self.activeDays = activeDays
        self.risk = risk
        self.rule = rule
        self.evidence = evidence
        self.updatedAt = updatedAt
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        candidateId = (try? c.decode(String.self, forKey: .candidateId)) ?? ""
        kind = (try? c.decode(String.self, forKey: .kind)) ?? ""
        scene = (try? c.decode(String.self, forKey: .scene)) ?? ""
        title = (try? c.decode(String.self, forKey: .title)) ?? ""
        description = (try? c.decode(String.self, forKey: .description)) ?? ""
        status = (try? c.decode(String.self, forKey: .status)) ?? "candidate"
        support = (try? c.decode(Int.self, forKey: .support)) ?? 0
        oppose = (try? c.decode(Int.self, forKey: .oppose)) ?? 0
        distinctFriends = (try? c.decode(Int.self, forKey: .distinctFriends)) ?? 0
        activeDays = (try? c.decode(Int.self, forKey: .activeDays)) ?? 0
        risk = (try? c.decode(String.self, forKey: .risk)) ?? ""
        rule = try? c.decode([String: AnyCodable].self, forKey: .rule)
        evidence = (try? c.decode([String].self, forKey: .evidence)) ?? []
        updatedAt = (try? c.decode(Int64.self, forKey: .updatedAt)) ?? 0
    }
}

public struct LearningVersion: Codable {
    public var version: Int
    public var createdAt: Int64
    public var active: Bool
    public var itemCount: Int
    public var summary: String

    enum CodingKeys: String, CodingKey {
        case version
        case createdAt = "created_at"
        case active
        case itemCount = "item_count"
        case summary
    }

    public init(version: Int = 0, createdAt: Int64 = 0, active: Bool = false, itemCount: Int = 0, summary: String = "") {
        self.version = version
        self.createdAt = createdAt
        self.active = active
        self.itemCount = itemCount
        self.summary = summary
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        version = (try? c.decode(Int.self, forKey: .version)) ?? 0
        createdAt = (try? c.decode(Int64.self, forKey: .createdAt)) ?? 0
        active = (try? c.decode(Bool.self, forKey: .active)) ?? false
        itemCount = (try? c.decode(Int.self, forKey: .itemCount)) ?? 0
        summary = (try? c.decode(String.self, forKey: .summary)) ?? ""
    }
}

public struct LearningSceneCount: Codable {
    public var scene: String
    public var count: Int

    enum CodingKeys: String, CodingKey { case scene, count }

    public init(scene: String = "", count: Int = 0) {
        self.scene = scene
        self.count = count
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        scene = (try? c.decode(String.self, forKey: .scene)) ?? ""
        count = (try? c.decode(Int.self, forKey: .count)) ?? 0
    }
}

public struct LearningRecentSample: Codable {
    public var sampleId: String
    public var scene: String
    public var source: String
    public var customerText: String
    public var salesText: String
    public var status: String
    public var occurredAt: Int64

    enum CodingKeys: String, CodingKey {
        case sampleId = "sample_id"
        case scene, source, status
        case customerText = "customer_text"
        case salesText = "sales_text"
        case occurredAt = "occurred_at"
    }

    public init(sampleId: String = "", scene: String = "", source: String = "", customerText: String = "",
                salesText: String = "", status: String = "", occurredAt: Int64 = 0) {
        self.sampleId = sampleId
        self.scene = scene
        self.source = source
        self.customerText = customerText
        self.salesText = salesText
        self.status = status
        self.occurredAt = occurredAt
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sampleId = (try? c.decode(String.self, forKey: .sampleId)) ?? ""
        scene = (try? c.decode(String.self, forKey: .scene)) ?? ""
        source = (try? c.decode(String.self, forKey: .source)) ?? ""
        customerText = (try? c.decode(String.self, forKey: .customerText)) ?? ""
        salesText = (try? c.decode(String.self, forKey: .salesText)) ?? ""
        status = (try? c.decode(String.self, forKey: .status)) ?? ""
        occurredAt = (try? c.decode(Int64.self, forKey: .occurredAt)) ?? 0
    }
}

public struct LearningSamples: Codable {
    public var total: Int
    public var approved: Int
    public var needsReview: Int
    public var rejected: Int
    public var distinctFriends: Int
    public var activeDays: Int
    public var scenes: [LearningSceneCount]
    public var recent: [LearningRecentSample]

    enum CodingKeys: String, CodingKey {
        case total, approved, rejected, scenes, recent
        case needsReview = "needs_review"
        case distinctFriends = "distinct_friends"
        case activeDays = "active_days"
    }

    public init(total: Int = 0, approved: Int = 0, needsReview: Int = 0, rejected: Int = 0,
                distinctFriends: Int = 0, activeDays: Int = 0, scenes: [LearningSceneCount] = [],
                recent: [LearningRecentSample] = []) {
        self.total = total
        self.approved = approved
        self.needsReview = needsReview
        self.rejected = rejected
        self.distinctFriends = distinctFriends
        self.activeDays = activeDays
        self.scenes = scenes
        self.recent = recent
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        total = (try? c.decode(Int.self, forKey: .total)) ?? 0
        approved = (try? c.decode(Int.self, forKey: .approved)) ?? 0
        needsReview = (try? c.decode(Int.self, forKey: .needsReview)) ?? 0
        rejected = (try? c.decode(Int.self, forKey: .rejected)) ?? 0
        distinctFriends = (try? c.decode(Int.self, forKey: .distinctFriends)) ?? 0
        activeDays = (try? c.decode(Int.self, forKey: .activeDays)) ?? 0
        scenes = (try? c.decode([LearningSceneCount].self, forKey: .scenes)) ?? []
        recent = (try? c.decode([LearningRecentSample].self, forKey: .recent)) ?? []
    }
}

public struct LearningBatch: Codable {
    public var batchId: String
    public var sourceName: String
    public var format: String
    public var totalRows: Int
    public var importedSamples: Int
    public var skippedRows: Int
    public var status: String
    public var createdAt: Int64
    public var issues: [String]

    enum CodingKeys: String, CodingKey {
        case batchId = "batch_id"
        case sourceName = "source_name"
        case format, status, issues
        case totalRows = "total_rows"
        case importedSamples = "imported_samples"
        case skippedRows = "skipped_rows"
        case createdAt = "created_at"
    }

    public init(batchId: String = "", sourceName: String = "", format: String = "", totalRows: Int = 0,
                importedSamples: Int = 0, skippedRows: Int = 0, status: String = "imported",
                createdAt: Int64 = 0, issues: [String] = []) {
        self.batchId = batchId
        self.sourceName = sourceName
        self.format = format
        self.totalRows = totalRows
        self.importedSamples = importedSamples
        self.skippedRows = skippedRows
        self.status = status
        self.createdAt = createdAt
        self.issues = issues
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        batchId = (try? c.decode(String.self, forKey: .batchId)) ?? ""
        sourceName = (try? c.decode(String.self, forKey: .sourceName)) ?? ""
        format = (try? c.decode(String.self, forKey: .format)) ?? ""
        totalRows = (try? c.decode(Int.self, forKey: .totalRows)) ?? 0
        importedSamples = (try? c.decode(Int.self, forKey: .importedSamples)) ?? 0
        skippedRows = (try? c.decode(Int.self, forKey: .skippedRows)) ?? 0
        status = (try? c.decode(String.self, forKey: .status)) ?? "imported"
        createdAt = (try? c.decode(Int64.self, forKey: .createdAt)) ?? 0
        issues = (try? c.decode([String].self, forKey: .issues)) ?? []
    }
}

public struct LearningDrafts: Codable {
    public var total: Int
    public var generated: Int
    public var filled: Int
    public var sent: Int
    public var editedSent: Int
    public var directAdopt: Int
    public var abandoned: Int

    enum CodingKeys: String, CodingKey {
        case total, generated, filled, sent, abandoned
        case editedSent = "edited_sent"
        case directAdopt = "direct_adopt"
    }

    public init(total: Int = 0, generated: Int = 0, filled: Int = 0, sent: Int = 0,
                editedSent: Int = 0, directAdopt: Int = 0, abandoned: Int = 0) {
        self.total = total
        self.generated = generated
        self.filled = filled
        self.sent = sent
        self.editedSent = editedSent
        self.directAdopt = directAdopt
        self.abandoned = abandoned
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        total = (try? c.decode(Int.self, forKey: .total)) ?? 0
        generated = (try? c.decode(Int.self, forKey: .generated)) ?? 0
        filled = (try? c.decode(Int.self, forKey: .filled)) ?? 0
        sent = (try? c.decode(Int.self, forKey: .sent)) ?? 0
        editedSent = (try? c.decode(Int.self, forKey: .editedSent)) ?? 0
        directAdopt = (try? c.decode(Int.self, forKey: .directAdopt)) ?? 0
        abandoned = (try? c.decode(Int.self, forKey: .abandoned)) ?? 0
    }
}

public struct LearningThresholds: Codable {
    public var minTurns: Int
    public var minFriends: Int
    public var minDays: Int
    public var minRatio: Double

    enum CodingKeys: String, CodingKey {
        case minTurns = "min_turns"
        case minFriends = "min_friends"
        case minDays = "min_days"
        case minRatio = "min_ratio"
    }

    public init(minTurns: Int = 12, minFriends: Int = 4, minDays: Int = 3, minRatio: Double = 0.75) {
        self.minTurns = minTurns
        self.minFriends = minFriends
        self.minDays = minDays
        self.minRatio = minRatio
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        minTurns = (try? c.decode(Int.self, forKey: .minTurns)) ?? 12
        minFriends = (try? c.decode(Int.self, forKey: .minFriends)) ?? 4
        minDays = (try? c.decode(Int.self, forKey: .minDays)) ?? 3
        minRatio = (try? c.decode(Double.self, forKey: .minRatio)) ?? 0.75
    }
}

public struct LearningStatus: Codable {
    public var setup: LearningSetup
    public var profile: LearningProfile?
    public var candidates: [LearningItem]
    public var learned: [LearningItem]
    public var versions: [LearningVersion]
    public var samples: LearningSamples
    public var batches: [LearningBatch]
    public var drafts: LearningDrafts
    public var thresholds: LearningThresholds

    enum CodingKeys: String, CodingKey {
        case setup, profile, candidates, learned, versions, samples, batches, drafts, thresholds
    }

    public init(setup: LearningSetup = LearningSetup(), profile: LearningProfile? = nil,
                candidates: [LearningItem] = [], learned: [LearningItem] = [],
                versions: [LearningVersion] = [], samples: LearningSamples = LearningSamples(),
                batches: [LearningBatch] = [], drafts: LearningDrafts = LearningDrafts(),
                thresholds: LearningThresholds = LearningThresholds()) {
        self.setup = setup
        self.profile = profile
        self.candidates = candidates
        self.learned = learned
        self.versions = versions
        self.samples = samples
        self.batches = batches
        self.drafts = drafts
        self.thresholds = thresholds
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        setup = (try? c.decode(LearningSetup.self, forKey: .setup)) ?? LearningSetup()
        profile = try? c.decode(LearningProfile.self, forKey: .profile)
        candidates = (try? c.decode([LearningItem].self, forKey: .candidates)) ?? []
        learned = (try? c.decode([LearningItem].self, forKey: .learned)) ?? []
        versions = (try? c.decode([LearningVersion].self, forKey: .versions)) ?? []
        samples = (try? c.decode(LearningSamples.self, forKey: .samples)) ?? LearningSamples()
        batches = (try? c.decode([LearningBatch].self, forKey: .batches)) ?? []
        drafts = (try? c.decode(LearningDrafts.self, forKey: .drafts)) ?? LearningDrafts()
        thresholds = (try? c.decode(LearningThresholds.self, forKey: .thresholds)) ?? LearningThresholds()
    }
}

public struct LearningImportSample: Codable {
    public var scene: String
    public var customerText: String
    public var salesText: String
    public var occurredAt: Int64
    public var contactKey: String

    enum CodingKeys: String, CodingKey {
        case scene
        case customerText = "customer_text"
        case salesText = "sales_text"
        case occurredAt = "occurred_at"
        case contactKey = "contact_key"
    }

    public init(scene: String = "", customerText: String = "", salesText: String = "",
                occurredAt: Int64 = 0, contactKey: String = "") {
        self.scene = scene
        self.customerText = customerText
        self.salesText = salesText
        self.occurredAt = occurredAt
        self.contactKey = contactKey
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        scene = (try? c.decode(String.self, forKey: .scene)) ?? ""
        customerText = (try? c.decode(String.self, forKey: .customerText)) ?? ""
        salesText = (try? c.decode(String.self, forKey: .salesText)) ?? ""
        occurredAt = (try? c.decode(Int64.self, forKey: .occurredAt)) ?? 0
        contactKey = (try? c.decode(String.self, forKey: .contactKey)) ?? ""
    }
}

public struct LearningImportPreview: Codable {
    public var sourceName: String
    public var format: String
    public var totalRows: Int
    public var parsedSamples: Int
    public var skippedRows: Int
    public var riskySamples: Int
    public var duplicates: Int
    public var issues: [String]
    public var preview: [LearningImportSample]

    enum CodingKeys: String, CodingKey {
        case sourceName = "source_name"
        case format
        case totalRows = "total_rows"
        case parsedSamples = "parsed_samples"
        case skippedRows = "skipped_rows"
        case riskySamples = "risky_samples"
        case duplicates, issues, preview
    }

    public init(sourceName: String = "", format: String = "", totalRows: Int = 0, parsedSamples: Int = 0,
                skippedRows: Int = 0, riskySamples: Int = 0, duplicates: Int = 0,
                issues: [String] = [], preview: [LearningImportSample] = []) {
        self.sourceName = sourceName
        self.format = format
        self.totalRows = totalRows
        self.parsedSamples = parsedSamples
        self.skippedRows = skippedRows
        self.riskySamples = riskySamples
        self.duplicates = duplicates
        self.issues = issues
        self.preview = preview
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sourceName = (try? c.decode(String.self, forKey: .sourceName)) ?? ""
        format = (try? c.decode(String.self, forKey: .format)) ?? ""
        totalRows = (try? c.decode(Int.self, forKey: .totalRows)) ?? 0
        parsedSamples = (try? c.decode(Int.self, forKey: .parsedSamples)) ?? 0
        skippedRows = (try? c.decode(Int.self, forKey: .skippedRows)) ?? 0
        riskySamples = (try? c.decode(Int.self, forKey: .riskySamples)) ?? 0
        duplicates = (try? c.decode(Int.self, forKey: .duplicates)) ?? 0
        issues = (try? c.decode([String].self, forKey: .issues)) ?? []
        preview = (try? c.decode([LearningImportSample].self, forKey: .preview)) ?? []
    }
}

public struct LearningStylePreview: Codable {
    public var scene: String
    public var applies: Bool
    public var profileVersion: Int
    public var items: [LearningProfileItem]
    public var note: String

    enum CodingKeys: String, CodingKey {
        case scene, applies, items, note
        case profileVersion = "profile_version"
    }

    public init(scene: String = "general", applies: Bool = false, profileVersion: Int = 0,
                items: [LearningProfileItem] = [], note: String = "") {
        self.scene = scene
        self.applies = applies
        self.profileVersion = profileVersion
        self.items = items
        self.note = note
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        scene = (try? c.decode(String.self, forKey: .scene)) ?? "general"
        applies = (try? c.decode(Bool.self, forKey: .applies)) ?? false
        profileVersion = (try? c.decode(Int.self, forKey: .profileVersion)) ?? 0
        items = (try? c.decode([LearningProfileItem].self, forKey: .items)) ?? []
        note = (try? c.decode(String.self, forKey: .note)) ?? ""
    }
}

// MARK: - Client

private struct LearningEnvelope: Decodable {
    let ok: Bool
    let error: BrainControlError?
}

private struct LearningDataResponse<T: Decodable>: Decodable {
    let ok: Bool
    let data: T?
    let error: BrainControlError?
}

extension BrainClient {
    private func learningError(_ error: BrainControlError?) -> NSError {
        let code = error?.code ?? "learning_error"
        let key: L10nKey
        switch code {
        case "stale_candidate": key = .learningErrorStale
        case "import_empty": key = .learningErrorImportEmpty
        case "import_too_large": key = .learningErrorImportTooLarge
        default: key = .learningErrorGeneric
        }
        return NSError(domain: "Wbot.Learning", code: 1,
                       userInfo: [NSLocalizedDescriptionKey: L10n.t(key), "error_code": code])
    }

    private func learningCall(_ action: String, _ request: [String: Any]) throws -> Data {
        let run = executeAction(action, requestObj: request)
        let data = run.output
        let envelope = try? JSONDecoder().decode(LearningEnvelope.self, from: data)
        if run.status == 0, !run.timedOut, envelope?.ok == true {
            return data
        }
        throw learningError(envelope?.error)
    }

    fileprivate func learningDecode<T: Decodable>(_ type: T.Type, _ action: String, _ request: [String: Any]) throws -> T {
        let data = try learningCall(action, request)
        let response = try JSONDecoder().decode(LearningDataResponse<T>.self, from: data)
        guard response.ok, let value = response.data else {
            throw learningError(response.error)
        }
        return value
    }

    public func fetchLearningStatus(roleId: String) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-status", ["role_id": roleId])
    }

    public func setLearning(roleId: String, operatorId: String? = nil, operatorConfirmed: Bool? = nil,
                            enabled: Bool? = nil, paused: Bool? = nil, styleEnabled: Bool? = nil,
                            scope: [String]? = nil) throws -> LearningStatus {
        var req: [String: Any] = ["role_id": roleId]
        if let v = operatorId { req["operator_id"] = v }
        if let v = operatorConfirmed { req["operator_confirmed"] = v }
        if let v = enabled { req["enabled"] = v }
        if let v = paused { req["paused"] = v }
        if let v = styleEnabled { req["style_enabled"] = v }
        if let v = scope { req["scope"] = v }
        return try learningDecode(LearningStatus.self, "brain-learning-set", req)
    }

    public func analyzeLearning(roleId: String) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-analyze", ["role_id": roleId])
    }

    public func approveLearningCandidate(roleId: String, candidateId: String) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-approve", [
            "role_id": roleId, "candidate_id": candidateId,
        ])
    }

    public func rejectLearningCandidate(roleId: String, candidateId: String) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-reject", [
            "role_id": roleId, "candidate_id": candidateId,
        ])
    }

    public func disableLearningCandidate(roleId: String, candidateId: String) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-disable", [
            "role_id": roleId, "candidate_id": candidateId,
        ])
    }

    public func updateLearningCandidate(roleId: String, candidateId: String,
                                        title: String? = nil, description: String? = nil) throws -> LearningStatus {
        var req: [String: Any] = ["role_id": roleId, "candidate_id": candidateId]
        if let v = title { req["title"] = v }
        if let v = description { req["description"] = v }
        return try learningDecode(LearningStatus.self, "brain-learning-update", req)
    }

    public func rollbackLearning(roleId: String, version: Int) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-rollback", [
            "role_id": roleId, "version": version,
        ])
    }

    public func undoLearningBatch(roleId: String, batchId: String) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-undo-batch", [
            "role_id": roleId, "batch_id": batchId,
        ])
    }

    public func clearLearning(roleId: String) throws -> LearningStatus {
        try learningDecode(LearningStatus.self, "brain-learning-clear", ["role_id": roleId])
    }

    public func addLearningDemo(roleId: String, customerText: String, salesReply: String,
                                scene: String? = nil) throws -> LearningStatus {
        var req: [String: Any] = [
            "role_id": roleId, "customer_text": customerText, "sales_reply": salesReply,
        ]
        if let v = scene, !v.isEmpty { req["scene"] = v }
        return try learningDecode(LearningStatus.self, "brain-learning-add-demo", req)
    }

    public func previewLearningStyle(roleId: String, customerText: String) throws -> LearningStylePreview {
        try learningDecode(LearningStylePreview.self, "brain-learning-preview", [
            "role_id": roleId, "customer_text": customerText,
        ])
    }

    public func previewLearningImport(roleId: String, sourceName: String, format: String,
                                      content: String? = nil, path: String? = nil) throws -> LearningImportPreview {
        var req: [String: Any] = ["role_id": roleId, "source_name": sourceName, "format": format]
        if let path = path, !path.isEmpty {
            req["path"] = path
        } else if let content = content {
            req["content"] = content
        }
        return try learningDecode(LearningImportPreview.self, "brain-learning-import-preview", req)
    }

    public func importLearning(roleId: String, sourceName: String, format: String,
                               content: String? = nil, path: String? = nil,
                               confirm: Bool = true) throws -> LearningStatus {
        var req: [String: Any] = [
            "role_id": roleId, "source_name": sourceName, "format": format, "confirm": confirm,
        ]
        if let path = path, !path.isEmpty {
            req["path"] = path
        } else if let content = content {
            req["content"] = content
        }
        return try learningDecode(LearningStatus.self, "brain-learning-import", req)
    }
}

// MARK: - Pure helpers for UI and tests

public enum LearningLogic {
    public static let maxImportBytes = 2 * 1024 * 1024

    public static func formattedTime(_ raw: Int64?) -> String {
        guard let raw = raw, raw > 0 else { return "" }
        let millis: Int64 = raw < 10_000_000_000 ? raw * 1000 : raw
        let date = Date(timeIntervalSince1970: Double(millis) / 1000.0)
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "zh_CN")
        formatter.dateFormat = "MM月dd日 HH:mm"
        return formatter.string(from: date)
    }

    public static func kindTitle(_ kind: String) -> String {
        switch kind {
        case "expression": return L10n.t(.learningCandidateKindExpression)
        case "strategy": return L10n.t(.learningCandidateKindStrategy)
        case "terminology": return L10n.t(.learningCandidateKindTerminology)
        default: return kind.isEmpty ? L10n.t(.learningCandidateKindExpression) : kind
        }
    }

    public static func sampleStatusTitle(_ status: String) -> String {
        switch status {
        case "approved": return L10n.t(.learningSampleStatusApproved)
        case "needs_review": return L10n.t(.learningSampleStatusNeedsReview)
        case "rejected": return L10n.t(.learningSampleStatusRejected)
        default: return status.isEmpty ? "-" : status
        }
    }

    public static func isAllowedImportExtension(_ ext: String) -> Bool {
        switch ext.lowercased() {
        case "csv", "txt", "jsonl", "tsv": return true
        default: return false
        }
    }

    public static func importFormat(forExtension ext: String) -> String {
        switch ext.lowercased() {
        case "csv": return "csv"
        case "jsonl": return "jsonl"
        case "tsv": return "tsv"
        default: return "txt"
        }
    }

    public static func ruleLines(from rule: [String: AnyCodable]?) -> [String] {
        ruleEntries(from: rule).map { "\($0.label)：\($0.value)" }
    }

    /// 规则分组（when / steps / stop_if / prohibit / scope 以及未知键）拆成「标签 + 内容」，
    /// 供界面用标签 chip + 可换行正文展示，避免把整条规则挤成一行被截断。
    public static func ruleEntries(from rule: [String: AnyCodable]?) -> [(label: String, value: String)] {
        guard let rule = rule, !rule.isEmpty else { return [] }
        let ordered: [(String, L10nKey)] = [
            ("when", .learningRuleWhen),
            ("steps", .learningRuleSteps),
            ("stop_if", .learningRuleStop),
            ("prohibit", .learningRuleProhibit),
            ("scope", .learningRuleScope),
        ]
        var entries: [(label: String, value: String)] = []
        var seen = Set<String>()
        for (key, l10nKey) in ordered {
            guard let value = rule[key] else { continue }
            let separator = (key == "steps" || key == "when") ? " → " : "、"
            let text = formatRuleValue(value, separator: separator)
            if !text.isEmpty {
                entries.append((label: L10n.t(l10nKey), value: text))
            }
            seen.insert(key)
        }
        for key in rule.keys.sorted() where !seen.contains(key) && key != "status" && key != "scene" {
            guard let value = rule[key] else { continue }
            let text = formatRuleValue(value, separator: "、")
            if !text.isEmpty { entries.append((label: key, value: text)) }
        }
        return entries
    }

    private static func formatRuleValue(_ value: AnyCodable, separator: String) -> String {
        switch value.value {
        case let s as String:
            return s
        case let arr as [Any]:
            let parts = arr.map { item -> String in
                if let s = item as? String { return s }
                if let i = item as? Int { return String(i) }
                if let d = item as? Double { return String(d) }
                if let b = item as? Bool { return b ? "true" : "false" }
                if let dict = item as? [String: Any] {
                    return dict.keys.sorted().map { "\($0)=\(dict[$0] ?? "")" }.joined(separator: ",")
                }
                return String(describing: item)
            }
            return parts.filter { !$0.isEmpty }.joined(separator: separator)
        case let i as Int:
            return String(i)
        case let d as Double:
            return String(d)
        case let b as Bool:
            return b ? "true" : "false"
        case let dict as [String: Any]:
            return dict.keys.sorted().map { "\($0)=\(dict[$0] ?? "")" }.joined(separator: "、")
        default:
            return ""
        }
    }
}

// MARK: - Responsive columns

/// 学习页的双列/单列响应式容器。
/// 内容宽度 >= 780pt 时主栏（2fr）与侧栏（1fr）并排、顶部对齐、间距 16；窄窗口回退纵向单列，主栏在前、侧栏在后。
/// 两列使用独立的手动 frame + NSStackView 自适应高度：各列按自身内容取自然高度，
/// 互不拉伸（避免主栏较长时侧栏卡片被拉高、内部 NSStackView 出现大段空白）。
/// 宽度与内容变化后重新测量并通过 intrinsicContentSize 通知外层 Auto Layout。
final class LearningColumnsView: NSView {
    static let wideBreakpoint: CGFloat = 780
    static let columnGap: CGFloat = 16

    private let mainColumn: NSStackView
    private let sideColumn: NSStackView
    private var wantedSize = NSSize(width: NSView.noIntrinsicMetric, height: 0)

    init(mainColumn: NSStackView, sideColumn: NSStackView) {
        self.mainColumn = mainColumn
        self.sideColumn = sideColumn
        super.init(frame: .zero)
        identifier = NSUserInterfaceItemIdentifier("learning.columns")
        translatesAutoresizingMaskIntoConstraints = false
        mainColumn.translatesAutoresizingMaskIntoConstraints = true
        sideColumn.translatesAutoresizingMaskIntoConstraints = true
        addSubview(mainColumn)
        addSubview(sideColumn)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override var intrinsicContentSize: NSSize { wantedSize }

    /// 内容重新渲染后由面板调用：重新测量两列高度并刷新外层约束。
    func refreshLayout() {
        needsLayout = true
        recompute()
    }

    private func measure(_ column: NSStackView, width: CGFloat) -> CGFloat {
        column.setFrameSize(NSSize(width: width, height: column.frame.height))
        column.layoutSubtreeIfNeeded()
        return ceil(column.fittingSize.height)
    }

    private func recompute() {
        let w = bounds.width
        guard w > 1 else { return }
        let wide = !sideColumn.arrangedSubviews.isEmpty && w >= Self.wideBreakpoint
        let gap = sideColumn.arrangedSubviews.isEmpty ? 0 : Self.columnGap
        let mainW = wide ? (w - gap) / 1.5 : w
        let sideW = wide ? (w - gap) / 3.0 : w
        let mainH = measure(mainColumn, width: mainW)
        let sideH = measure(sideColumn, width: sideW)
        let total = wide ? max(mainH, sideH) : mainH + gap + sideH
        if wide {
            mainColumn.frame = NSRect(x: 0, y: total - mainH, width: mainW, height: mainH)
            sideColumn.frame = NSRect(x: mainW + gap, y: total - sideH, width: sideW, height: sideH)
        } else {
            mainColumn.frame = NSRect(x: 0, y: sideH + gap, width: mainW, height: mainH)
            sideColumn.frame = NSRect(x: 0, y: 0, width: sideW, height: sideH)
        }
        if abs(wantedSize.height - total) > 0.5 {
            wantedSize = NSSize(width: NSView.noIntrinsicMetric, height: total)
            invalidateIntrinsicContentSize()
        }
    }

    override func layout() {
        super.layout()
        recompute()
    }
}

// MARK: - Panel

private struct TeachingDraft: Decodable {
    let instruction: String
    let personal: Bool
    let reply: String
}

public final class SalesLearningPanel: NSObject {
    public let view = NSStackView()
    private let client: BrainClient

    public private(set) var contacts: [BrainAllowlistContact] = []
    public private(set) var contactsStatus: String = "ready"

    private var roleId = ""
    private var roleName = ""
    private var accountId = ""
    private var status: LearningStatus?
    private var selectedScope: Set<String> = []
    private var loadToken = UUID()
    private var mutationToken = UUID()
    private var loading = false
    private var busy = false
    private var fixtureMode = false
    private var loadError: String?
    private var activityText: String?
    private var bannerMessage: String?
    private var bannerIsError = false
    private var pendingImport: PendingLearningImport?

    private struct PendingLearningImport {
        let sourceName: String
        let format: String
        let path: String
        let preview: LearningImportPreview
    }

    private let messageLabel = NSTextField(wrappingLabelWithString: "")
    private let emptyTitleLabel = NSTextField(labelWithString: L10n.t(.learningTitle))
    private let emptyDescLabel = NSTextField(wrappingLabelWithString: "")
    private let retryButton = BrainSecondaryButton(title: L10n.t(.learningRetry))
    private let refreshButton = BrainSecondaryButton(title: L10n.t(.learningRefresh))
    private let analyzeButton = BrainSecondaryButton(title: L10n.t(.learningAnalyze))
    private let pauseButton = BrainSecondaryButton(title: L10n.t(.learningPause))
    private let styleButton = BrainSecondaryButton(title: L10n.t(.learningStyleDisable))

    private let operatorValueLabel = NSTextField(labelWithString: "-")
    private let confirmValueLabel = NSTextField(labelWithString: "-")
    private let switchValueLabel = NSTextField(labelWithString: "-")
    private let styleValueLabel = NSTextField(labelWithString: "-")
    private let versionValueLabel = NSTextField(labelWithString: "-")
    private let pendingValueLabel = NSTextField(labelWithString: "0")
    private let learnedValueLabel = NSTextField(labelWithString: "0")
    private let samplesValueLabel = NSTextField(labelWithString: "0 / 0")
    private let contextLabel = NSTextField(wrappingLabelWithString: "")

    private let operatorField = NSTextField()
    private let operatorStateLabel = NSTextField(wrappingLabelWithString: "")
    private let operatorConfirmButton = BrainPrimaryButton(title: L10n.t(.learningOperatorConfirm))
    private let scopeBody = NSStackView()
    private let scopeSelectedLabel = NSTextField(labelWithString: "")
    private let scopeSaveButton = BrainSecondaryButton(title: L10n.t(.learningScopeSave))

    private let candidatesBody = NSStackView()
    private let learnedBody = NSStackView()
    private let versionsBody = NSStackView()
    private let recordsBody = NSStackView()
    private let importPreviewBody = NSStackView()
    private let pickImportButton = BrainSecondaryButton(title: L10n.t(.learningImportPick))
    private let stylePreviewField = NSTextField()
    private let stylePreviewButton = BrainSecondaryButton(title: L10n.t(.learningPreviewTryButton))
    private let stylePreviewBody = NSStackView()
    private var stylePreview: LearningStylePreview?

    private let demoCustomerField = NSTextField()
    private let demoReplyField = NSTextField()
    private let demoSceneField = NSTextField()
    private let demoAddButton = BrainPrimaryButton(title: L10n.t(.learningDemoAdd))

    private var emptyBox: NSBox!
    private let mainColumn = NSStackView()
    private let sideColumn = NSStackView()
    private var columnsView: LearningColumnsView!
    private var confirmPill: NSView?
    private var switchPill: NSView?
    private var stylePill: NSView?
    private var samplesPill: NSView?

    public init(client: BrainClient) {
        self.client = client
        super.init()
        setupView()
        renderAll()
    }

    // MARK: View setup

    private let teaching = NSTextField()
    private let organize = BrainSecondaryButton(title: "整理一下", target:nil,action:nil)
    private let autoMode = NSButton(checkboxWithTitle:"自动回复",target:nil,action:nil)
    private let salesMode = NSButton(checkboxWithTitle:"销售助手",target:nil,action:nil)
    private let more = NSButton(title:"学习设置与历史",target:nil,action:nil)
    private var advanced: [NSView] = []
    private var expanded = false
    private func buildTeaching() {
        let body = NSStackView()
        body.orientation = .vertical
        body.spacing = 10
        body.alignment = .leading
        teaching.placeholderString = "例如，以后约时间，先问对方哪天方便"
        teaching.identifier = NSUserInterfaceItemIdentifier("learning.teach")
        organize.target = self
        organize.action = #selector(prepareTeaching)
        autoMode.target = self
        autoMode.action = #selector(toggleAutoHabits)
        salesMode.target = self
        salesMode.action = #selector(toggleStyleTapped)
        more.target = self
        more.action = #selector(toggleAdvanced)
        appendFullWidth(agentInput(teaching),to:body)
        appendFullWidth(horizontalStack([salesMode,autoMode,spacerView(),organize]),to:body)
        appendFullWidth(sectionBox(title:"我来教它",desc:"说说你希望助手怎么回复。确认后，下次回复就能用。",body:body),to:mainColumn)
    }
    @objc private func toggleAdvanced() {
        expanded.toggle()
        advanced.forEach { $0.isHidden = !expanded }
        renderCandidates()
        renderLearned()
        more.title = expanded ? "收起设置" : "学习设置与历史"
        columnsView?.refreshLayout()
    }
    @objc private func toggleAutoHabits() {
        guard let setup = status?.setup else { return }
        let enabled = autoMode.state == .on
        runMutation("已更新自动回复设置") { client,role in
            try client.learningDecode(LearningStatus.self,"brain-learning-auto",["role_id":role,"enabled":enabled,"account_id":setup.accountId])
        }
    }
    @objc private func clearDraftPreview(_ sender:NSPopUpButton) {
        (sender.superview?.viewWithTag(9021) as? NSTextField)?.stringValue = ""
    }
    @objc private func prepareTeaching() {
        let text = teaching.stringValue.trimmingCharacters(in:.whitespacesAndNewlines)
        guard !text.isEmpty, !busy, !fixtureMode, let setup = status?.setup else { return }
        guard setup.operatorConfirmed && setup.enabled else {
            if !expanded { toggleAdvanced() }
            bannerMessage = "请先在学习设置中确认使用人并开启学习。无需选择聊天样本。"
            renderMessage()
            return
        }
        compose(text, setup:setup, example:"", selected:nil)
    }
    private func compose(_ text:String,setup:LearningSetup,example:String,selected:String?) {
        let role = roleId, api = client, token = UUID()
        mutationToken = token
        busy = true
        bannerMessage = example.isEmpty ? "正在整理…" : "正在试写…"
        bannerIsError = false
        renderAll()
        DispatchQueue.global(qos:.userInitiated).async { [weak self] in
            let result = Result { () throws -> (TeachingDraft,[FriendMemoryFriend]) in
                let draft = try api.learningDecode(TeachingDraft.self,"brain-learning-compose",["role_id":role,"account_id":setup.accountId,"instruction":text,"example":example])
                let list = try api.fetchFriendMemoryList(roleId:role)
                guard list.accountId == setup.accountId else { throw NSError(domain:"Wbot",code:1) }
                return (draft,list.friends.sorted { ($0.recent ?? 0) > ($1.recent ?? 0) })
            }
            DispatchQueue.main.async {
                guard let self = self, self.mutationToken == token, self.roleId == role else { return }
                self.busy = false
                self.bannerMessage = nil
                self.renderAll()
                switch result {
                case .failure:
                    self.bannerMessage = "整理失败，请检查模型和登录账号。输入已保留。"
                    self.bannerIsError = true
                    self.renderMessage()
                case .success(let (draft,friends)):
                    self.confirmTeaching(example.isEmpty ? draft.instruction : text,setup:setup,friends:friends,selected:selected ?? (draft.personal ? "?" : ""),example:example,reply:draft.reply)
                }
            }
        }
    }
    private func confirmTeaching(_ text:String,setup:LearningSetup,friends:[FriendMemoryFriend],selected:String,example:String,reply:String) {
        let alert = NSAlert()
        alert.messageText = "确认回复习惯"
        alert.informativeText = "修改内容或范围后可以重新试写。试写不会发送到微信。"
        let box = NSView(frame:NSRect(x:0,y:0,width:360,height:212))
        let rule = NSTextField(wrappingLabelWithString:text)
        rule.isEditable = true
        rule.isSelectable = true
        rule.isBordered = true
        rule.drawsBackground = true
        rule.backgroundColor = .textBackgroundColor
        rule.frame = NSRect(x:0,y:152,width:360,height:60)
        let scope = NSPopUpButton(frame:NSRect(x:0,y:118,width:360,height:28))
        scope.addItems(withTitles:["当前助手 · " + roleName,"请选择一位好友"] + friends.map { $0.displayName + " · " + $0.contactId })
        scope.selectItem(at:selected.isEmpty ? 0 : (friends.firstIndex(where:{$0.contactId == selected}).map{$0+2} ?? 1))
        let input = NSTextField(frame:NSRect(x:0,y:85,width:360,height:26))
        input.placeholderString = "试写时填入对方的消息（可选）"
        input.stringValue = example
        let preview = NSTextField(wrappingLabelWithString:reply.isEmpty ? "" : "试写示例 · " + reply)
        preview.frame = NSRect(x:0,y:0,width:360,height:80)
        preview.isSelectable = true
        [rule,scope,input,preview].forEach { box.addSubview($0) }
        alert.accessoryView = box
        let tokens = [rule,input].map { field in
            NotificationCenter.default.addObserver(forName:NSText.didChangeNotification,object:nil,queue:.main) { _ in
                if field.currentEditor() != nil { preview.stringValue = "" }
            }
        }
        defer { tokens.forEach { NotificationCenter.default.removeObserver($0) } }
        scope.target = self
        scope.action = #selector(clearDraftPreview(_:))
        preview.tag = 9021
        alert.addButton(withTitle:"确认使用")
        alert.addButton(withTitle:"试试看")
        alert.addButton(withTitle:"取消")
        while true {
            let response = alert.runModal()
            guard response == .alertFirstButtonReturn || response == .alertSecondButtonReturn,
                status?.setup.accountId == setup.accountId, status?.setup.operatorId == setup.operatorId, roleId == setup.roleId else { return }
            let content = rule.stringValue.trimmingCharacters(in:.whitespacesAndNewlines)
            let index = scope.indexOfSelectedItem
            guard !content.isEmpty, index != 1, index >= 0 else { alert.informativeText = "请填写习惯并选择适用对象。"; continue }
            let id = index == 0 ? "" : friends[index-2].contactId
            let message = input.stringValue.trimmingCharacters(in:.whitespacesAndNewlines)
            if response == .alertSecondButtonReturn {
                guard !message.isEmpty else { alert.informativeText = "请先填写一条用于试写的消息。"; continue }
                compose(content,setup:setup,example:message,selected:id)
                return
            }
            teaching.stringValue = content
            runMutation(id.isEmpty ? "已学会，可在下方管理" : "已保存到这位好友的记忆",also:{ [weak self] in self?.teaching.stringValue = "" }) { client,role in
                if !id.isEmpty {
                    try client.addFriendMemory(roleId:role,contactId:id,category:"communication",content:content,account:setup.accountId)
                    return try client.fetchLearningStatus(roleId:role)
                }
                return try client.learningDecode(LearningStatus.self,"brain-learning-teach",["role_id":role,"account_id":setup.accountId,"operator_id":setup.operatorId,"confirmed":true,"instruction":content])
            }
            return
        }
    }

    private func setupView() {
        view.orientation = .vertical
        view.alignment = .leading
        view.spacing = 14
        view.translatesAutoresizingMaskIntoConstraints = false
        view.identifier = NSUserInterfaceItemIdentifier("learning.panel")

        messageLabel.font = .systemFont(ofSize: 12)
        messageLabel.textColor = Theme.Colors.textSecondary
        messageLabel.maximumNumberOfLines = 2
        messageLabel.isHidden = true
        messageLabel.identifier = NSUserInterfaceItemIdentifier("learning.message")
        appendFullWidth(messageLabel, to: view)

        buildEmptyBox()

        for (column, identifier) in [(mainColumn, "learning.mainColumn"), (sideColumn, "learning.sideColumn")] {
            column.orientation = .vertical
            column.alignment = .leading
            column.spacing = 14
            column.translatesAutoresizingMaskIntoConstraints = false
            column.identifier = NSUserInterfaceItemIdentifier(identifier)
        }
        buildTeaching()
        buildCandidatesBox()
        buildLearnedBox()
        appendFullWidth(more, to:mainColumn)
        let count = mainColumn.arrangedSubviews.count
        buildOverviewBox()
        buildSetupBox()
        buildImportDemoBox()
        buildVersionsBox()
        buildRecordsBox()
        advanced = Array(mainColumn.arrangedSubviews.dropFirst(count))
        advanced.forEach { $0.isHidden = true }
        columnsView = LearningColumnsView(mainColumn: mainColumn, sideColumn: sideColumn)
        appendFullWidth(columnsView, to: view)
    }

    private func buildEmptyBox() {
        emptyTitleLabel.font = ThemePageStyle.sectionFont
        emptyTitleLabel.textColor = Theme.Colors.textPrimary
        emptyDescLabel.font = .systemFont(ofSize: 12)
        emptyDescLabel.textColor = Theme.Colors.textSecondary
        emptyDescLabel.maximumNumberOfLines = 0
        retryButton.target = self
        retryButton.action = #selector(retryTapped)
        retryButton.identifier = NSUserInterfaceItemIdentifier("learning.retry")
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        appendFullWidth(emptyTitleLabel, to: stack)
        appendFullWidth(emptyDescLabel, to: stack)
        appendFullWidth(horizontalStack([retryButton, spacerView()]), to: stack)
        emptyBox = card(stack)
        emptyBox.identifier = NSUserInterfaceItemIdentifier("learning.empty")
        appendFullWidth(emptyBox, to: view)
    }

    private func buildOverviewBox() {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        let title = ThemePageStyle.sectionTitle(L10n.t(.learningTitle))
        title.setContentHuggingPriority(.required, for: .horizontal)
        refreshButton.target = self
        refreshButton.action = #selector(refreshTapped)
        refreshButton.identifier = NSUserInterfaceItemIdentifier("learning.refresh")
        appendFullWidth(horizontalStack([title, spacerView(), refreshButton]), to: stack)
        contextLabel.font = .systemFont(ofSize: 11)
        contextLabel.textColor = Theme.Colors.textSecondary
        contextLabel.maximumNumberOfLines = 2
        appendFullWidth(contextLabel, to: stack)
        let metrics = metricRow([
            metricCell(operatorValueLabel, .learningOverviewOperator),
            metricCell(versionValueLabel, .learningOverviewVersion),
            metricCell(pendingValueLabel, .learningOverviewPending),
            metricCell(learnedValueLabel, .learningOverviewLearned),
        ])
        appendFullWidth(metrics, to: stack)
        confirmPill = pillView(confirmValueLabel)
        switchPill = pillView(switchValueLabel)
        stylePill = pillView(styleValueLabel)
        samplesPill = pillView(samplesValueLabel)
        let statusRow = horizontalStack([confirmPill!, switchPill!, stylePill!, samplesPill!, spacerView()])
        statusRow.spacing = 6
        appendFullWidth(statusRow, to: stack)
        analyzeButton.target = self
        analyzeButton.action = #selector(analyzeTapped)
        analyzeButton.identifier = NSUserInterfaceItemIdentifier("learning.analyze")
        pauseButton.target = self
        pauseButton.action = #selector(togglePauseTapped)
        pauseButton.identifier = NSUserInterfaceItemIdentifier("learning.togglePause")
        styleButton.target = self
        styleButton.action = #selector(toggleStyleTapped)
        styleButton.identifier = NSUserInterfaceItemIdentifier("learning.toggleStyle")
        let controls = horizontalStack([spacerView(), pauseButton, styleButton, analyzeButton])
        appendFullWidth(controls, to: stack)
        let hint = captionLabel(L10n.t(.learningSwitchHint))
        hint.font = .systemFont(ofSize: 11)
        appendFullWidth(hint, to: stack)
        let box = card(stack)
        box.identifier = NSUserInterfaceItemIdentifier("learning.overview")
        appendFullWidth(box, to: mainColumn)
    }

    private func buildSetupBox() {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 9
        appendFullWidth(ThemePageStyle.sectionTitle(L10n.t(.learningSetupTitle)), to: stack)
        appendFullWidth(fieldLabel(L10n.t(.learningOperatorLabel)), to: stack)
        operatorField.placeholderString = L10n.t(.learningDefaultOperator)
        operatorField.font = .systemFont(ofSize: 13)
        operatorField.stringValue = L10n.t(.learningDefaultOperator)
        operatorField.identifier = NSUserInterfaceItemIdentifier("learning.operator")
        appendFullWidth(agentInput(operatorField), to: stack)
        operatorStateLabel.font = .systemFont(ofSize: 12)
        operatorStateLabel.textColor = Theme.Colors.textSecondary
        operatorStateLabel.maximumNumberOfLines = 2
        appendFullWidth(operatorStateLabel, to: stack)
        operatorConfirmButton.target = self
        operatorConfirmButton.action = #selector(confirmOperatorTapped)
        operatorConfirmButton.identifier = NSUserInterfaceItemIdentifier("learning.operator.confirm")
        appendFullWidth(horizontalStack([operatorConfirmButton, spacerView()]), to: stack)
        appendFullWidth(captionLabel(L10n.t(.learningOperatorHint)), to: stack)
        appendFullWidth(separator(), to: stack)
        appendFullWidth(fieldLabel(L10n.t(.learningScopeTitle)), to: stack)
        appendFullWidth(captionLabel(L10n.t(.learningScopeDesc)), to: stack)
        scopeBody.orientation = .vertical
        scopeBody.alignment = .leading
        scopeBody.spacing = 4
        scopeBody.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(scopeBody)
        scopeBody.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        scopeSelectedLabel.font = .systemFont(ofSize: 11)
        scopeSelectedLabel.textColor = Theme.Colors.textSecondary
        scopeSaveButton.target = self
        scopeSaveButton.action = #selector(saveScopeTapped)
        scopeSaveButton.identifier = NSUserInterfaceItemIdentifier("learning.scope.save")
        appendFullWidth(horizontalStack([scopeSelectedLabel, spacerView(), scopeSaveButton]), to: stack)
        let box = card(stack)
        box.identifier = NSUserInterfaceItemIdentifier("learning.setup")
        appendFullWidth(box, to: mainColumn)
    }

    private func buildCandidatesBox() {
        let box = sectionBox(title: "等我确认",
                             desc: "从授权的聊天中整理，确认后才会使用。", body: candidatesBody,
                             identifier: "learning.candidates")
        appendFullWidth(box, to: mainColumn)
    }

    private func buildLearnedBox() {
        stylePreviewField.placeholderString = L10n.t(.learningPreviewTryPlaceholder)
        stylePreviewField.font = .systemFont(ofSize: 13)
        stylePreviewField.identifier = NSUserInterfaceItemIdentifier("learning.preview.input")
        stylePreviewButton.target = self
        stylePreviewButton.action = #selector(stylePreviewTapped)
        stylePreviewButton.identifier = NSUserInterfaceItemIdentifier("learning.preview.button")
        stylePreviewBody.orientation = .vertical
        stylePreviewBody.alignment = .leading
        stylePreviewBody.spacing = 6
        stylePreviewBody.translatesAutoresizingMaskIntoConstraints = false
        let box = sectionBox(title: "已经学会",
                             desc: "这里管理通用习惯。个人偏好请到好友记忆中查看。", body: learnedBody,
                             identifier: "learning.learned")
        appendFullWidth(box, to: mainColumn)
    }

    private func buildVersionsBox() {
        let box = sectionBox(title: L10n.t(.learningVersionsTitle),
                             desc: L10n.t(.learningVersionsDesc), body: versionsBody,
                             identifier: "learning.versions")
        appendFullWidth(box, to: mainColumn)
    }

    private func buildRecordsBox() {
        let box = sectionBox(title: L10n.t(.learningRecordsTitle),
                             desc: L10n.t(.learningRecordsDesc), body: recordsBody,
                             identifier: "learning.records")
        appendFullWidth(box, to: mainColumn)
    }

    /// 导入与手工示范合并为侧栏的一张「导入与示范」卡，两个小节仍各自保留完整的控件与文案。
    private func buildImportDemoBox() {
        let importStack = NSStackView()
        importStack.orientation = .vertical
        importStack.alignment = .leading
        importStack.spacing = 8
        importStack.identifier = NSUserInterfaceItemIdentifier("learning.import")
        appendFullWidth(ThemePageStyle.sectionTitle(L10n.t(.learningImportTitle)), to: importStack)
        let importDesc = captionLabel(L10n.t(.learningImportDesc))
        importDesc.font = .systemFont(ofSize: 11)
        appendFullWidth(importDesc, to: importStack)
        pickImportButton.target = self
        pickImportButton.action = #selector(pickImportFile)
        pickImportButton.identifier = NSUserInterfaceItemIdentifier("learning.import.pick")
        appendFullWidth(horizontalStack([pickImportButton, spacerView()]), to: importStack)
        importPreviewBody.orientation = .vertical
        importPreviewBody.alignment = .leading
        importPreviewBody.spacing = 6
        importPreviewBody.translatesAutoresizingMaskIntoConstraints = false
        importStack.addArrangedSubview(importPreviewBody)
        importPreviewBody.widthAnchor.constraint(equalTo: importStack.widthAnchor).isActive = true

        let demoStack = NSStackView()
        demoStack.orientation = .vertical
        demoStack.alignment = .leading
        demoStack.spacing = 8
        demoStack.identifier = NSUserInterfaceItemIdentifier("learning.demo")
        let demoTitle = ThemePageStyle.sectionTitle(L10n.t(.learningDemoTitle))
        demoTitle.font = .systemFont(ofSize: 13, weight: .semibold)
        appendFullWidth(demoTitle, to: demoStack)
        let demoDesc = captionLabel(L10n.t(.learningDemoDesc))
        demoDesc.font = .systemFont(ofSize: 11)
        appendFullWidth(demoDesc, to: demoStack)
        demoCustomerField.placeholderString = L10n.t(.learningDemoCustomerPlaceholder)
        demoReplyField.placeholderString = L10n.t(.learningDemoReplyPlaceholder)
        demoSceneField.placeholderString = L10n.t(.learningDemoScenePlaceholder)
        for field in [demoCustomerField, demoReplyField, demoSceneField] {
            field.font = .systemFont(ofSize: 13)
        }
        demoCustomerField.identifier = NSUserInterfaceItemIdentifier("learning.demo.customer")
        demoReplyField.identifier = NSUserInterfaceItemIdentifier("learning.demo.reply")
        demoSceneField.identifier = NSUserInterfaceItemIdentifier("learning.demo.scene")
        appendFullWidth(fieldLabel(L10n.t(.learningDemoCustomerLabel)), to: demoStack)
        appendFullWidth(agentInput(demoCustomerField), to: demoStack)
        appendFullWidth(fieldLabel(L10n.t(.learningDemoReplyLabel)), to: demoStack)
        appendFullWidth(agentInput(demoReplyField), to: demoStack)
        appendFullWidth(fieldLabel(L10n.t(.learningDemoSceneLabel)), to: demoStack)
        appendFullWidth(agentInput(demoSceneField), to: demoStack)
        demoAddButton.target = self
        demoAddButton.action = #selector(addDemoTapped)
        demoAddButton.identifier = NSUserInterfaceItemIdentifier("learning.demo.add")
        appendFullWidth(horizontalStack([demoAddButton, spacerView()]), to: demoStack)

        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        appendFullWidth(importStack, to: stack)
        appendFullWidth(separator(), to: stack)
        appendFullWidth(demoStack, to: stack)
        let box = card(stack)
        box.identifier = NSUserInterfaceItemIdentifier("learning.importDemo")
        appendFullWidth(box, to: mainColumn)
    }

    private func sectionBox(title: String, desc: String, body: NSStackView, identifier: String? = nil) -> NSBox {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        appendFullWidth(ThemePageStyle.sectionTitle(title), to: stack)
        if !desc.isEmpty { appendFullWidth(captionLabel(desc), to: stack) }
        body.orientation = .vertical
        body.alignment = .leading
        body.spacing = 8
        body.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(body)
        body.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        let box = card(stack)
        if let identifier = identifier {
            box.identifier = NSUserInterfaceItemIdentifier(identifier)
        }
        return box
    }

    // MARK: Binding & lifecycle

    public func bind(roleId: String, roleName: String, accountId: String?) {
        let changed = self.roleId != roleId || self.accountId != (accountId ?? "")
        self.roleId = roleId
        self.roleName = roleName
        self.accountId = accountId ?? ""
        fixtureMode = false
        if changed {
            mutationToken = UUID()
            teaching.stringValue = ""
            status = nil
            pendingImport = nil
            selectedScope = []
            bannerMessage = nil
            bannerIsError = false
            loadError = nil
            loading = false
            busy = false
            activityText = nil
            operatorField.stringValue = L10n.t(.learningDefaultOperator)
            demoCustomerField.stringValue = ""
            demoReplyField.stringValue = ""
            demoSceneField.stringValue = ""
            stylePreview = nil
            stylePreviewField.stringValue = ""
            renderAll()
        }
        if !roleId.isEmpty { refresh() } else { renderAll() }
    }

    public func clear() {
        roleId = ""
        roleName = ""
        accountId = ""
        loadToken = UUID()
        mutationToken = UUID()
        status = nil
        pendingImport = nil
        selectedScope = []
        bannerMessage = nil
        bannerIsError = false
        loadError = nil
        loading = false
        busy = false
        activityText = nil
        fixtureMode = false
        stylePreview = nil
        stylePreviewField.stringValue = ""
        operatorField.stringValue = L10n.t(.learningDefaultOperator)
        renderAll()
    }

    public func updateContacts(_ newContacts: [BrainAllowlistContact], status newStatus: String) {
        let changed = contacts != newContacts || contactsStatus != newStatus
        contacts = newContacts
        contactsStatus = newStatus
        if changed {
            let groupIds = Set(newContacts.filter { $0.chatKind == "group" }.map { $0.contactId })
            if !groupIds.isEmpty { selectedScope.subtract(groupIds) }
            renderSetup()
        }
    }

    /// Test/fixture hook: apply a synthetic status without touching the control service.
    public func applyFixture(status: LearningStatus, contacts: [BrainAllowlistContact] = [],
                             roleName: String = "fixture") {
        fixtureMode = true
        self.contacts = contacts
        self.contactsStatus = "ready"
        self.roleId = status.setup.roleId.isEmpty ? "fixture_role" : status.setup.roleId
        self.roleName = roleName
        self.accountId = status.setup.accountId
        self.bannerMessage = nil
        self.bannerIsError = false
        self.loadError = nil
        self.loading = false
        self.busy = false
        self.activityText = nil
        self.pendingImport = nil
        self.applyStatus(status)
    }

    public func refresh() {
        guard !fixtureMode else { return }
        guard !roleId.isEmpty else {
            status = nil
            renderAll()
            return
        }
        let role = roleId
        let token = UUID()
        loadToken = token
        loading = true
        loadError = nil
        activityText = L10n.t(.learningLoading)
        renderAll()
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.fetchLearningStatus(roleId: role) }
            DispatchQueue.main.async {
                guard let self = self, self.loadToken == token, self.roleId == role else { return }
                self.loading = false
                self.activityText = nil
                switch result {
                case .success(let payload):
                    self.loadError = nil
                    self.applyStatus(payload)
                case .failure(let error):
                    self.loadError = error.localizedDescription
                    self.renderAll()
                }
            }
        }
    }

    private func applyStatus(_ newStatus: LearningStatus) {
        status = newStatus
        let groupIds = Set(contacts.filter { $0.chatKind == "group" }.map { $0.contactId })
        selectedScope = Set(newStatus.setup.scope).subtracting(groupIds)
        stylePreview = nil
        let op = newStatus.setup.operatorId.trimmingCharacters(in: .whitespacesAndNewlines)
        operatorField.stringValue = op.isEmpty ? L10n.t(.learningDefaultOperator) : op
        renderAll()
    }

    private func runMutation(_ successMessage: String, also: (() -> Void)? = nil,
                             _ action: @escaping (BrainClient, String) throws -> LearningStatus) {
        guard !fixtureMode, !busy, !roleId.isEmpty else { return }
        let role = roleId
        busy = true
        bannerMessage = nil
        bannerIsError = false
        let token = UUID()
        mutationToken = token
        let client = self.client
        renderAll()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try action(client, role) }
            DispatchQueue.main.async {
                guard let self = self, self.mutationToken == token, self.roleId == role else { return }
                self.busy = false
                switch result {
                case .success(let payload):
                    also?()
                    self.bannerMessage = successMessage
                    self.bannerIsError = false
                    self.loadError = nil
                    self.applyStatus(payload)
                case .failure(let error):
                    self.bannerMessage = error.localizedDescription
                    self.bannerIsError = true
                    self.renderAll()
                }
            }
        }
    }

    // MARK: Rendering

    private func renderAll() {
        organize.isEnabled = !busy && !loading && !fixtureMode
        teaching.isEnabled = !busy
        autoMode.state = status?.setup.autoHabits == true ? .on : .off
        salesMode.state = status?.setup.styleEnabled == true ? .on : .off
        autoMode.isEnabled = organize.isEnabled
        salesMode.isEnabled = organize.isEnabled
        renderMessage()
        renderEmptyState()
        guard status != nil else { return }
        renderOverview()
        renderSetup()
        renderCandidates()
        renderLearned()
        renderVersions()
        renderRecords()
        renderImportPreview()
        columnsView?.refreshLayout()
    }

    private func renderMessage() {
        let text: String
        let color: NSColor
        if let banner = bannerMessage, !banner.isEmpty {
            text = banner
            color = bannerIsError ? .systemRed : Theme.Colors.statusNormalText
        } else if let activity = activityText, !activity.isEmpty {
            text = activity
            color = Theme.Colors.textSecondary
        } else if let error = loadError, !error.isEmpty {
            text = L10n.t(.learningLoadErrorFmt, error)
            color = .systemRed
        } else {
            text = ""
            color = Theme.Colors.textSecondary
        }
        messageLabel.stringValue = text
        messageLabel.textColor = color
        messageLabel.isHidden = text.isEmpty
    }

    private func renderEmptyState() {
        let hasStatus = status != nil
        emptyBox.isHidden = hasStatus
        columnsView?.isHidden = !hasStatus
        guard !hasStatus else { return }
        emptyTitleLabel.stringValue = L10n.t(.learningTitle)
        let desc: String
        if roleId.isEmpty {
            desc = L10n.t(.learningErrorNoRole)
        } else if loading {
            desc = L10n.t(.learningLoading)
        } else {
            desc = L10n.t(.learningEmptyHint)
        }
        emptyDescLabel.stringValue = desc
        retryButton.isHidden = roleId.isEmpty || loading
        retryButton.isEnabled = !loading && !busy && !roleId.isEmpty
    }

    private func renderOverview() {
        guard let status = status else { return }
        let setup = status.setup
        let samples = status.samples
        operatorValueLabel.stringValue = setup.operatorId.isEmpty ? L10n.t(.learningDefaultOperator) : setup.operatorId
        let confirmValue = L10n.t(setup.operatorConfirmed ? .learningConfirmedYes : .learningConfirmedNo)
        applyPill(confirmPill, label: confirmValueLabel,
                  text: "\(L10n.t(.learningOperatorLabel))\(pillSeparator)\(confirmValue)",
                  tone: setup.operatorConfirmed ? .normal : .warning)
        let switchValue: String
        let switchTone: PillTone
        if !setup.enabled {
            switchValue = L10n.t(.learningSwitchOff)
            switchTone = .neutral
        } else if setup.paused {
            switchValue = L10n.t(.learningSwitchPaused)
            switchTone = .warning
        } else {
            switchValue = L10n.t(.learningSwitchOn)
            switchTone = .normal
        }
        applyPill(switchPill, label: switchValueLabel,
                  text: "\(L10n.t(.learningTab))\(pillSeparator)\(switchValue)", tone: switchTone)
        let styleValue = L10n.t(setup.styleEnabled ? .learningStyleOn : .learningStyleOff)
        applyPill(stylePill, label: styleValueLabel,
                  text: "\(L10n.t(.learningOverviewStyle))\(pillSeparator)\(styleValue)",
                  tone: setup.styleEnabled ? .brand : .neutral)
        versionValueLabel.stringValue = setup.activeVersion > 0 ? "v\(setup.activeVersion)" : L10n.t(.learningNoVersion)
        pendingValueLabel.stringValue = "\(status.candidates.count)"
        learnedValueLabel.stringValue = "\(status.learned.filter { $0.status == "approved" }.count)"
        let samplesText = "\(shortLocalized("样本", "Samples")) \(samples.total) / \(samples.approved)"
        applyPill(samplesPill, label: samplesValueLabel, text: samplesText, tone: .neutral)
        let samplesHelp = "\(L10n.t(.learningOverviewSamples)) \(samples.total) / \(samples.approved)"
        samplesPill?.toolTip = samplesHelp
        samplesPill?.setAccessibilityLabel(samplesHelp)
        let updated = LearningLogic.formattedTime(setup.updatedAt)
        contextLabel.stringValue = L10n.t(.learningContextFmt,
                                          roleName.isEmpty ? "-" : roleName,
                                          accountId.isEmpty ? "-" : accountId,
                                          updated.isEmpty ? "-" : updated)
        pauseButton.title = !setup.enabled ? L10n.t(.learningEnable)
            : (setup.paused ? L10n.t(.learningResume) : L10n.t(.learningPause))
        styleButton.title = setup.styleEnabled ? L10n.t(.learningStyleDisable) : L10n.t(.learningStyleEnable)
        let enabled = !busy && !loading
        refreshButton.isEnabled = enabled && !roleId.isEmpty
        analyzeButton.isEnabled = enabled
        pauseButton.isEnabled = enabled
        styleButton.isEnabled = enabled
    }

    private func renderSetup() {
        guard let status = status else { return }
        let setup = status.setup
        let op = setup.operatorId.isEmpty ? L10n.t(.learningDefaultOperator) : setup.operatorId
        operatorStateLabel.stringValue = L10n.t(.learningOperatorStateFmt, op,
            L10n.t(setup.operatorConfirmed ? .learningConfirmedYes : .learningConfirmedNo))
        operatorConfirmButton.isEnabled = !busy
        clear(scopeBody)
        if contactsStatus == "unavailable" {
            appendFullWidth(captionLabel(L10n.t(.learningScopeUnavailable)), to: scopeBody)
        } else if contacts.isEmpty {
            appendFullWidth(captionLabel(L10n.t(.learningScopeEmpty)), to: scopeBody)
        } else {
            for (index, contact) in contacts.enumerated() {
                let isGroup = contact.chatKind == "group"
                let kind = isGroup ? L10n.t(.kindGroup) : L10n.t(.kindPrivate)
                let name = contact.displayName.isEmpty ? contact.contactId : contact.displayName
                let title = isGroup ? "\(name) · \(kind) · \(L10n.t(.learningScopeGroupDisabled))" : "\(name) · \(kind)"
                let check = NSButton(checkboxWithTitle: title, target: self, action: #selector(scopeToggled(_:)))
                check.font = .systemFont(ofSize: 12)
                check.tag = index
                check.isEnabled = !isGroup
                check.state = (!isGroup && selectedScope.contains(contact.contactId)) ? .on : .off
                check.cell?.lineBreakMode = .byTruncatingTail
                check.setContentCompressionResistancePriority(.init(1), for: .horizontal)
                check.toolTip = title
                check.identifier = NSUserInterfaceItemIdentifier("learning.scope.\(contact.contactId)")
                appendFullWidth(check, to: scopeBody)
            }
        }
        updateScopeSummary()
        scopeSaveButton.isEnabled = !busy && contactsStatus != "unavailable" && !contacts.isEmpty
    }

    private func updateScopeSummary() {
        let count = contacts.filter { $0.chatKind != "group" && selectedScope.contains($0.contactId) }.count
        scopeSelectedLabel.stringValue = L10n.t(.learningScopeSelectedFmt, count)
    }

    private func renderCandidates() {
        clear(candidatesBody)
        guard let status = status else { return }
        let candidates = status.candidates
        guard !candidates.isEmpty else {
            appendFullWidth(label("暂时没有需要确认的建议。你可以直接教我一句。",
                                  font: .systemFont(ofSize: 13, weight: .medium),
                                  color: Theme.Colors.textPrimary), to: candidatesBody)
            let analyze = BrainSecondaryButton(title: "从聊天中整理", target: self, action: #selector(analyzeTapped))
            analyze.isEnabled = !busy
            analyze.identifier = NSUserInterfaceItemIdentifier("learning.candidates.analyze")
            appendFullWidth(horizontalStack([spacerView(), analyze]), to: candidatesBody)
            return
        }
        for (index, item) in candidates.enumerated() {
            appendFullWidth(candidateRow(item, index: index), to: candidatesBody)
            if index < candidates.count - 1 { appendFullWidth(separator(), to: candidatesBody) }
        }
    }

    private func candidateRow(_ item: LearningItem, index: Int) -> NSStackView {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        let needsReview = item.status == "needs_review"
        var headViews: [NSView] = [tagView(LearningLogic.kindTitle(item.kind),
                                           color: Theme.Colors.brand, background: Theme.Colors.brandLight)]
        if !item.scene.isEmpty && item.scene != "general" && expanded {
            headViews.append(sceneTag(L10n.t(.learningCandidateSceneFmt, item.scene)))
        }
        headViews.append(tagView(L10n.t(.learningSampleStatusNeedsReview),
                                 color: needsReview ? Theme.Colors.statusWarningText : Theme.Colors.statusInactiveText,
                                 background: needsReview ? Theme.Colors.statusWarningBg : Theme.Colors.statusInactiveBg))
        headViews.append(spacerView())
        if item.updatedAt > 0 {
            let updated = NSTextField(labelWithString: L10n.t(.learningCandidateUpdatedFmt, LearningLogic.formattedTime(item.updatedAt)))
            updated.font = .systemFont(ofSize: 11)
            updated.textColor = Theme.Colors.textSecondary
            updated.lineBreakMode = .byTruncatingTail
            updated.setContentHuggingPriority(.required, for: .horizontal)
            updated.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
            headViews.append(updated)
        }
        let header = horizontalStack(headViews)
        header.spacing = 6
        appendFullWidth(header, to: stack)
        appendFullWidth(label(item.title.isEmpty ? L10n.t(.learningUntitled) : item.title,
                              font: .systemFont(ofSize: 13, weight: .semibold),
                              color: Theme.Colors.textPrimary), to: stack)
        if !item.description.isEmpty && item.title != item.description {
            let description = label(item.description, font: .systemFont(ofSize: 12),
                                    color: Theme.Colors.textPrimary, maxLines: 2)
            description.toolTip = item.description
            appendFullWidth(description, to: stack)
        }
        if expanded { appendFullWidth(statsChipsRow(for: item), to: stack) }
        let risk = item.risk.trimmingCharacters(in: .whitespacesAndNewlines)
        if needsReview || !risk.isEmpty {
            var parts: [String] = []
            if needsReview { parts.append(L10n.t(.learningCandidateNeedsReview)) }
            if !risk.isEmpty { parts.append(L10n.t(.learningCandidateRiskFmt, risk)) }
            let warningText = parts.joined(separator: " · ")
            let warning = label(warningText,
                                  font: .systemFont(ofSize: 12, weight: .medium),
                                  color: .systemOrange)
            warning.toolTip = warningText
            appendFullWidth(warning, to: stack)
        }
        for entry in LearningLogic.ruleEntries(from: item.rule) {
            appendFullWidth(ruleRow(label: entry.label, value: entry.value), to: stack)
        }
        let evidence = item.evidence.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if !evidence.isEmpty {
            let evidenceText = L10n.t(.learningCandidateEvidenceFmt,
                                      evidence.prefix(3).joined(separator: "；"))
            let evidenceLabel = label(evidenceText, font: .systemFont(ofSize: 11),
                                      color: Theme.Colors.textSecondary, maxLines: 2)
            evidenceLabel.toolTip = evidence.joined(separator: "\n")
            appendFullWidth(evidenceLabel, to: stack)
        }
        let edit = BrainSecondaryButton(title: L10n.t(.learningCandidateEdit), target: self, action: #selector(editCandidate(_:)))
        edit.tag = index
        edit.isEnabled = !busy
        edit.identifier = NSUserInterfaceItemIdentifier("learning.candidate.edit.\(item.candidateId)")
        let reject = BrainSecondaryButton(title: L10n.t(.learningCandidateReject), target: self, action: #selector(rejectCandidate(_:)))
        reject.tag = index
        reject.isEnabled = !busy
        reject.identifier = NSUserInterfaceItemIdentifier("learning.candidate.reject.\(item.candidateId)")
        let approve = BrainPrimaryButton(title: L10n.t(.learningCandidateApprove), target: self, action: #selector(approveCandidate(_:)))
        approve.tag = index
        approve.isEnabled = !busy
        approve.identifier = NSUserInterfaceItemIdentifier("learning.candidate.approve.\(item.candidateId)")
        appendFullWidth(horizontalStack([spacerView(), edit, reject, approve]), to: stack)
        return stack
    }

    private func renderLearned() {
        clear(learnedBody)
        guard let status = status else { return }
        let learned = status.learned
        if learned.isEmpty {
            appendFullWidth(label("确认使用后，习惯会显示在这里。", font: .systemFont(ofSize: 12),
                                  color: Theme.Colors.textSecondary), to: learnedBody)
        } else {
            appendFullWidth(separator(), to: learnedBody)
            for (index, item) in learned.enumerated() {
                appendFullWidth(learnedRow(item, index: index), to: learnedBody)
                if index < learned.count - 1 { appendFullWidth(separator(), to: learnedBody) }
            }
        }
    }

    private func renderStylePreviewResult() {
        clear(stylePreviewBody)
        guard let preview = stylePreview else {
            stylePreviewBody.isHidden = true
            return
        }
        stylePreviewBody.isHidden = false
        let stateText = L10n.t(preview.applies ? .learningPreviewTryActive : .learningPreviewTryInactive)
        appendFullWidth(label(L10n.t(.learningPreviewTrySceneFmt,
                                          preview.scene.isEmpty ? "-" : preview.scene,
                                          preview.profileVersion, stateText),
                              font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary), to: stylePreviewBody)
        if !preview.note.isEmpty {
            appendFullWidth(label(L10n.t(.learningPreviewTryNoteFmt, preview.note),
                                  font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary), to: stylePreviewBody)
        }
        if preview.items.isEmpty {
            let key: L10nKey = preview.applies ? .learningPreviewTryEmpty : .learningPreviewTryInactiveHint
            appendFullWidth(label(L10n.t(key), font: .systemFont(ofSize: 12),
                                  color: Theme.Colors.textSecondary), to: stylePreviewBody)
            return
        }
        appendFullWidth(label(L10n.t(.learningPreviewTryItemsFmt, preview.items.count),
                              font: .systemFont(ofSize: 12, weight: .medium),
                              color: Theme.Colors.textPrimary), to: stylePreviewBody)
        for item in preview.items {
            let row = NSStackView()
            row.orientation = .vertical
            row.alignment = .leading
            row.spacing = 2
            row.translatesAutoresizingMaskIntoConstraints = false
            var headViews: [NSView] = [tagView(LearningLogic.kindTitle(item.kind),
                                               color: Theme.Colors.brand, background: Theme.Colors.brandLight)]
            if !item.scene.isEmpty && item.scene != "general" && expanded {
                headViews.append(tagView(L10n.t(.learningCandidateSceneFmt, item.scene),
                                         color: Theme.Colors.textSecondary, background: Theme.Colors.statusInactiveBg))
            }
            headViews.append(spacerView())
            appendFullWidth(horizontalStack(headViews), to: row)
            appendFullWidth(label(item.title.isEmpty ? L10n.t(.learningUntitled) : item.title,
                                  font: .systemFont(ofSize: 12, weight: .semibold),
                                  color: Theme.Colors.textPrimary), to: row)
            if !item.description.isEmpty && item.title != item.description {
                appendFullWidth(label(item.description, font: .systemFont(ofSize: 12),
                                      color: Theme.Colors.textPrimary), to: row)
            }
            if let instruction = item.instruction, !instruction.isEmpty {
                appendFullWidth(label(L10n.t(.learningInstructionFmt, instruction),
                                      font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary), to: row)
            }
            appendFullWidth(row, to: stylePreviewBody)
        }
    }

    private func learnedRow(_ item: LearningItem, index: Int) -> NSStackView {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        let approved = item.status == "approved"
        var headViews: [NSView] = [tagView(LearningLogic.kindTitle(item.kind),
                                           color: Theme.Colors.brand, background: Theme.Colors.brandLight)]
        if !item.scene.isEmpty && item.scene != "general" && expanded {
            headViews.append(sceneTag(L10n.t(.learningCandidateSceneFmt, item.scene)))
        }
        headViews.append(spacerView())
        headViews.append(tagView(L10n.t(approved ? .learningLearnedStatusApproved : .learningLearnedStatusDisabled),
                                 color: approved ? Theme.Colors.statusNormalText : Theme.Colors.statusInactiveText,
                                 background: approved ? Theme.Colors.statusNormalBg : Theme.Colors.statusInactiveBg))
        let header = horizontalStack(headViews)
        header.spacing = 6
        appendFullWidth(header, to: stack)
        appendFullWidth(label(item.title.isEmpty ? L10n.t(.learningUntitled) : item.title,
                              font: .systemFont(ofSize: 13, weight: .semibold),
                              color: Theme.Colors.textPrimary), to: stack)
        if !item.description.isEmpty && item.title != item.description {
            let description = label(item.description, font: .systemFont(ofSize: 12),
                                    color: Theme.Colors.textPrimary, maxLines: 2)
            description.toolTip = item.description
            appendFullWidth(description, to: stack)
        }
        for entry in LearningLogic.ruleEntries(from: item.rule) {
            appendFullWidth(ruleRow(label: entry.label, value: entry.value), to: stack)
        }
        if item.updatedAt > 0 {
            appendFullWidth(label(L10n.t(.learningCandidateUpdatedFmt, LearningLogic.formattedTime(item.updatedAt)),
                                  font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary), to: stack)
        }
        if approved {
            let disable = BrainSecondaryButton(title: L10n.t(.learningDisable), target: self, action: #selector(disableLearned(_:)))
            disable.tag = index
            disable.isEnabled = !busy
            disable.identifier = NSUserInterfaceItemIdentifier("learning.learned.disable.\(item.candidateId)")
            let edit = BrainSecondaryButton(title:"修改",target:self,action:#selector(editLearned(_:)))
            edit.tag = index
            appendFullWidth(horizontalStack([spacerView(),edit, disable]), to: stack)
        } else {
            let restore = BrainSecondaryButton(title:"恢复",target:self,action:#selector(restoreLearned(_:)))
            restore.tag = index
            appendFullWidth(horizontalStack([spacerView(),restore]),to:stack)
        }
        return stack
    }

    private func renderVersions() {
        clear(versionsBody)
        guard let status = status else { return }
        let versions = status.versions
        guard !versions.isEmpty else {
            appendFullWidth(label(L10n.t(.learningVersionsEmpty), font: .systemFont(ofSize: 12),
                                  color: Theme.Colors.textSecondary), to: versionsBody)
            return
        }
        for (index, version) in versions.enumerated() {
            let row = NSStackView()
            row.orientation = .vertical
            row.alignment = .leading
            row.spacing = 4
            row.translatesAutoresizingMaskIntoConstraints = false
            let title = label(L10n.t(.learningVersionTitleFmt, version.version),
                              font: .systemFont(ofSize: 13, weight: .semibold),
                              color: Theme.Colors.textPrimary)
            var headViews: [NSView] = [title, spacerView()]
            if version.active {
                headViews.append(tagView(L10n.t(.learningVersionActive),
                                         color: Theme.Colors.statusNormalText, background: Theme.Colors.statusNormalBg))
            } else {
                let rollback = BrainSecondaryButton(title: L10n.t(.learningRollback), target: self, action: #selector(rollbackTapped(_:)))
                rollback.tag = version.version
                rollback.isEnabled = !busy
                rollback.identifier = NSUserInterfaceItemIdentifier("learning.version.rollback.\(version.version)")
                headViews.append(rollback)
            }
            let header = horizontalStack(headViews)
            header.spacing = 6
            appendFullWidth(header, to: row)
            appendFullWidth(label(L10n.t(.learningVersionMetaFmt, version.itemCount,
                                              LearningLogic.formattedTime(version.createdAt)),
                                  font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary), to: row)
            if !version.summary.isEmpty {
                appendFullWidth(label(version.summary, font: .systemFont(ofSize: 12),
                                      color: Theme.Colors.textPrimary), to: row)
            }
            appendFullWidth(row, to: versionsBody)
            if index < versions.count - 1 { appendFullWidth(separator(), to: versionsBody) }
        }
    }

    private func renderRecords() {
        clear(recordsBody)
        guard let status = status else { return }
        let samples = status.samples
        let batches = status.batches
        appendFullWidth(label(L10n.t(.learningBatchesTitle), font: .systemFont(ofSize: 12, weight: .medium),
                              color: Theme.Colors.textPrimary), to: recordsBody)
        if batches.isEmpty {
            appendFullWidth(label(L10n.t(.learningBatchesEmpty), font: .systemFont(ofSize: 12),
                                  color: Theme.Colors.textSecondary), to: recordsBody)
        } else {
            for (index, batch) in batches.enumerated() {
                let row = NSStackView()
                row.orientation = .vertical
                row.alignment = .leading
                row.spacing = 4
                row.translatesAutoresizingMaskIntoConstraints = false
                let source = batch.sourceName.isEmpty ? "-" : batch.sourceName
                // 侧栏较窄：来源名独占一行可换行，格式/状态/撤回放在下一行，避免长文件名把控件挤出卡片。
                let sourceLabel = label(source, font: .systemFont(ofSize: 13, weight: .medium),
                                        color: Theme.Colors.textPrimary, maxLines: 2)
                sourceLabel.toolTip = source
                appendFullWidth(sourceLabel, to: row)
                var actionViews: [NSView] = []
                if !batch.format.isEmpty {
                    actionViews.append(tagView(batch.format.uppercased(), color: Theme.Colors.textSecondary,
                                               background: Theme.Colors.statusInactiveBg))
                }
                let undone = batch.status == "undone"
                actionViews.append(tagView(L10n.t(undone ? .learningBatchStatusUndone : .learningBatchStatusImported),
                                           color: undone ? Theme.Colors.statusInactiveText : Theme.Colors.statusNormalText,
                                           background: undone ? Theme.Colors.statusInactiveBg : Theme.Colors.statusNormalBg))
                actionViews.append(spacerView())
                if !undone {
                    let undo = BrainSecondaryButton(title: L10n.t(.learningBatchUndo), target: self, action: #selector(undoBatchTapped(_:)))
                    undo.tag = index
                    undo.isEnabled = !busy
                    undo.identifier = NSUserInterfaceItemIdentifier("learning.batch.undo.\(batch.batchId)")
                    actionViews.append(undo)
                }
                let actionRow = horizontalStack(actionViews)
                actionRow.spacing = 6
                appendFullWidth(actionRow, to: row)
                let time = LearningLogic.formattedTime(batch.createdAt)
                appendFullWidth(label(L10n.t(.learningBatchMetaFmt, batch.totalRows, batch.importedSamples,
                                                  batch.skippedRows, time.isEmpty ? "-" : time),
                                      font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary), to: row)
                if !batch.issues.isEmpty {
                    let issueText = L10n.t(.learningBatchIssuesFmt, batch.issues.prefix(3).joined(separator: "；"))
                    let issueLabel = label(issueText, font: .systemFont(ofSize: 11), color: .systemOrange, maxLines: 3)
                    issueLabel.toolTip = issueText
                    appendFullWidth(issueLabel, to: row)
                }
                appendFullWidth(row, to: recordsBody)
                if index < batches.count - 1 { appendFullWidth(separator(), to: recordsBody) }
            }
        }
        appendFullWidth(separator(), to: recordsBody)
        appendFullWidth(label(L10n.t(.learningRecentTitle), font: .systemFont(ofSize: 12, weight: .medium),
                              color: Theme.Colors.textPrimary), to: recordsBody)
        if samples.recent.isEmpty {
            appendFullWidth(label(L10n.t(.learningRecentEmpty), font: .systemFont(ofSize: 12),
                                  color: Theme.Colors.textSecondary), to: recordsBody)
        } else {
            let recent = Array(samples.recent.prefix(4))
            for (index, sample) in recent.enumerated() {
                let row = NSStackView()
                row.orientation = .vertical
                row.alignment = .leading
                row.spacing = 3
                row.translatesAutoresizingMaskIntoConstraints = false
                let time = LearningLogic.formattedTime(sample.occurredAt)
                let meta = L10n.t(.learningSampleMetaFmt,
                                  sample.scene.isEmpty ? "-" : sample.scene,
                                  sample.source.isEmpty ? "-" : sample.source,
                                  LearningLogic.sampleStatusTitle(sample.status),
                                  time.isEmpty ? "-" : time)
                let metaLabel = label(meta, font: .systemFont(ofSize: 11),
                                      color: Theme.Colors.textSecondary, maxLines: 3)
                metaLabel.toolTip = meta
                appendFullWidth(metaLabel, to: row)
                let customerLabel = label(L10n.t(.learningSampleCustomerFmt, truncated(sample.customerText, limit: 80)),
                                          font: .systemFont(ofSize: 12), color: Theme.Colors.textPrimary, maxLines: 2)
                customerLabel.toolTip = sample.customerText
                appendFullWidth(customerLabel, to: row)
                let salesLabel = label(L10n.t(.learningSampleSalesFmt, truncated(sample.salesText, limit: 80)),
                                       font: .systemFont(ofSize: 12), color: Theme.Colors.textPrimary, maxLines: 2)
                salesLabel.toolTip = sample.salesText
                appendFullWidth(salesLabel, to: row)
                appendFullWidth(row, to: recordsBody)
                if index < recent.count - 1 { appendFullWidth(separator(), to: recordsBody) }
            }
        }
        appendFullWidth(separator(), to: recordsBody)
        let drafts = status.drafts
        appendFullWidth(label(L10n.t(.learningDraftsFmt, drafts.total, drafts.generated, drafts.filled,
                                          drafts.sent, drafts.editedSent, drafts.directAdopt, drafts.abandoned),
                              font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary), to: recordsBody)
        let clearButton = BrainSecondaryButton(title: L10n.t(.learningClear), target: self,
                                               action: #selector(clearTapped), isDestructive: true)
        clearButton.isEnabled = !busy
        clearButton.identifier = NSUserInterfaceItemIdentifier("learning.clear")
        appendFullWidth(horizontalStack([spacerView(), clearButton]), to: recordsBody)
    }

    private func renderImportPreview() {
        clear(importPreviewBody)
        guard let pending = pendingImport else {
            importPreviewBody.isHidden = true
            return
        }
        importPreviewBody.isHidden = false
        let preview = pending.preview
        appendFullWidth(label(L10n.t(.learningPreviewTitleFmt, pending.sourceName),
                              font: .systemFont(ofSize: 13, weight: .semibold),
                              color: Theme.Colors.textPrimary), to: importPreviewBody)
        appendFullWidth(label(L10n.t(.learningPreviewSummaryFmt, preview.totalRows, preview.parsedSamples,
                                          preview.skippedRows, preview.riskySamples, preview.duplicates),
                              font: .systemFont(ofSize: 12), color: Theme.Colors.textPrimary), to: importPreviewBody)
        if !preview.issues.isEmpty {
            appendFullWidth(label(L10n.t(.learningBatchIssuesFmt, preview.issues.prefix(3).joined(separator: "；")),
                                  font: .systemFont(ofSize: 11), color: .systemOrange), to: importPreviewBody)
        }
        appendFullWidth(label(L10n.t(.learningPreviewSamplesTitle),
                              font: .systemFont(ofSize: 12, weight: .medium),
                              color: Theme.Colors.textPrimary), to: importPreviewBody)
        if preview.preview.isEmpty {
            appendFullWidth(label(L10n.t(.learningPreviewEmpty), font: .systemFont(ofSize: 12),
                                  color: Theme.Colors.textSecondary), to: importPreviewBody)
        } else {
            let shown = Array(preview.preview.prefix(5))
            for (index, sample) in shown.enumerated() {
                let row = NSStackView()
                row.orientation = .vertical
                row.alignment = .leading
                row.spacing = 2
                row.translatesAutoresizingMaskIntoConstraints = false
                var metaParts: [String] = []
                if !sample.scene.isEmpty { metaParts.append(L10n.t(.learningCandidateSceneFmt, sample.scene)) }
                let time = LearningLogic.formattedTime(sample.occurredAt)
                if !time.isEmpty { metaParts.append(time) }
                if !metaParts.isEmpty {
                    appendFullWidth(label(metaParts.joined(separator: " · "),
                                          font: .systemFont(ofSize: 11),
                                          color: Theme.Colors.textSecondary, maxLines: 2), to: row)
                }
                let customerLabel = label(L10n.t(.learningSampleCustomerFmt, truncated(sample.customerText, limit: 80)),
                                          font: .systemFont(ofSize: 12), color: Theme.Colors.textPrimary, maxLines: 2)
                customerLabel.toolTip = sample.customerText
                appendFullWidth(customerLabel, to: row)
                let salesLabel = label(L10n.t(.learningSampleSalesFmt, truncated(sample.salesText, limit: 80)),
                                       font: .systemFont(ofSize: 12), color: Theme.Colors.textPrimary, maxLines: 2)
                salesLabel.toolTip = sample.salesText
                appendFullWidth(salesLabel, to: row)
                appendFullWidth(row, to: importPreviewBody)
                if index < shown.count - 1 { appendFullWidth(separator(), to: importPreviewBody) }
            }
        }
        appendFullWidth(label(L10n.t(.learningPreviewConfirmHint), font: .systemFont(ofSize: 11),
                              color: Theme.Colors.textSecondary), to: importPreviewBody)
        let cancel = BrainSecondaryButton(title: L10n.t(.learningImportCancel), target: self, action: #selector(cancelImportTapped))
        cancel.isEnabled = !busy
        cancel.identifier = NSUserInterfaceItemIdentifier("learning.import.cancel")
        let confirm = BrainPrimaryButton(title: L10n.t(.learningImportConfirm), target: self, action: #selector(confirmImportTapped))
        confirm.isEnabled = !busy && preview.parsedSamples > 0
        confirm.identifier = NSUserInterfaceItemIdentifier("learning.import.confirm")
        appendFullWidth(horizontalStack([spacerView(), cancel, confirm]), to: importPreviewBody)
    }

    // MARK: Actions

    @objc private func retryTapped() { refresh() }

    @objc private func refreshTapped() {
        bannerMessage = nil
        bannerIsError = false
        refresh()
    }

    @objc private func analyzeTapped() {
        guard status != nil else { return }
        runMutation(L10n.t(.learningAnalyzed)) { client, role in
            try client.analyzeLearning(roleId: role)
        }
    }

    @objc private func togglePauseTapped() {
        guard let setup = status?.setup else { return }
        if !setup.enabled {
            runMutation(L10n.t(.learningEnabled)) { client, role in
                try client.setLearning(roleId: role, enabled: true)
            }
        } else if setup.paused {
            runMutation(L10n.t(.learningResumed)) { client, role in
                try client.setLearning(roleId: role, paused: false)
            }
        } else {
            runMutation(L10n.t(.learningPaused)) { client, role in
                try client.setLearning(roleId: role, paused: true)
            }
        }
    }

    @objc private func toggleStyleTapped() {
        guard let setup = status?.setup else { return }
        let next = !setup.styleEnabled
        runMutation(next ? L10n.t(.learningStyleOnMsg) : L10n.t(.learningStyleOffMsg)) { client, role in
            try client.setLearning(roleId: role, styleEnabled: next)
        }
    }

    @objc private func confirmOperatorTapped() {
        guard status != nil else { return }
        let typed = operatorField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let value = typed.isEmpty ? L10n.t(.learningDefaultOperator) : typed
        runMutation(L10n.t(.learningOperatorUpdated)) { client, role in
            try client.setLearning(roleId: role, operatorId: value, operatorConfirmed: true)
        }
    }

    @objc private func scopeToggled(_ sender: NSButton) {
        guard sender.tag >= 0, sender.tag < contacts.count else { return }
        let contact = contacts[sender.tag]
        guard contact.chatKind != "group" else {
            sender.state = .off
            selectedScope.remove(contact.contactId)
            updateScopeSummary()
            return
        }
        if sender.state == .on { selectedScope.insert(contact.contactId) } else { selectedScope.remove(contact.contactId) }
        updateScopeSummary()
    }

    @objc private func saveScopeTapped() {
        guard status != nil, contactsStatus != "unavailable" else { return }
        let ids = contacts.filter { $0.chatKind != "group" && selectedScope.contains($0.contactId) }.map { $0.contactId }
        runMutation(L10n.t(.learningScopeSaved)) { client, role in
            try client.setLearning(roleId: role, scope: ids)
        }
    }

    @objc private func approveCandidate(_ sender: NSButton) {
        guard !busy, let status = status, sender.tag >= 0, sender.tag < status.candidates.count else { return }
        let id = status.candidates[sender.tag].candidateId
        runMutation(L10n.t(.learningApproved)) { client, role in
            try client.approveLearningCandidate(roleId: role, candidateId: id)
        }
    }

    @objc private func rejectCandidate(_ sender: NSButton) {
        guard !busy, let status = status, sender.tag >= 0, sender.tag < status.candidates.count else { return }
        let id = status.candidates[sender.tag].candidateId
        runMutation(L10n.t(.learningRejected)) { client, role in
            try client.rejectLearningCandidate(roleId: role, candidateId: id)
        }
    }

    @objc private func editCandidate(_ sender: NSButton) {
        guard !busy, let status = status, sender.tag >= 0, sender.tag < status.candidates.count else { return }
        let item = status.candidates[sender.tag]
        guard let edited = promptCandidateEdit(item: item) else { return }
        let title = edited.title.isEmpty ? nil : edited.title
        let description = edited.description.isEmpty ? nil : edited.description
        guard title != nil || description != nil else { return }
        runMutation(L10n.t(.learningUpdated)) { client, role in
            try client.updateLearningCandidate(roleId: role, candidateId: item.candidateId,
                                               title: title, description: description)
        }
    }

    @objc private func restoreLearned(_ button:NSButton) {
        guard let items = status?.learned, items.indices.contains(button.tag) else { return }
        let item = items[button.tag]
        runMutation("已恢复") { try $0.approveLearningCandidate(roleId:$1,candidateId:item.candidateId) }
    }
    @objc private func editLearned(_ button:NSButton) {
        guard let items = status?.learned, items.indices.contains(button.tag) else { return }
        let item = items[button.tag]
        guard let edit = promptCandidateEdit(item:item) else { return }
        runMutation("已更新") { try $0.updateLearningCandidate(roleId:$1,candidateId:item.candidateId,title:edit.title,description:edit.description) }
    }
    @objc private func disableLearned(_ sender: NSButton) {
        guard !busy, let status = status, sender.tag >= 0, sender.tag < status.learned.count else { return }
        let item = status.learned[sender.tag]
        runMutation(L10n.t(.learningDisabled)) { client, role in
            try client.disableLearningCandidate(roleId: role, candidateId: item.candidateId)
        }
    }

    @objc private func rollbackTapped(_ sender: NSButton) {
        guard !busy, status != nil else { return }
        let version = sender.tag
        let alert = NSAlert()
        alert.messageText = L10n.t(.learningRollbackConfirmTitle)
        alert.informativeText = L10n.t(.learningRollbackConfirmBodyFmt, version)
        alert.addButton(withTitle: L10n.t(.learningRollback))
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        runMutation(L10n.t(.learningRolledBack)) { client, role in
            try client.rollbackLearning(roleId: role, version: version)
        }
    }

    @objc private func undoBatchTapped(_ sender: NSButton) {
        guard !busy, let status = status, sender.tag >= 0, sender.tag < status.batches.count else { return }
        let batch = status.batches[sender.tag]
        let alert = NSAlert()
        alert.messageText = L10n.t(.learningUndoConfirmTitle)
        let name = batch.sourceName.isEmpty ? batch.batchId : batch.sourceName
        alert.informativeText = L10n.t(.learningUndoConfirmBodyFmt, name)
        alert.addButton(withTitle: L10n.t(.learningBatchUndo))
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        runMutation(L10n.t(.learningBatchUndone)) { client, role in
            try client.undoLearningBatch(roleId: role, batchId: batch.batchId)
        }
    }

    @objc private func clearTapped() {
        guard !busy, status != nil else { return }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = L10n.t(.learningClearConfirmTitle)
        alert.informativeText = L10n.t(.learningClearConfirmBody)
        alert.addButton(withTitle: L10n.t(.learningClearConfirmAction))
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        runMutation(L10n.t(.learningCleared), also: { [weak self] in
            self?.pendingImport = nil
        }) { client, role in
            try client.clearLearning(roleId: role)
        }
    }

    @objc private func pickImportFile() {
        guard !busy, !roleId.isEmpty else { return }
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.title = L10n.t(.learningImportPick)
        var types: [UTType] = [.commaSeparatedText, .plainText, .tabSeparatedText]
        if let jsonl = UTType(filenameExtension: "jsonl") { types.append(jsonl) }
        panel.allowedContentTypes = types
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let ext = url.pathExtension.lowercased()
        guard LearningLogic.isAllowedImportExtension(ext) else {
            bannerMessage = L10n.t(.learningFileWrongType)
            bannerIsError = true
            renderAll()
            return
        }
        if let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
           let size = attrs[.size] as? NSNumber, size.intValue > LearningLogic.maxImportBytes {
            bannerMessage = L10n.t(.learningFileTooLarge)
            bannerIsError = true
            renderAll()
            return
        }
        guard let data = try? Data(contentsOf: url) else {
            bannerMessage = L10n.t(.learningFileUnreadable)
            bannerIsError = true
            renderAll()
            return
        }
        guard data.count <= LearningLogic.maxImportBytes else {
            bannerMessage = L10n.t(.learningFileTooLarge)
            bannerIsError = true
            renderAll()
            return
        }
        guard String(data: data, encoding: .utf8) != nil else {
            bannerMessage = L10n.t(.learningFileUnreadable)
            bannerIsError = true
            renderAll()
            return
        }
        // Large files are read by the backend from the absolute path to avoid --request-json size limits.
        previewImport(sourceName: url.lastPathComponent,
                      format: LearningLogic.importFormat(forExtension: ext), path: url.path)
    }

    private func previewImport(sourceName: String, format: String, path: String) {
        guard !fixtureMode, !busy, !roleId.isEmpty else { return }
        let role = roleId
        busy = true
        bannerMessage = nil
        bannerIsError = false
        activityText = L10n.t(.learningImportPreviewing)
        let token = UUID()
        mutationToken = token
        let client = self.client
        renderAll()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result {
                try client.previewLearningImport(roleId: role, sourceName: sourceName,
                                                 format: format, path: path)
            }
            DispatchQueue.main.async {
                guard let self = self, self.mutationToken == token, self.roleId == role else { return }
                self.busy = false
                self.activityText = nil
                switch result {
                case .success(let preview):
                    self.pendingImport = PendingLearningImport(
                        sourceName: preview.sourceName.isEmpty ? sourceName : preview.sourceName,
                        format: preview.format.isEmpty ? format : preview.format,
                        path: path, preview: preview)
                    self.bannerMessage = L10n.t(.learningPreviewDone)
                    self.bannerIsError = false
                    self.renderAll()
                case .failure(let error):
                    self.bannerMessage = error.localizedDescription
                    self.bannerIsError = true
                    self.renderAll()
                }
            }
        }
    }

    @objc private func cancelImportTapped() {
        pendingImport = nil
        bannerMessage = nil
        bannerIsError = false
        renderAll()
    }

    @objc private func confirmImportTapped() {
        guard let pending = pendingImport, !busy, !roleId.isEmpty else { return }
        runMutation(L10n.t(.learningImportDone), also: { [weak self] in
            self?.pendingImport = nil
        }) { client, role in
            try client.importLearning(roleId: role, sourceName: pending.sourceName,
                                      format: pending.format, path: pending.path, confirm: true)
        }
    }

    @objc private func addDemoTapped() {
        let customer = demoCustomerField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let reply = demoReplyField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let scene = demoSceneField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !customer.isEmpty, !reply.isEmpty else {
            bannerMessage = L10n.t(.learningDemoMissing)
            bannerIsError = true
            renderAll()
            return
        }
        guard !busy, !roleId.isEmpty else { return }
        let sceneValue = scene.isEmpty ? nil : scene
        runMutation(L10n.t(.learningDemoAdded), also: { [weak self] in
            self?.demoCustomerField.stringValue = ""
            self?.demoReplyField.stringValue = ""
            self?.demoSceneField.stringValue = ""
        }) { client, role in
            try client.addLearningDemo(roleId: role, customerText: customer,
                                       salesReply: reply, scene: sceneValue)
        }
    }

    @objc private func stylePreviewTapped() {
        guard !fixtureMode, !busy, !loading, !roleId.isEmpty else { return }
        let text = stylePreviewField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else {
            bannerMessage = L10n.t(.learningPreviewTryMissing)
            bannerIsError = true
            renderAll()
            return
        }
        let role = roleId
        busy = true
        bannerMessage = nil
        bannerIsError = false
        activityText = L10n.t(.learningPreviewTryLoading)
        let token = UUID()
        mutationToken = token
        let client = self.client
        renderAll()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.previewLearningStyle(roleId: role, customerText: text) }
            DispatchQueue.main.async {
                guard let self = self, self.mutationToken == token, self.roleId == role else { return }
                self.busy = false
                self.activityText = nil
                switch result {
                case .success(let preview):
                    self.stylePreview = preview
                    self.renderAll()
                case .failure(let error):
                    self.bannerMessage = error.localizedDescription
                    self.bannerIsError = true
                    self.renderAll()
                }
            }
        }
    }

    private func promptCandidateEdit(item: LearningItem) -> (title: String, description: String)? {
        let alert = NSAlert()
        alert.messageText = L10n.t(.learningCandidateEdit)
        alert.informativeText = ""
        let accessory = NSView(frame: NSRect(x: 0, y: 0, width: 380, height: 170))
        let titleLabel = NSTextField(labelWithString: L10n.t(.learningEditTitleLabel))
        titleLabel.frame = NSRect(x: 0, y: 148, width: 380, height: 18)
        let titleField = NSTextField(frame: NSRect(x: 0, y: 120, width: 380, height: 24))
        titleField.stringValue = item.title
        titleField.font = NSFont.systemFont(ofSize: 13)
        let descLabel = NSTextField(labelWithString: L10n.t(.learningEditDescriptionLabel))
        descLabel.frame = NSRect(x: 0, y: 96, width: 380, height: 18)
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 8, width: 380, height: 82))
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        let textView = NSTextView(frame: NSRect(x: 0, y: 0, width: 380, height: 82))
        textView.isRichText = false
        textView.font = NSFont.systemFont(ofSize: 13)
        textView.string = item.description
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        scroll.documentView = textView
        for view in [titleLabel, titleField, descLabel, scroll] as [NSView] {
            accessory.addSubview(view)
        }
        alert.accessoryView = accessory
        alert.addButton(withTitle: L10n.t(.memorySave))
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return nil }
        return (titleField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines),
                textView.string.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    // MARK: Small view helpers

    private func card(_ content: NSView, inset: CGFloat = ThemePageStyle.cardInset) -> NSBox {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        content.translatesAutoresizingMaskIntoConstraints = false
        box.setContent(content, inset: inset)
        box.translatesAutoresizingMaskIntoConstraints = false
        return box
    }

    private func appendFullWidth(_ subview: NSView, to stack: NSStackView) {
        subview.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(subview)
        subview.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    private func clear(_ stack: NSStackView) {
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
    }

    private func horizontalStack(_ views: [NSView]) -> NSStackView {
        let row = NSStackView(views: views)
        row.orientation = .horizontal
        row.alignment = .centerY
        row.spacing = 8
        row.translatesAutoresizingMaskIntoConstraints = false
        return row
    }

    private func spacerView() -> NSView {
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        spacer.setContentCompressionResistancePriority(.init(1), for: .horizontal)
        return spacer
    }

    /// maxLines = 0 表示不限行数并完整换行；> 0 时最多显示指定行数，超出以省略号截断（完整内容由调用方写入 toolTip）。
    private func label(_ text: String, font: NSFont, color: NSColor, maxLines: Int = 0) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: text)
        field.font = font
        field.textColor = color
        field.maximumNumberOfLines = maxLines
        if maxLines > 0 {
            field.cell?.truncatesLastVisibleLine = true
            field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        }
        field.translatesAutoresizingMaskIntoConstraints = false
        return field
    }

    private enum PillTone {
        case normal, warning, neutral, brand, error
    }

    /// 概览次级状态胶囊：单行、浅底、小圆角，随状态在 renderOverview 中更新文字与色调。
    private func pillView(_ label: NSTextField) -> NSView {
        label.font = .systemFont(ofSize: 10.5, weight: .medium)
        label.textColor = Theme.Colors.textSecondary
        label.lineBreakMode = .byTruncatingTail
        label.maximumNumberOfLines = 1
        label.translatesAutoresizingMaskIntoConstraints = false
        label.setContentHuggingPriority(.required, for: .horizontal)
        label.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        let container = NSView()
        container.wantsLayer = true
        container.layer?.cornerRadius = 9
        container.layer?.backgroundColor = Theme.Colors.statusInactiveBg.cgColor
        container.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(label)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: container.leadingAnchor, constant: 5),
            label.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: -5),
            label.topAnchor.constraint(equalTo: container.topAnchor, constant: 3),
            label.bottomAnchor.constraint(equalTo: container.bottomAnchor, constant: -3),
        ])
        container.setContentHuggingPriority(.required, for: .horizontal)
        container.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        return container
    }

    private func applyPill(_ container: NSView?, label: NSTextField, text: String, tone: PillTone) {
        label.stringValue = text
        let colors: (text: NSColor, background: NSColor)
        switch tone {
        case .normal: colors = (Theme.Colors.statusNormalText, Theme.Colors.statusNormalBg)
        case .warning: colors = (Theme.Colors.statusWarningText, Theme.Colors.statusWarningBg)
        case .neutral: colors = (Theme.Colors.statusInactiveText, Theme.Colors.statusInactiveBg)
        case .brand: colors = (Theme.Colors.brand, Theme.Colors.brandLight)
        case .error: colors = (Theme.Colors.statusErrorText, Theme.Colors.statusErrorBg)
        }
        label.textColor = colors.text
        container?.layer?.backgroundColor = colors.background.cgColor
    }

    /// 少量紧凑标签（统计胶囊/样本简称）暂无 L10n key，先按中英文回退；其余语言回退英文，待补键后替换。
    private func shortLocalized(_ zh: String, _ en: String) -> String {
        L10n.language == .zh ? zh : en
    }

    /// 词条内文案仍是「键：值」形式，没有单独的标点 key；中文用全角冒号，其他语言用半角冒号。
    private var pillSeparator: String {
        L10n.language == .zh ? "：" : ": "
    }

    private func sceneTag(_ text: String) -> NSView {
        tagView(text, color: Theme.Colors.textSecondary, background: Theme.Colors.statusInactiveBg, maxWidth: 240)
    }

    private func statChip(_ text: String, color: NSColor, background: NSColor) -> NSView {
        tagView(text, color: color, background: background,
                font: .systemFont(ofSize: 10.5, weight: .medium),
                horizontalPadding: 7, verticalPadding: 3, cornerRadius: 9)
    }

    /// 候选统计胶囊：支持/反对/好友/工作日；完整「支持 x · 反对 y · 好友 z · 工作日 n」写入 tooltip 与 AX label。
    private func statsChipsRow(for item: LearningItem) -> NSStackView {
        let support = statChip("\(shortLocalized("支持", "Support")) \(item.support)",
                               color: Theme.Colors.statusNormalText, background: Theme.Colors.statusNormalBg)
        let oppose = statChip("\(shortLocalized("反对", "Oppose")) \(item.oppose)",
                              color: item.oppose > 0 ? Theme.Colors.statusErrorText : Theme.Colors.statusInactiveText,
                              background: item.oppose > 0 ? Theme.Colors.statusErrorBg : Theme.Colors.statusInactiveBg)
        let friends = statChip("\(shortLocalized("好友", "Friends")) \(item.distinctFriends)",
                               color: Theme.Colors.textSecondary, background: Theme.Colors.statusInactiveBg)
        let days = statChip("\(shortLocalized("工作日", "Active days")) \(item.activeDays)",
                            color: Theme.Colors.textSecondary, background: Theme.Colors.statusInactiveBg)
        let row = horizontalStack([support, oppose, friends, days, spacerView()])
        row.spacing = 6
        let due = L10n.t(.learningCandidateDueFmt, item.support, item.oppose, item.distinctFriends, item.activeDays)
        row.toolTip = due
        row.setAccessibilityLabel(due)
        return row
    }

    /// 规则行：when/steps/stop_if/prohibit 等标签用 chip，值作为可换行正文，长步骤不会溢出卡片。
    private func ruleRow(label labelText: String, value: String) -> NSStackView {
        let chip = tagView(labelText, color: Theme.Colors.brand, background: Theme.Colors.brandLight)
        let valueLabel = label(value, font: .systemFont(ofSize: 11), color: Theme.Colors.textSecondary)
        valueLabel.setContentHuggingPriority(.init(1), for: .horizontal)
        valueLabel.setContentCompressionResistancePriority(.init(1), for: .horizontal)
        let row = NSStackView(views: [chip, valueLabel])
        row.orientation = .horizontal
        row.alignment = .top
        row.spacing = 6
        row.translatesAutoresizingMaskIntoConstraints = false
        return row
    }

    private func captionLabel(_ text: String) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: text)
        field.font = .systemFont(ofSize: 12)
        field.textColor = Theme.Colors.textSecondary
        field.maximumNumberOfLines = 0
        field.translatesAutoresizingMaskIntoConstraints = false
        return field
    }

    private func fieldLabel(_ text: String) -> NSTextField {
        let field = NSTextField(labelWithString: text)
        field.font = .systemFont(ofSize: 12, weight: .medium)
        field.textColor = Theme.Colors.textPrimary
        field.translatesAutoresizingMaskIntoConstraints = false
        return field
    }

    private func metricCell(_ valueLabel: NSTextField, _ captionKey: L10nKey) -> NSStackView {
        valueLabel.font = .systemFont(ofSize: 15, weight: .semibold)
        valueLabel.textColor = Theme.Colors.textPrimary
        valueLabel.lineBreakMode = .byTruncatingTail
        valueLabel.maximumNumberOfLines = 1
        valueLabel.translatesAutoresizingMaskIntoConstraints = false
        let caption = NSTextField(labelWithString: L10n.t(captionKey))
        caption.font = .systemFont(ofSize: 11)
        caption.textColor = Theme.Colors.textSecondary
        caption.lineBreakMode = .byTruncatingTail
        caption.translatesAutoresizingMaskIntoConstraints = false
        let cell = NSStackView(views: [valueLabel, caption])
        cell.orientation = .vertical
        cell.alignment = .leading
        cell.spacing = 2
        cell.translatesAutoresizingMaskIntoConstraints = false
        return cell
    }

    private func metricRow(_ cells: [NSView]) -> NSStackView {
        let row = NSStackView(views: cells)
        row.orientation = .horizontal
        row.alignment = .top
        row.distribution = .fillEqually
        row.spacing = 12
        row.translatesAutoresizingMaskIntoConstraints = false
        return row
    }

    private func separator() -> NSBox {
        let box = NSBox()
        box.boxType = .separator
        box.translatesAutoresizingMaskIntoConstraints = false
        return box
    }

    private func tagView(_ text: String, color: NSColor, background: NSColor,
                         font: NSFont = .systemFont(ofSize: 11, weight: .medium),
                         horizontalPadding: CGFloat = 6, verticalPadding: CGFloat = 2,
                         cornerRadius: CGFloat = 4, maxWidth: CGFloat? = nil) -> NSView {
        let label = NSTextField(labelWithString: text)
        label.font = font
        label.textColor = color
        label.lineBreakMode = .byTruncatingTail
        label.translatesAutoresizingMaskIntoConstraints = false
        label.setContentHuggingPriority(.required, for: .horizontal)
        label.setContentCompressionResistancePriority(maxWidth == nil ? .required : .defaultHigh, for: .horizontal)
        let container = NSView()
        container.wantsLayer = true
        container.layer?.backgroundColor = background.cgColor
        container.layer?.cornerRadius = cornerRadius
        container.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(label)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: container.leadingAnchor, constant: horizontalPadding),
            label.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: -horizontalPadding),
            label.topAnchor.constraint(equalTo: container.topAnchor, constant: verticalPadding),
            label.bottomAnchor.constraint(equalTo: container.bottomAnchor, constant: -verticalPadding),
        ])
        if let maxWidth = maxWidth {
            container.widthAnchor.constraint(lessThanOrEqualToConstant: maxWidth).isActive = true
            container.toolTip = text
        }
        container.setContentHuggingPriority(.required, for: .horizontal)
        container.setContentCompressionResistancePriority(maxWidth == nil ? .required : .defaultHigh, for: .horizontal)
        return container
    }

    private func truncated(_ text: String, limit: Int = 180) -> String {
        let single = text.replacingOccurrences(of: "\n", with: " ")
        if single.count <= limit { return single }
        return String(single.prefix(limit)) + "…"
    }
}
