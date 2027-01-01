// native/bootstrap/UpdatePage.swift
// Application update management, version verification, drain coordination, and failure recovery.
// Verified downloads are enabled only when the actual updater reports support.
// Installation and deferral stay disabled until production transactions are ready;
// package rollback (restore the previous installed .app) is available through the updater.
import Foundation
import AppKit
import Darwin

/// Bounded updater/control execution for this page. No child or pipe can keep
/// the UI waiting indefinitely after its deadline, and output is memory-bounded.
public func runUpdatePageCommand(executable: String, arguments: [String], timeout: Double) -> ControlRun {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: executable)
    process.arguments = arguments
    process.standardInput = FileHandle.nullDevice
    let pipe = Pipe()
    process.standardOutput = pipe
    process.standardError = pipe
    do { try process.run() } catch { return ControlRun(status: -1, output: Data(), timedOut: false) }
    try? pipe.fileHandleForWriting.close()
    let fd = pipe.fileHandleForReading.fileDescriptor
    _ = fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK)
    let deadline = ProcessInfo.processInfo.systemUptime + max(0.05, timeout)
    var output = Data()
    var eof = false
    var failed = false
    var timedOut = false
    var buffer = [UInt8](repeating: 0, count: 16384)
    while true {
        var count = 0
        repeat {
            count = Darwin.read(fd, &buffer, buffer.count)
            if count > 0 {
                if output.count + count > 4 * 1024 * 1024 { failed = true; break }
                output.append(contentsOf: buffer.prefix(count))
            } else if count == 0 { eof = true }
            else if errno != EAGAIN && errno != EINTR { failed = true }
        } while count > 0 || (count < 0 && errno == EINTR)
        if failed || (!process.isRunning && eof) { break }
        if ProcessInfo.processInfo.systemUptime >= deadline { timedOut = true; break }
        usleep(10_000)
    }
    if process.isRunning {
        process.terminate()
        let grace = ProcessInfo.processInfo.systemUptime + 0.5
        while process.isRunning && ProcessInfo.processInfo.systemUptime < grace { usleep(10_000) }
        if process.isRunning { kill(process.processIdentifier, SIGKILL) }
        let killDeadline = ProcessInfo.processInfo.systemUptime + 2
        while process.isRunning && ProcessInfo.processInfo.systemUptime < killDeadline { usleep(10_000) }
    }
    try? pipe.fileHandleForReading.close()
    if failed { return ControlRun(status: -1, output: Data(L10n.t(.uiUpdate136).utf8), timedOut: timedOut) }
    return ControlRun(status: process.isRunning ? -1 : process.terminationStatus, output: output, timedOut: timedOut)
}

// MARK: - Update Data Models

public struct UpdateReleaseInfo: Codable, Equatable {
    public let releaseId: String?
    public let sequence: UInt64?
    public let installedAt: Double?
    public let status: String?
    public let source: String?
    public let coreVersion: String?
    public let architecture: String
    public let componentsConsistent: Bool?

    enum CodingKeys: String, CodingKey {
        case releaseId = "release_id"
        case sequence
        case installedAt = "installed_at"
        case status
        case source
        case coreVersion = "core_version"
        case architecture
        case componentsConsistent = "components_consistent"
    }

    public init(
        releaseId: String? = nil,
        sequence: UInt64? = nil,
        installedAt: Double? = nil,
        status: String? = nil,
        source: String? = nil,
        coreVersion: String? = nil,
        architecture: String = "unknown",
        componentsConsistent: Bool? = nil
    ) {
        self.releaseId = releaseId
        self.sequence = sequence
        self.installedAt = installedAt
        self.status = status
        self.source = source
        self.coreVersion = coreVersion
        self.architecture = architecture
        self.componentsConsistent = componentsConsistent
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.releaseId = try container.decodeIfPresent(String.self, forKey: .releaseId)
        self.sequence = try container.decodeIfPresent(UInt64.self, forKey: .sequence)
        self.installedAt = try container.decodeIfPresent(Double.self, forKey: .installedAt)
        self.status = try container.decodeIfPresent(String.self, forKey: .status)
        self.source = try container.decodeIfPresent(String.self, forKey: .source)
        self.coreVersion = try container.decodeIfPresent(String.self, forKey: .coreVersion)
        self.architecture = (try container.decodeIfPresent(String.self, forKey: .architecture)) ?? "unknown"
        self.componentsConsistent = try container.decodeIfPresent(Bool.self, forKey: .componentsConsistent)
    }

    /// 整套版本可信度判定：必须有明确已安装/已验证状态与合法发布源，缺失或 unknown 均不可信
    public var isTrustedInstalledRelease: Bool {
        guard let rid = releaseId, !rid.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return false
        }
        guard let st = status?.lowercased(), st == "installed" || st == "verified" else {
            return false
        }
        guard let src = source?.lowercased(), src == "signed_package" else {
            return false
        }
        return true
    }

    /// 用户友好的整套版本描述（空值/null 均明确显示无法核验/未知，不当做未安装或解码失败）
    public var userFacingReleaseDescription: String {
        guard let rid = releaseId, !rid.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return L10n.t(.updateReleaseDescUnknown)
        }
        return rid
    }

    /// 用户友好的核心编译版本描述（独立呈现）
    public var userFacingCoreVersionDescription: String {
        guard let cv = coreVersion, !cv.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return L10n.t(.updateCoreVersionUnknown)
        }
        return L10n.t(.updateCoreCompiledVersion, String(describing: cv))
    }

    /// 用户友好的安装序列号描述（绝不拿 guard.highestAcceptedSequence 填补）
    public var userFacingSequenceDescription: String {
        if let s = sequence {
            return "\(s)"
        }
        return L10n.t(.updateSeqUnknown)
    }

    /// 用户友好的状态与来源描述：缺失或未知均明确标注不可信，不默认正常
    public var userFacingTrustDescription: String {
        let st = status?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let src = source?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        if st.isEmpty && src.isEmpty {
            return L10n.t(.updateOldDataSourceUntrusted)
        }

        let stDesc: String
        switch st.lowercased() {
        case "unknown": stDesc = L10n.t(.modelStateUnknown)
        case "installed": stDesc = L10n.t(.updateStateInstalled)
        case "verified": stDesc = L10n.t(.updateStateVerified)
        case "": stDesc = L10n.t(.updateStateNone)
        default: stDesc = L10n.t(.updateStateUnknownFmt, String(describing: st))
        }

        let srcDesc: String
        switch src.lowercased() {
        case "unknown": srcDesc = L10n.t(.updateSourceUnknown)
        case "signed_package": srcDesc = L10n.t(.updateSourceSignedPackage)
        case "": srcDesc = L10n.t(.updateSourceNone)
        default: srcDesc = L10n.t(.updateSourceUnknownFmt, String(describing: src))
        }

        if isTrustedInstalledRelease {
            return "\(stDesc) (\(srcDesc))"
        } else {
            return L10n.t(.uiUpdate137, String(describing: stDesc), String(describing: srcDesc))
        }
    }
}

public struct UpdateCandidateSummary: Codable, Equatable {
    public let releaseId: String
    public let sequence: UInt64

    enum CodingKeys: String, CodingKey {
        case releaseId = "release_id"
        case sequence
    }

    public init(releaseId: String, sequence: UInt64) {
        self.releaseId = releaseId
        self.sequence = sequence
    }
}

public enum UpdateTransactionStatus: String, Codable, Equatable {
    case idle
    case inProgress = "in_progress"
    case committed
    case rolledBack = "rolled_back"
    case recoveryRequired = "recovery_required"
}

public struct UpdateTransactionInfo: Codable, Equatable {
    public let status: UpdateTransactionStatus
    public let transactionId: String?
    public let stage: String?
    public let error: String?
    public let recoveryRequired: Bool

    enum CodingKeys: String, CodingKey {
        case status
        case transactionId = "transaction_id"
        case stage
        case error
        case recoveryRequired = "recovery_required"
    }

    public init(
        status: UpdateTransactionStatus,
        transactionId: String? = nil,
        stage: String? = nil,
        error: String? = nil,
        recoveryRequired: Bool = false
    ) {
        self.status = status
        self.transactionId = transactionId
        self.stage = stage
        self.error = error
        self.recoveryRequired = recoveryRequired
    }
}

public struct UpdateGuardInfo: Codable, Equatable {
    public let highestAcceptedSequence: UInt64?
    public let maintenanceActive: Bool

    enum CodingKeys: String, CodingKey {
        case highestAcceptedSequence = "highest_accepted_sequence"
        case maintenanceActive = "maintenance_active"
    }

    public init(highestAcceptedSequence: UInt64?, maintenanceActive: Bool) {
        self.highestAcceptedSequence = highestAcceptedSequence
        self.maintenanceActive = maintenanceActive
    }

    public var userFacingGuardDescription: String {
        if let s = highestAcceptedSequence {
            return L10n.t(.uiUpdate138, String(describing: s))
        }
        return L10n.t(.updateNullValue)
    }
}

public struct UpdateCachedCandidate: Codable, Equatable {
    public let candidateId: String
    public let releaseId: String
    public let sequence: UInt64
    public let manifestSha256: String
    enum CodingKeys: String, CodingKey {
        case sequence
        case candidateId = "candidate_id"
        case releaseId = "release_id"
        case manifestSha256 = "manifest_sha256"
    }
}

public struct UpdateDownloadCache: Codable, Equatable {
    public let status: String
    public let candidates: [UpdateCachedCandidate]
}

public struct UpdateStatusPayload: Codable, Equatable {
    public let currentRelease: UpdateReleaseInfo
    public let candidateRelease: UpdateCandidateSummary?
    public let transaction: UpdateTransactionInfo
    public let guardInfo: UpdateGuardInfo
    public let downloadCache: UpdateDownloadCache?

    enum CodingKeys: String, CodingKey {
        case currentRelease = "current_release"
        case candidateRelease = "candidate_release"
        case transaction
        case guardInfo = "guard"
        case downloadCache = "download_cache"
    }

    public init(
        currentRelease: UpdateReleaseInfo,
        candidateRelease: UpdateCandidateSummary? = nil,
        transaction: UpdateTransactionInfo,
        guardInfo: UpdateGuardInfo,
        downloadCache: UpdateDownloadCache? = nil
    ) {
        self.currentRelease = currentRelease
        self.candidateRelease = candidateRelease
        self.transaction = transaction
        self.guardInfo = guardInfo
        self.downloadCache = downloadCache
    }
}

public enum UpdateCheckStatus: String, Codable, Equatable {
    case unconfigured
    case unverifiedTrustRoot = "unverified_trust_root"
    case alreadyInstalled = "already_installed"
    case incompatible
    case available
}

public struct UpdateCandidateDetail: Codable, Equatable {
    public let releaseId: String
    public let sequence: UInt64
    public let publishedAt: String?
    public let sizeBytes: UInt64?
    public let releaseNotes: String?
    public let compatible: Bool
    public let requiresLocalSigning: Bool

    enum CodingKeys: String, CodingKey {
        case releaseId = "release_id"
        case sequence
        case publishedAt = "published_at"
        case sizeBytes = "size_bytes"
        case releaseNotes = "release_notes"
        case compatible
        case requiresLocalSigning = "requires_local_signing"
    }

    public init(
        releaseId: String,
        sequence: UInt64,
        publishedAt: String? = nil,
        sizeBytes: UInt64? = nil,
        releaseNotes: String? = nil,
        compatible: Bool = true,
        requiresLocalSigning: Bool = true
    ) {
        self.releaseId = releaseId
        self.sequence = sequence
        self.publishedAt = publishedAt
        self.sizeBytes = sizeBytes
        self.releaseNotes = releaseNotes
        self.compatible = compatible
        self.requiresLocalSigning = requiresLocalSigning
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.releaseId = try container.decode(String.self, forKey: .releaseId)
        self.sequence = try container.decode(UInt64.self, forKey: .sequence)
        if !container.contains(.publishedAt) {
            self.publishedAt = nil
        } else if try container.decodeNil(forKey: .publishedAt) {
            self.publishedAt = nil
        } else if let text = try? container.decode(String.self, forKey: .publishedAt) {
            self.publishedAt = text
        } else {
            let timestamp = try container.decode(UInt64.self, forKey: .publishedAt)
            let formatter = DateFormatter()
            formatter.locale = Locale(identifier: "zh_CN")
            formatter.timeZone = TimeZone(secondsFromGMT: 0)
            formatter.dateFormat = "yyyy-MM-dd HH:mm 'UTC'"
            self.publishedAt = formatter.string(from: Date(timeIntervalSince1970: TimeInterval(timestamp)))
        }
        self.sizeBytes = try container.decodeIfPresent(UInt64.self, forKey: .sizeBytes)
        self.releaseNotes = try container.decodeIfPresent(String.self, forKey: .releaseNotes)
        self.compatible = (try container.decodeIfPresent(Bool.self, forKey: .compatible)) ?? true
        self.requiresLocalSigning = (try container.decodeIfPresent(Bool.self, forKey: .requiresLocalSigning)) ?? true
    }
}

public struct UpdateVerificationInfo: Codable, Equatable {
    public let publisherVerified: Bool
    public let keyId: String?

    enum CodingKeys: String, CodingKey {
        case publisherVerified = "publisher_verified"
        case keyId = "key_id"
    }

    public init(publisherVerified: Bool, keyId: String? = nil) {
        self.publisherVerified = publisherVerified
        self.keyId = keyId
    }
}

public struct UpdateCheckResult: Codable, Equatable {
    public let status: UpdateCheckStatus
    public let reason: String?
    public let candidate: UpdateCandidateDetail?
    public let verification: UpdateVerificationInfo?
    public let manifestSha256: String?

    enum CodingKeys: String, CodingKey {
        case status, reason, candidate, verification
        case manifestSha256 = "manifest_sha256"
    }

    public init(
        status: UpdateCheckStatus,
        reason: String? = nil,
        candidate: UpdateCandidateDetail? = nil,
        verification: UpdateVerificationInfo? = nil,
        manifestSha256: String? = nil
    ) {
        self.status = status
        self.reason = reason
        self.candidate = candidate
        self.verification = verification
        self.manifestSha256 = manifestSha256
    }
}

public struct UpdateSigningStatus: Equatable {
    public let keychainAvailable: Bool
    public let localCertificateFound: Bool
    public let lastError: String?

    public init(keychainAvailable: Bool, localCertificateFound: Bool, lastError: String? = nil) {
        self.keychainAvailable = keychainAvailable
        self.localCertificateFound = localCertificateFound
        self.lastError = lastError
    }

    public var canPerformLocalSigning: Bool {
        return keychainAvailable && localCertificateFound
    }

    public var userFacingDescription: String {
        if canPerformLocalSigning {
            return L10n.t(.updateKeychainReady)
        }
        if let err = lastError, !err.isEmpty {
            return L10n.t(.updateSigningUnavailableFmt, String(describing: err))
        }
        if !keychainAvailable {
            return L10n.t(.updateKeychainLocked)
        }
        return L10n.t(.updateCertNotFound)
    }
}

public enum UpdateClientError: LocalizedError, Equatable {
    case networkOffline(String)
    case commandFailed(code: Int32, message: String)
    case parseError(String)

    public var errorDescription: String? {
        switch self {
        case .networkOffline(let msg): return L10n.t(.updateErrNetworkOfflineFmt, String(describing: msg))
        case .commandFailed(let code, let msg): return L10n.t(.uiUpdate139, String(describing: code), String(describing: msg))
        case .parseError(let msg): return L10n.t(.updateErrParseFmt, String(describing: msg))
        }
    }
}

// MARK: - Rollback copy (暂用中文硬编码，后续统一迁入 L10n)
//
// 说明：这些文案只描述界面行为与更新器返回的应用自有原因，任何失败路径都不得
// 拼接命令原始输出、密钥或第三方原文。
private enum RollbackStrings {
    static let sectionTitle = L10n.t(.updatePageSectionRollback)
    static let notice = L10n.t(.updateRollbackNotice)
    static let labelVersion = L10n.t(.updateLabelRollbackVersion)
    static let labelEligibility = L10n.t(.updateLabelRollbackEligibility)
    static let buttonTitle = L10n.t(.uiUpdate140)
    static let buttonTooltip = L10n.t(.uiUpdate141)
    static let querying = L10n.t(.uiUpdate142)
    static let unknown = L10n.t(.statusUnknown)
    static let noPreviousVersion = L10n.t(.updatePageNoPreviousVersion)
    static let noDetectedVersion = L10n.t(.updateNoRollbackDetected)
    static let unavailable = L10n.t(.updatePageRollbackUnavailable)
    static let timeout = L10n.t(.updateRollbackTimeout)
    static let noOutput = L10n.t(.updateRollbackNoOutput)
    static let success = L10n.t(.updatePageRollbackSuccess)
    static let confirmButton = L10n.t(.brainPageRollbackConfirmButton)
    static let cancel = L10n.t(.cancel)
    static let confirmCheckbox = L10n.t(.updatePageRollbackCheckboxPrompt)
    static let cancelled = L10n.t(.brainRollbackCancelledCheckbox)
    static let eligible = L10n.t(.updateReasonSafe)
    static let notEligible = L10n.t(.updateReasonCannot)
    static let installedAtPrefix = L10n.t(.uiUpdate143)
    static let noMatchingCompleted = L10n.t(.updateReasonNoMatching)
    static let previousCorrupt = L10n.t(.updateReasonPrevCorrupt)
    static let backupCorrupt = L10n.t(.updateReasonBackupCorrupt)
    static let notSupportedByRelease = L10n.t(.updateReasonNotSupported)
    static let schemaChanged = L10n.t(.updateReasonSchemaChanged)
    static let checkpointRequired = L10n.t(.updateReasonCheckpointRequired)
    static let stopCoreFirst = L10n.t(.updateReasonStopCoreFirst)
    static let recoveryRequired = L10n.t(.updateReasonRecoveryRequired)
    static let installRootUnconfigured = L10n.t(.updateReasonInstallRootUnconfigured)
    static let rollbackStateInvalid = L10n.t(.updateReasonRollbackStateInvalid)

    static func confirmTitle(_ version: String) -> String {
        return L10n.t(.updateRollbackConfirmTitleFmt, String(describing: version))
    }

    static let confirmBody = L10n.t(.updateRollbackConfirmBody)

    static func inProgress(_ version: String) -> String {
        return L10n.t(.updateRollbackingFmt, String(describing: version))
    }

    static func failed(_ reason: String) -> String {
        return L10n.t(.updateRollbackFailedFmt, String(describing: reason))
    }

    static func cannotRollback(_ reason: String) -> String {
        return L10n.t(.uiUpdate144, String(describing: reason))
    }

    static func exitCode(_ code: Int32) -> String {
        return L10n.t(.uiUpdate145, String(describing: code))
    }

    /// 更新器返回的原因是应用自有文案（见 updater/app_rollback.rs）；这里再做一次
    /// 去掉控制字符并限长，避免任何原始输出原样进入界面。
    static func safeReasonText(_ raw: String) -> String {
        let cleaned = raw.components(separatedBy: CharacterSet.controlCharacters).joined()
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty else { return notEligible }
        return cleaned.count > 160 ? String(cleaned.prefix(160)) + "…" : cleaned
    }
}

// MARK: - Rollback Data Models

public struct UpdateError: Error, CustomStringConvertible, Equatable {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var description: String { message }
}

/// “整包回滚到上一版本”状态，字段与 `wechat-updater rollback-status` 的 JSON 契约一致。
public struct RollbackStatusInfo: Codable, Equatable {
    public let version: String?
    public let installedAt: Double?
    public let canRollback: Bool
    public let reason: String?

    enum CodingKeys: String, CodingKey {
        case version
        case installedAt = "installed_at"
        case canRollback = "can_rollback"
        case reason
    }

    public init(version: String? = nil, installedAt: Double? = nil, canRollback: Bool = false, reason: String? = nil) {
        self.version = version
        self.installedAt = installedAt
        self.canRollback = canRollback
        self.reason = reason
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.version = try container.decodeIfPresent(String.self, forKey: .version)
        self.installedAt = try container.decodeIfPresent(Double.self, forKey: .installedAt)
        self.canRollback = (try container.decodeIfPresent(Bool.self, forKey: .canRollback)) ?? false
        self.reason = try container.decodeIfPresent(String.self, forKey: .reason)
    }

    /// 面向用户的原因说明：已知稳定码映射为固定中文；其余按应用自有文案清洗后展示。
    public var localizedReason: String {
        guard let raw = reason?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return canRollback ? RollbackStrings.eligible : RollbackStrings.notEligible
        }
        switch raw {
        case "no_previous_version": return RollbackStrings.noPreviousVersion
        case "no_matching_completed_update": return RollbackStrings.noMatchingCompleted
        case "previous_release_corrupt": return RollbackStrings.previousCorrupt
        case "backup_corrupt": return RollbackStrings.backupCorrupt
        case "rollback_not_supported_by_release": return RollbackStrings.notSupportedByRelease
        case "database_schema_changed": return RollbackStrings.schemaChanged
        case "database_checkpoint_required": return RollbackStrings.checkpointRequired
        case "stop_core_first": return RollbackStrings.stopCoreFirst
        case "recovery_required": return RollbackStrings.recoveryRequired
        case "install_root_unconfigured": return RollbackStrings.installRootUnconfigured
        case "rollback_state_invalid": return RollbackStrings.rollbackStateInvalid
        default: return RollbackStrings.safeReasonText(raw)
        }
    }

    public var formattedInstalledAt: String {
        guard let ts = installedAt, ts > 0 else { return RollbackStrings.unknown }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "zh_CN")
        formatter.timeZone = TimeZone.current
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        return formatter.string(from: Date(timeIntervalSince1970: TimeInterval(ts)))
    }
}

// MARK: - Update Page Pure Logic

public enum UpdatePageLogic {
    public static func parseStatusPayload(jsonString: String) throws -> UpdateStatusPayload {
        guard let data = jsonString.data(using: .utf8) else {
            throw UpdateClientError.parseError(L10n.t(.uiUpdate146))
        }
        let decoder = JSONDecoder()
        return try decoder.decode(UpdateStatusPayload.self, from: data)
    }

    public static func parseCheckPayload(jsonString: String) throws -> UpdateCheckResult {
        guard let data = jsonString.data(using: .utf8) else {
            throw UpdateClientError.parseError(L10n.t(.uiUpdate146))
        }
        let decoder = JSONDecoder()
        return try decoder.decode(UpdateCheckResult.self, from: data)
    }

    public static func canInstall(
        checkResult: UpdateCheckResult?,
        transaction: UpdateTransactionStatus
    ) -> Bool {
        guard let result = checkResult,
              result.status == .available,
              result.candidate != nil,
              result.verification?.publisherVerified == true else { return false }
        return transaction == .idle || transaction == .committed
    }

    public static func recoveryGuide(for transaction: UpdateTransactionInfo) -> String {
        guard transaction.recoveryRequired else { return L10n.t(.updateRecoveryNormal) }
        let stage = transaction.stage ?? L10n.t(.uiUpdate147)
        let err = transaction.error ?? L10n.t(.brainErrorUnknown)
        let tx = transaction.transactionId ?? L10n.t(.uiUpdate148)

        return L10n.t(.uiResidualUpdateRecoveryGuide, String(describing: tx), String(describing: stage), String(describing: err))
    }

    public static func formatBytes(_ bytes: UInt64) -> String {
        let kb = Double(bytes) / 1024.0
        if kb < 1024.0 {
            return String(format: "%.1f KB", kb)
        }
        let mb = kb / 1024.0
        return String(format: "%.2f MB", mb)
    }
}

public struct UpdateDownloadReceipt: Decodable, Equatable {
    public let status: String
    public let candidateId: String
    public let releaseId: String
    public let sequence: UInt64
    public let manifestSha256: String
    enum CodingKeys: String, CodingKey {
        case status, sequence
        case candidateId = "candidate_id"
        case releaseId = "release_id"
        case manifestSha256 = "manifest_sha256"
    }
}

public struct UpdateInstallReceipt: Decodable, Equatable {
    public let status: String
    public let releaseId: String
    public let sequence: UInt64
    public let installedAt: UInt64?
    public let transactionId: String?
    public let restartRequested: Bool?
    public let restarted: Bool?
    enum CodingKeys: String, CodingKey {
        case status, sequence, restarted
        case releaseId = "release_id"
        case installedAt = "installed_at"
        case transactionId = "transaction_id"
        case restartRequested = "restart_requested"
    }
}

public struct UpdateProgressInfo: Decodable, Equatable {
    public let phase: String
    public let percent: Int?
    public let releaseId: String?
    enum CodingKeys: String, CodingKey {
        case phase, percent
        case releaseId = "release_id"
    }
    public init(phase: String, percent: Int? = nil, releaseId: String? = nil) {
        self.phase = phase
        self.percent = percent
        self.releaseId = releaseId
    }
}

private struct UpdaterCapabilityResponse: Decodable {
    struct Capabilities: Decodable { let schema: UInt32; let download: Bool; let install: Bool? }
    let status: String
    let maintenanceActive: Bool?
    let capabilities: Capabilities?
    enum CodingKeys: String, CodingKey {
        case status, capabilities
        case maintenanceActive = "maintenance_active"
    }
    var canDownload: Bool {
        capabilities?.schema == 1 && capabilities?.download == true && maintenanceActive == false && ["idle", "committed"].contains(status)
    }
    var canInstall: Bool {
        canDownload && capabilities?.install == true
    }
}

// MARK: - Update Client

public final class UpdateClient {
    public typealias CommandExecutor = (String, [String], Double) -> ControlRun

    private let configPath: String
    private let executor: CommandExecutor

    public init(configPath: String? = nil, executor: @escaping CommandExecutor = runUpdatePageCommand) {
        self.configPath = configPath ?? (FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".WeChatRPABot/config.json").path)
        self.executor = executor
    }

    public func fetchStatus() throws -> UpdateStatusPayload {
        let args = ["control", "update-status", "--config", configPath]
        let run = executor(controlBinaryPath(), args, 10.0)
        guard run.status == 0 && !run.timedOut else {
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainErrorUnknown)
            throw UpdateClientError.commandFailed(code: run.status, message: errStr)
        }
        let outStr = String(data: run.output, encoding: .utf8) ?? "{}"
        return try UpdatePageLogic.parseStatusPayload(jsonString: outStr)
    }

    public func checkUpdate(manifestPath: String? = nil) throws -> UpdateCheckResult {
        var args = ["control", "update-check", "--config", configPath]
        if let mp = manifestPath, !mp.isEmpty {
            args.append("--manifest")
            args.append(mp)
        }
        let run = executor(controlBinaryPath(), args, 15.0)
        guard run.status == 0 && !run.timedOut else {
            let errStr = String(data: run.output, encoding: .utf8) ?? L10n.t(.brainErrorUnknown)
            throw UpdateClientError.commandFailed(code: run.status, message: errStr)
        }
        let outStr = String(data: run.output, encoding: .utf8) ?? "{}"
        return try UpdatePageLogic.parseCheckPayload(jsonString: outStr)
    }
    private func updaterPath() throws -> String {
        let path = URL(fileURLWithPath: controlBinaryPath()).deletingLastPathComponent().appendingPathComponent("wechat-updater").path
        var file = stat()
        var parent = stat()
        let directory = (path as NSString).deletingLastPathComponent
        guard lstat(path, &file) == 0, file.st_mode & S_IFMT == S_IFREG,
              file.st_uid == geteuid(), file.st_mode & 0o022 == 0,
              lstat(directory, &parent) == 0, parent.st_mode & S_IFMT == S_IFDIR,
              parent.st_uid == geteuid(), parent.st_mode & 0o022 == 0,
              FileManager.default.isExecutableFile(atPath: path) else {
            throw UpdateClientError.parseError(L10n.t(.uiUpdate149))
        }
        return path
    }

    public func supportsDownload() throws -> Bool {
        let run = executor(try updaterPath(), ["status", "--config", configPath], 5)
        guard run.status == 0 && !run.timedOut else { return false }
        return (try JSONDecoder().decode(UpdaterCapabilityResponse.self, from: run.output)).canDownload
    }

    public func supportsInstall() throws -> Bool {
        let run = executor(try updaterPath(), ["status", "--config", configPath], 5)
        guard run.status == 0 && !run.timedOut else { return false }
        return (try JSONDecoder().decode(UpdaterCapabilityResponse.self, from: run.output)).canInstall
    }

    public func fetchProgress() -> UpdateProgressInfo? {
        guard let executable = try? updaterPath() else { return nil }
        let run = executor(executable, ["progress", "--config", configPath], 4)
        guard run.status == 0, !run.timedOut else { return nil }
        return try? JSONDecoder().decode(UpdateProgressInfo.self, from: run.output)
    }

    public func downloadUpdate(expected: UpdateCheckResult) throws -> UpdateDownloadReceipt {
        guard expected.status == .available, expected.verification?.publisherVerified == true,
              let digest = expected.manifestSha256, digest.count == 64,
              digest.allSatisfy({ $0.isHexDigit }), let candidate = expected.candidate,
              try supportsDownload() else {
            throw UpdateClientError.parseError(L10n.t(.uiUpdate150))
        }
        let run = executor(try updaterPath(), ["download", "--config", configPath], 660)
        guard run.status == 0 && !run.timedOut else {
            let text = String(data: run.output, encoding: .utf8) ?? ""
            let message = text.contains("download_cache_quota_exceeded") ? L10n.t(.uiUpdate151) : text.contains("concurrent_download_in_progress") ? L10n.t(.uiUpdate152) : L10n.t(.uiUpdate153)
            throw UpdateClientError.commandFailed(code: run.status, message: message)
        }
        let receipt = try JSONDecoder().decode(UpdateDownloadReceipt.self, from: run.output)
        guard receipt.status == "downloaded", UUID(uuidString: receipt.candidateId)?.uuidString.lowercased() == receipt.candidateId,
              receipt.releaseId == candidate.releaseId, receipt.sequence == candidate.sequence,
              receipt.manifestSha256 == digest else {
            throw UpdateClientError.parseError(L10n.t(.uiUpdate154))
        }
        return receipt
    }

    public func installUpdate(expected: UpdateCheckResult, receipt: UpdateDownloadReceipt) throws -> UpdateInstallReceipt {
        guard expected.status == .available, expected.verification?.publisherVerified == true,
              let candidate = expected.candidate,
              receipt.status == "downloaded",
              receipt.releaseId == candidate.releaseId, receipt.sequence == candidate.sequence,
              try supportsInstall() else {
            throw UpdateClientError.parseError(L10n.t(.updateSimpleNotSupported))
        }
        let run = executor(try updaterPath(), ["install", "--config", configPath, "--candidate", receipt.candidateId], 300)
        guard run.status == 0, !run.timedOut else {
            let text = String(data: run.output, encoding: .utf8) ?? ""
            if text.contains("recovery_required") { throw UpdateClientError.commandFailed(code: run.status, message: L10n.t(.updateSimpleRecoveryNeeded)) }
            throw UpdateClientError.commandFailed(code: run.status, message: L10n.t(.updateSimpleInstallFailed))
        }
        let installed = try JSONDecoder().decode(UpdateInstallReceipt.self, from: run.output)
        guard installed.status == "committed", installed.releaseId == candidate.releaseId,
              installed.sequence == candidate.sequence else {
            throw UpdateClientError.parseError(L10n.t(.updateSimpleInstallFailed))
        }
        return installed
    }

    /// 查询「整包回滚到上一版本」是否可用。失败一律收敛为固定文案，
    /// 不向上传递命令原始输出或第三方错误文本。
    public func fetchRollbackStatus() -> Result<RollbackStatusInfo, UpdateError> {
        let executable: String
        do { executable = try updaterPath() } catch {
            return .failure(UpdateError(RollbackStrings.unavailable))
        }
        let run = executor(executable, ["rollback-status", "--config", configPath], 10.0)
        guard !run.timedOut, run.status == 0 else {
            return .failure(UpdateError(RollbackStrings.unavailable))
        }
        do {
            return .success(try JSONDecoder().decode(RollbackStatusInfo.self, from: run.output))
        } catch {
            return .failure(UpdateError(RollbackStrings.unavailable))
        }
    }

    /// 执行整包回滚：由更新器直接换回上一个已安装的 .app。
    /// `expectedVersion` 取自已展示的回滚状态，防止查询后状态漂移导致误回滚。
    public func executeRollback(expectedVersion: String) -> Result<String, UpdateError> {
        guard !expectedVersion.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return .failure(UpdateError(RollbackStrings.unavailable))
        }
        let executable: String
        do { executable = try updaterPath() } catch {
            return .failure(UpdateError(RollbackStrings.unavailable))
        }
        let args = ["rollback", "--config", configPath, "--expected-version", expectedVersion]
        let run = executor(executable, args, 30.0)
        guard !run.timedOut else { return .failure(UpdateError(RollbackStrings.timeout)) }
        guard run.status == 0 else { return .failure(UpdateError(RollbackStrings.exitCode(run.status))) }
        guard !run.output.isEmpty else { return .failure(UpdateError(RollbackStrings.noOutput)) }
        return .success(RollbackStrings.success)
    }

}

// MARK: - Update Page View Controller

public final class UpdatePageController: NSViewController, ShellPageActionProviding {
    var confirmUpdate: ((String) -> Bool)?
    private enum Operation { case idle, checking, downloading, installing }

    private let context: StatusPanelController
    private var client: UpdateClient
    private var currentStatusPayload: UpdateStatusPayload?
    private var currentCheckResult: UpdateCheckResult?
    private var downloadSupported = false
    private var installSupported = false
    private var operation: Operation = .idle
    private var downloadedReceipt: UpdateDownloadReceipt?
    private var progressTimer: Timer?
    private var progressPollInFlight = false

    private let currentVersionLabel = NSTextField(wrappingLabelWithString: "—")
    private let currentUpdatedLabel = NSTextField(wrappingLabelWithString: "")
    private let candidateVersionLabel = NSTextField(wrappingLabelWithString: "—")
    private let candidateUpdatedLabel = NSTextField(wrappingLabelWithString: "")
    private let feedbackLabel = NSTextField(wrappingLabelWithString: "")
    private let progressStageLabel = NSTextField(wrappingLabelWithString: "")
    private let progressBar = NSProgressIndicator()
    private let progressBox = NSBox()
    private let checkButton = ThemePrimaryButton(title: L10n.t(.uiUpdate160), target: nil, action: nil)
    private var topActionRow: NSStackView?
    public let contentStack = NSStackView()

    public init(context: StatusPanelController, client: UpdateClient? = nil) {
        self.context = context
        self.client = client ?? UpdateClient()
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    deinit {
        progressTimer?.invalidate()
    }

    public override func loadView() {
        self.view = NSView(frame: NSRect(x: 0, y: 0, width: 720, height: 520))
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        setupUI()
        loadInitialStatus()
    }

    private func createSectionBox(title: String) -> NSBox {
        let box = NSBox()
        box.title = title
        box.boxType = .primary
        box.translatesAutoresizingMaskIntoConstraints = false
        return box
    }

    private func addRow(_ view: NSView, to stack: NSStackView) {
        view.translatesAutoresizingMaskIntoConstraints = false
        stack.addArrangedSubview(view)
        view.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    private func makeBody() -> NSStackView {
        let body = NSStackView()
        body.orientation = .vertical
        body.alignment = .leading
        body.spacing = 8
        body.translatesAutoresizingMaskIntoConstraints = false
        return body
    }

    private func setupUI() {
        view.wantsLayer = true
        view.layer?.backgroundColor = Theme.Colors.cardBackground.cgColor

        let scroll = NSScrollView()
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        contentStack.orientation = .vertical
        contentStack.alignment = .leading
        contentStack.spacing = ThemePageStyle.cardSpacing
        contentStack.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(contentStack)
        scroll.documentView = document
        view.addSubview(scroll)

        checkButton.target = self
        checkButton.action = #selector(handlePrimaryAction)
        checkButton.identifier = NSUserInterfaceItemIdentifier("update.primaryAction")
        checkButton.setContentHuggingPriority(.required, for: .horizontal)
        let actionRow = NSStackView()
        actionRow.orientation = .horizontal
        actionRow.alignment = .centerY
        let spacer = NSView()
        spacer.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        actionRow.addArrangedSubview(spacer)
        actionRow.addArrangedSubview(checkButton)
        topActionRow = actionRow
        addRow(actionRow, to: contentStack)

        // 当前版本：只展示版本号和更新时间。
        let currentBox = createSectionBox(title: L10n.t(.updateSimpleCurrentTitle))
        let currentBody = makeBody()
        currentVersionLabel.font = NSFont.systemFont(ofSize: 24, weight: .semibold)
        currentVersionLabel.textColor = Theme.Colors.textPrimary
        currentUpdatedLabel.font = NSFont.systemFont(ofSize: 13)
        currentUpdatedLabel.textColor = Theme.Colors.textSecondary
        addRow(currentVersionLabel, to: currentBody)
        addRow(currentUpdatedLabel, to: currentBody)
        currentBox.setContent(currentBody, inset: ThemePageStyle.cardInset)
        contentStack.addArrangedSubview(currentBox)
        currentBox.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true

        // 可用更新：只展示版本号、发布时间和必要的结果提示。
        let candidateBox = createSectionBox(title: L10n.t(.updateSimpleAvailableTitle))
        let candidateBody = makeBody()
        candidateVersionLabel.font = NSFont.systemFont(ofSize: 20, weight: .semibold)
        candidateVersionLabel.textColor = Theme.Colors.textPrimary
        candidateUpdatedLabel.font = NSFont.systemFont(ofSize: 13)
        candidateUpdatedLabel.textColor = Theme.Colors.textSecondary
        feedbackLabel.font = NSFont.systemFont(ofSize: 13)
        feedbackLabel.textColor = Theme.Colors.textSecondary
        feedbackLabel.stringValue = L10n.t(.updateSimpleNotChecked)
        addRow(candidateVersionLabel, to: candidateBody)
        addRow(candidateUpdatedLabel, to: candidateBody)
        addRow(feedbackLabel, to: candidateBody)
        candidateBox.setContent(candidateBody, inset: ThemePageStyle.cardInset)
        contentStack.addArrangedSubview(candidateBox)
        candidateBox.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true

        // 更新进度：仅真实更新期间展示。
        progressBox.title = L10n.t(.updateSimpleProgressTitle)
        progressBox.boxType = .primary
        progressBox.translatesAutoresizingMaskIntoConstraints = false
        let progressBody = makeBody()
        progressStageLabel.font = NSFont.systemFont(ofSize: 13, weight: .medium)
        progressStageLabel.textColor = Theme.Colors.textPrimary
        progressBar.minValue = 0
        progressBar.maxValue = 100
        progressBar.isIndeterminate = false
        progressBar.controlSize = .small
        progressBar.translatesAutoresizingMaskIntoConstraints = false
        addRow(progressStageLabel, to: progressBody)
        addRow(progressBar, to: progressBody)
        progressBar.heightAnchor.constraint(equalToConstant: 8).isActive = true
        progressBox.setContent(progressBody, inset: ThemePageStyle.cardInset)
        progressBox.isHidden = true
        contentStack.addArrangedSubview(progressBox)
        progressBox.widthAnchor.constraint(equalTo: contentStack.widthAnchor).isActive = true

        NSLayoutConstraint.activate([
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: view.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            contentStack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 24),
            contentStack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -24),
            contentStack.topAnchor.constraint(equalTo: document.topAnchor, constant: 18),
            contentStack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -24)
        ])
        refreshActionButton()
    }

    private func versionRecordURL() -> URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".wechat-rpa/VERSION")
    }

    private func runningAppTitle() -> String {
        if let text = try? String(contentsOf: versionRecordURL(), encoding: .utf8) {
            let recorded = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if !recorded.isEmpty && recorded.count <= 128 { return "Wbot " + recorded }
        }
        guard let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String,
              !version.isEmpty else { return "Wbot" }
        return "Wbot " + version
    }

    private func deployedAtTimestamp() -> Double? {
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: versionRecordURL().path),
              let date = attributes[.modificationDate] as? Date else { return nil }
        return date.timeIntervalSince1970
    }

    private func formatDate(_ timestamp: Double) -> String {
        guard timestamp > 0 else { return L10n.t(.updateSimpleUnknown) }
        let formatter = DateFormatter()
        formatter.locale = Locale.current
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        return formatter.string(from: Date(timeIntervalSince1970: timestamp))
    }

    private func formatPublished(_ raw: String?) -> String {
        guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return L10n.t(.updateSimpleUnknown)
        }
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        var date = iso.date(from: raw)
        if date == nil {
            iso.formatOptions = [.withInternetDateTime]
            date = iso.date(from: raw)
        }
        if let date = date {
            return formatDate(date.timeIntervalSince1970)
        }
        let utc = DateFormatter()
        utc.locale = Locale(identifier: "en_US_POSIX")
        utc.timeZone = TimeZone(secondsFromGMT: 0)
        utc.dateFormat = "yyyy-MM-dd HH:mm 'UTC'"
        if let date = utc.date(from: raw) {
            return formatDate(date.timeIntervalSince1970)
        }
        return raw
    }

    public func loadInitialStatus() {
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let payload = try? client.fetchStatus()
            DispatchQueue.main.async {
                guard let self = self, let payload = payload else { return }
                self.applyStatusPayload(payload)
            }
        }
    }

    public func applyStatusPayload(_ payload: UpdateStatusPayload) {
        self.currentStatusPayload = payload
        let release = payload.currentRelease
        if release.isTrustedInstalledRelease, let rid = release.releaseId, !rid.isEmpty {
            currentVersionLabel.stringValue = "Wbot " + rid
        } else {
            currentVersionLabel.stringValue = runningAppTitle()
        }
        let timeTimestamp = release.installedAt ?? deployedAtTimestamp()
        let timeText = timeTimestamp.map { formatDate($0) } ?? L10n.t(.updateSimpleUnknown)
        currentUpdatedLabel.stringValue = L10n.t(.updateSimpleUpdatedFmt, timeText)

        if payload.transaction.status == .recoveryRequired {
            currentCheckResult = nil
            feedbackLabel.stringValue = L10n.t(.updateSimpleRecoveryNeeded)
            feedbackLabel.textColor = Theme.Colors.statusErrorText
            progressBox.isHidden = true
            refreshActionButton()
        }
    }

    public func applyCheckResult(_ result: UpdateCheckResult) {
        currentCheckResult = nil
        let trusted = result.verification?.publisherVerified == true
        var version = "—"
        var updated = L10n.t(.updateSimpleUnknown)
        var feedback = ""
        var isError = false
        switch result.status {
        case .available where trusted:
            guard let candidate = result.candidate else {
                feedback = L10n.t(.updateSimpleCheckFailed)
                isError = true
                break
            }
            currentCheckResult = result
            version = candidate.releaseId
            updated = formatPublished(candidate.publishedAt)
        case .alreadyInstalled where trusted:
            currentCheckResult = result
            if let candidate = result.candidate {
                version = candidate.releaseId
                updated = formatPublished(candidate.publishedAt)
            }
            feedback = L10n.t(.updateSimpleUpToDate)
        case .unconfigured:
            feedback = L10n.t(.updateSimpleSourceMissing)
        case .incompatible:
            feedback = result.reason == "stable_only" ? L10n.t(.updateNoStableRelease) : L10n.t(.updateSimpleIncompatible)
            isError = true
        default:
            feedback = L10n.t(.updateSimpleUnverified)
            isError = true
        }
        candidateVersionLabel.stringValue = version
        candidateUpdatedLabel.stringValue = L10n.t(.updateSimpleUpdatedFmt, updated)
        feedbackLabel.stringValue = feedback
        feedbackLabel.textColor = isError ? Theme.Colors.statusErrorText : Theme.Colors.textSecondary
        progressBox.isHidden = true
        refreshActionButton()
    }

    private var canApplyUpdate: Bool {
        currentCheckResult?.status == .available
            && currentCheckResult?.verification?.publisherVerified == true
            && downloadSupported && installSupported
    }

    private func refreshActionButton() {
        switch operation {
        case .checking:
            checkButton.title = L10n.t(.updateSimpleChecking)
            checkButton.isEnabled = false
        case .downloading, .installing:
            let version = currentCheckResult?.candidate?.releaseId ?? ""
            checkButton.title = L10n.t(.updateSimpleUpdatingFmt, version)
            checkButton.isEnabled = false
        case .idle:
            if canApplyUpdate, let candidate = currentCheckResult?.candidate {
                checkButton.title = L10n.t(.updateSimpleUpdateToFmt, candidate.releaseId)
            } else {
                checkButton.title = L10n.t(.uiUpdate160)
            }
            checkButton.isEnabled = true
        }
    }

    @objc private func handlePrimaryAction() {
        guard operation == .idle else { return }
        if canApplyUpdate, let result = currentCheckResult {
            confirmAndStartUpdate(result)
        } else {
            startCheck()
        }
    }

    private func startCheck() {
        guard operation == .idle else { return }
        operation = .checking
        feedbackLabel.stringValue = L10n.t(.updateCheckingStatus)
        feedbackLabel.textColor = Theme.Colors.textSecondary
        progressBox.isHidden = true
        refreshActionButton()
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            do {
                let result = try client.checkUpdate()
                var downloadOK = false
                var installOK = false
                if result.status == .available, result.verification?.publisherVerified == true {
                    downloadOK = (try? client.supportsDownload()) ?? false
                    installOK = (try? client.supportsInstall()) ?? false
                }
                DispatchQueue.main.async {
                    guard let self = self else { return }
                    self.operation = .idle
                    self.downloadSupported = downloadOK
                    self.installSupported = installOK
                    self.applyCheckResult(result)
                    if self.currentCheckResult?.status == .available, !self.canApplyUpdate {
                        self.feedbackLabel.stringValue = L10n.t(.updateSimpleNotSupported)
                        self.feedbackLabel.textColor = Theme.Colors.statusErrorText
                    }
                    self.refreshActionButton()
                }
            } catch {
                DispatchQueue.main.async {
                    guard let self = self else { return }
                    self.operation = .idle
                    self.currentCheckResult = nil
                    self.downloadSupported = false
                    self.installSupported = false
                    self.candidateVersionLabel.stringValue = "—"
                    self.candidateUpdatedLabel.stringValue = L10n.t(.updateSimpleUpdatedFmt, L10n.t(.updateSimpleUnknown))
                    self.feedbackLabel.stringValue = L10n.t(.updateSimpleCheckFailed)
                    self.feedbackLabel.textColor = Theme.Colors.statusErrorText
                    self.progressBox.isHidden = true
                    self.refreshActionButton()
                }
            }
        }
    }

    private func confirmAndStartUpdate(_ expected: UpdateCheckResult) {
        guard let candidate = expected.candidate else { return }
        if let confirmUpdate = confirmUpdate {
            guard confirmUpdate(candidate.releaseId) else { return }
            startUpdateFlow(expected)
            return
        }
        let alert = NSAlert()
        alert.messageText = L10n.t(.updateSimpleConfirmTitleFmt, candidate.releaseId)
        alert.informativeText = L10n.t(.updateSimpleConfirmBody)
        alert.addButton(withTitle: L10n.t(.updateSimpleInstallButton))
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        startUpdateFlow(expected)
    }

    private func startUpdateFlow(_ expected: UpdateCheckResult) {
        guard operation == .idle, canApplyUpdate else { return }
        operation = .downloading
        downloadedReceipt = nil
        progressBox.isHidden = false
        progressBar.isIndeterminate = false
        progressBar.doubleValue = 0
        progressStageLabel.stringValue = L10n.t(.updateSimplePhaseDownloading)
        feedbackLabel.stringValue = ""
        refreshActionButton()
        startProgressTimer()
        let client = self.client
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            do {
                let receipt = try client.downloadUpdate(expected: expected)
                DispatchQueue.main.async {
                    guard let self = self, self.operation == .downloading else { return }
                    self.downloadedReceipt = receipt
                    self.operation = .installing
                    self.applyProgress(UpdateProgressInfo(phase: "preparing", percent: 60, releaseId: expected.candidate?.releaseId))
                    self.refreshActionButton()
                }
                let installReceipt = try client.installUpdate(expected: expected, receipt: receipt)
                DispatchQueue.main.async {
                    guard let self = self else { return }
                    self.stopProgressTimer()
                    self.operation = .idle
                    self.progressBar.isIndeterminate = false
                    self.progressBar.doubleValue = 100
                    self.progressStageLabel.stringValue = L10n.t(.updateSimplePhaseCompleted)
                    self.feedbackLabel.stringValue = installReceipt.restarted == true
                        ? L10n.t(.updateSimplePhaseCompleted)
                        : L10n.t(.updateSimpleRestartManually)
                    self.feedbackLabel.textColor = Theme.Colors.statusNormalText
                    self.currentCheckResult = nil
                    self.downloadSupported = false
                    self.installSupported = false
                    self.refreshActionButton()
                }
            } catch {
                DispatchQueue.main.async {
                    guard let self = self else { return }
                    self.stopProgressTimer()
                    self.operation = .idle
                    self.progressBox.isHidden = true
                    let message = error.localizedDescription
                    self.feedbackLabel.stringValue = message == L10n.t(.updateSimpleRecoveryNeeded)
                        ? message : L10n.t(.updateSimpleInstallFailed)
                    self.feedbackLabel.textColor = Theme.Colors.statusErrorText
                    self.refreshActionButton()
                }
            }
        }
    }

    private func startProgressTimer() {
        progressTimer?.invalidate()
        let timer = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in self?.pollProgress() }
        progressTimer = timer
        RunLoop.main.add(timer, forMode: .common)
    }

    private func stopProgressTimer() {
        progressTimer?.invalidate()
        progressTimer = nil
        progressPollInFlight = false
    }

    private func pollProgress() {
        guard !progressPollInFlight, operation == .downloading || operation == .installing else { return }
        progressPollInFlight = true
        let client = self.client
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let progress = client.fetchProgress()
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.progressPollInFlight = false
                guard self.operation == .downloading || self.operation == .installing, let progress = progress else { return }
                self.applyProgress(progress)
            }
        }
    }

    private func applyProgress(_ progress: UpdateProgressInfo) {
        if let percent = progress.percent {
            progressBar.stopAnimation(nil)
            progressBar.isIndeterminate = false
            progressBar.doubleValue = Double(max(0, min(100, percent)))
        } else if !progressBar.isIndeterminate {
            progressBar.isIndeterminate = true
            progressBar.startAnimation(nil)
        }
        var stage = phaseText(progress.phase)
        if let percent = progress.percent {
            stage += " \(percent)%"
        }
        progressStageLabel.stringValue = stage
    }

    private func phaseText(_ phase: String) -> String {
        switch phase {
        case "downloading": return L10n.t(.updateSimplePhaseDownloading)
        case "downloaded": return L10n.t(.updateSimplePhaseDownloaded)
        case "preparing", "verifying": return L10n.t(.updateSimplePhasePreparing)
        case "installing": return L10n.t(.updateSimplePhaseInstalling)
        case "committing": return L10n.t(.updateSimplePhaseCommitting)
        case "restarting": return L10n.t(.updateSimplePhaseRestarting)
        case "completed": return L10n.t(.updateSimplePhaseCompleted)
        case "rolling_back": return L10n.t(.updateSimplePhaseRollingBack)
        case "recovery_required": return L10n.t(.updateSimpleRecoveryNeeded)
        default: return L10n.t(.updateSimplePhaseDownloading)
        }
    }

    // MARK: - ShellPageActionProviding

    public func shellPageActionViews() -> [NSView] {
        guard let topActionRow else { return [] }
        let actionViews: [NSView] = [checkButton]
        for actionView in actionViews where topActionRow.arrangedSubviews.contains(actionView) {
            topActionRow.removeArrangedSubview(actionView)
            actionView.removeFromSuperview()
        }
        if let mainStack = topActionRow.superview as? NSStackView {
            mainStack.setCustomSpacing(0, after: topActionRow)
        }
        return actionViews
    }
}
