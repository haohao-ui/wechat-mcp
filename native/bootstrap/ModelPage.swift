// ModelPage.swift: Global model configuration view controller and validation logic (Issue #2 AC10).
// Minimum deployment target: macOS 12.0
import Foundation
import AppKit
import Darwin

// MARK: - Localized Strings (Integrated with L10n.swift)

public enum ModelPageStrings {
    // 页面标题与导言
    public static var pageTitle: String { L10n.t(.navModel) }
    public static var scopeNote: String { L10n.t(.modelPageScopeNote) }
    public static var statusConfigured: String { L10n.t(.modelConfigured) }
    public static var statusUnconfigured: String { L10n.t(.modelUnconfigured) }
    public static var tagDefault: String { L10n.t(.modelDefault) }

    // 状态横幅
    public static var bannerDefaultCodex: String { L10n.t(.modelPageBannerDefaultCodex) }
    public static var bannerUnset: String { L10n.t(.modelPageBannerUnset) }
    public static var bannerPendingRestart: String { L10n.t(.modelPageBannerPendingRestart) }
    public static var bannerErrorSummary: String { L10n.t(.modelPageBannerErrorSummary) }

    // 卡片 1: 接入方式
    public static var sectionBackend: String { L10n.t(.modelPageSectionBackend) }
    public static var backendCodexLabel: String { L10n.t(.modelPageBackendCodexLabel) }
    public static var backendOpenAILabel: String { L10n.t(.modelPageBackendOpenAILabel) }
    public static let backendCodex = "codex-exec"
    public static let backendOpenAI = "openai-compatible"
    public static var backendCodexDesc: String { L10n.t(.modelPageBackendCodexDesc) }
    public static var backendOpenAIDesc: String { L10n.t(.modelPageBackendOpenAIDesc) }

    // 卡片 2: 连接 (Connection) - 当 backend == "openai-compatible" 时展示
    public static var sectionConnection: String { L10n.t(.modelPageSectionConnection) }
    public static var fieldBaseUrl: String { L10n.t(.modelPageFieldBaseUrl) }
    public static let fieldBaseUrlPlaceholder = "https://"
    public static var fieldBaseUrlHelper: String { L10n.t(.modelPageFieldBaseUrlHelper) }

    public static var fieldModel: String { L10n.t(.modelPageFieldModel) }
    public static var fieldModelPlaceholder: String { L10n.t(.modelPageFieldModelPlaceholder) }

    public static var fieldKeySource: String { L10n.t(.modelPageFieldKeySource) }
    public static var keySourceEnv: String { L10n.t(.modelPageKeySourceEnv) }
    public static var keySourceFile: String { L10n.t(.modelPageKeySourceFile) }
    public static var keySourceEnvHelper: String { L10n.t(.modelPageKeySourceEnvHelper) }
    public static var keySourceFileHelper: String { L10n.t(.modelPageKeySourceFileHelper) }

    public static var fieldKeyStatus: String { L10n.t(.modelPageFieldKeyStatus) }
    public static var keyStatusConfigured: String { L10n.t(.modelConfigured) }
    public static var keyStatusUnconfigured: String { L10n.t(.modelUnconfigured) }
    public static var keyStatusEnvNotFound: String { L10n.t(.modelPageKeyStatusEnvNotFound) }
    public static var keyNeverExposed: String { L10n.t(.modelPageKeyNeverExposed) }

    // 卡片 3: 参数设置 (Model Parameters)
    public static var sectionParameters: String { L10n.t(.modelPageSectionParameters) }
    public static var fieldTimeout: String { L10n.t(.modelPageFieldTimeout) }
    public static var timeoutUnit: String { L10n.t(.unitSeconds) }
    public static var timeoutHelper: String { L10n.t(.modelPageTimeoutHelper) }

    public static var fieldSupportsImages: String { L10n.t(.modelPageFieldSupportsImages) }
    public static var supportsImagesHelper: String { L10n.t(.modelPageSupportsImagesHelper) }

    public static var fieldImagesPerCall: String { L10n.t(.modelPageFieldImagesPerCall) }
    public static var imagesPerCallHelper: String { L10n.t(.modelPageImagesPerCallHelper) }

    public static var fieldJsonOutput: String { L10n.t(.modelPageFieldJsonOutput) }
    public static var jsonOutputHelper: String { L10n.t(.modelPageJsonOutputHelper) }

    public static var fieldMaxTokens: String { L10n.t(.modelPageFieldMaxTokens) }
    public static var maxTokensReadOnly: String { L10n.t(.modelPageMaxTokensReadOnly) }

    // 卡片 4: 操作栏与按钮
    public static var buttonTest: String { L10n.t(.modelPageButtonTest) }
    public static var buttonSave: String { L10n.t(.actionSaveConfig) }
    public static var buttonDiscard: String { L10n.t(.modelPageButtonDiscard) }
    public static var buttonRestartCore: String { L10n.t(.actionRestartCore) }

    // 测试连接结果横幅
    public static var testPassedTitle: String { L10n.t(.modelPageTestPassedTitle) }
    public static var testPassedNote: String { L10n.t(.modelPageTestPassedNote) }
    public static var testFailedTitle: String { L10n.t(.modelPageTestFailedTitle) }
    public static var testFailedNote: String { L10n.t(.modelPageTestFailedNote) }

    // 二次确认弹窗
    public static var dialogConfirmTitle: String { L10n.t(.modelPageDialogConfirmTitle) }
    public static var dialogConfirmBody: String { L10n.t(.modelPageDialogConfirmBody) }
    public static var dialogConfirmCheckbox: String { L10n.t(.modelPageDialogConfirmCheckbox) }
    public static var dialogConfirmButton: String { L10n.t(.modelPageDialogConfirmButton) }
    public static var dialogCancelButton: String { L10n.t(.cancel) }

    // 字段错误提示
    public static var errorUrlRequired: String { L10n.t(.modelPageErrorUrlRequired) }
    public static var errorUrlInvalid: String { L10n.t(.modelPageErrorUrlInvalid) }
    public static var errorHttpsRequired: String { L10n.t(.modelPageErrorHttpsRequired) }
    public static var errorUrlCredentials: String { L10n.t(.modelPageErrorUrlCredentials) }
    public static var errorModelRequired: String { L10n.t(.modelPageErrorModelRequired) }
    public static var errorTimeoutRange: String { L10n.t(.modelPageErrorTimeoutRange) }
    public static var errorImagesRange: String { L10n.t(.modelPageErrorImagesRange) }
    public static var errorEnvRequired: String { L10n.t(.modelPageErrorEnvRequired) }
    public static var errorEnvInvalid: String { L10n.t(.modelPageErrorEnvInvalid) }
    public static var errorFileRequired: String { L10n.t(.modelPageErrorFileRequired) }
    public static var errorFileNotAbsolute: String { L10n.t(.modelPageErrorFileNotAbsolute) }
    public static var errorFilePermission: String { L10n.t(.modelPageErrorFilePermission) }
    public static var errorFileNotFoundOrAccess: String { L10n.t(.modelPageErrorFileNotFoundOrAccess) }
}

// MARK: - Model Draft Model

public struct ModelPageDraft: Equatable {
    public var backend: String
    public var baseUrl: String
    public var model: String
    public var keySource: String // "direct" | "env" | "file". No raw key is part of the draft.
    public var apiKeyEnv: String
    public var apiKeyFile: String
    public var supportsImages: Bool
    public var timeoutSeconds: String
    public var jsonOutput: Bool
    public var imagesPerModelCall: String

    public init(
        backend: String = "codex-exec",
        baseUrl: String = "",
        model: String = "",
        keySource: String = "env",
        apiKeyEnv: String = "",
        apiKeyFile: String = "",
        supportsImages: Bool = false,
        timeoutSeconds: String = "60",
        jsonOutput: Bool = true,
        imagesPerModelCall: String = "4"
    ) {
        self.backend = backend
        self.baseUrl = baseUrl
        self.model = model
        self.keySource = keySource
        self.apiKeyEnv = apiKeyEnv
        self.apiKeyFile = apiKeyFile
        self.supportsImages = supportsImages
        self.timeoutSeconds = timeoutSeconds
        self.jsonOutput = jsonOutput
        self.imagesPerModelCall = imagesPerModelCall
    }

    public static func fromConfig(_ raw: [String: Any]) -> ModelPageDraft {
        let mc = raw["model_config"] as? [String: Any] ?? [:]
        let backend = mc["backend"] as? String ?? "codex-exec"
        let name = mc["model"] as? String ?? ""
        let base = mc["base_url"] as? String ?? ""
        let file = mc["api_key_file"] as? String ?? ""
        let env = mc["api_key_env"] as? String ?? ""
        let source = !file.isEmpty ? (ModelKeyStore.local.owns(file) ? "direct" : "file") :
            (backend == "codex-exec" ? "direct" : "env")
        let timeout = mc["timeout_seconds"] as? Int ?? 60
        let supports = mc["supports_images"] as? Bool ?? false
        let json = mc["json_output"] as? Bool ?? true
        let images = raw["images_per_model_call"] as? Int ?? 4

        return ModelPageDraft(
            backend: backend,
            baseUrl: base,
            model: name,
            keySource: source,
            apiKeyEnv: env.isEmpty && source == "env" && base.contains("deepseek") ? "DEEPSEEK_API_KEY" : (env.isEmpty && source == "env" ? "OPENAI_API_KEY" : env),
            apiKeyFile: file,
            supportsImages: supports,
            timeoutSeconds: String(timeout),
            jsonOutput: json,
            imagesPerModelCall: String(images)
        )
    }

    public func toModelConfigForm() -> [String: Any] {
        var form: [String: Any] = [
            "backend": backend,
            "supports_images": supportsImages,
            "json_output": jsonOutput,
            "timeout_seconds": Int(timeoutSeconds) ?? 60,
            "images_per_model_call": Int(imagesPerModelCall) ?? 4
        ]
        if backend == "openai-compatible" {
            form["base_url"] = baseUrl.trimmingCharacters(in: .whitespacesAndNewlines)
            form["model"] = model.trimmingCharacters(in: .whitespacesAndNewlines)
            form["key_source"] = keySource == "direct" ? "file" : keySource
            if keySource == "env" {
                form["key_env_name"] = apiKeyEnv.trimmingCharacters(in: .whitespacesAndNewlines)
                form["api_key_env"] = apiKeyEnv.trimmingCharacters(in: .whitespacesAndNewlines)
            } else {
                form["key_file_path"] = apiKeyFile.trimmingCharacters(in: .whitespacesAndNewlines)
                form["api_key_file"] = apiKeyFile.trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
        return form
    }
}

// MARK: - Validation Logic

public struct ModelPageValidator {
    public static func validModelURL(_ value: String) -> (ok: Bool, reason: String?) {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return (false, ModelPageStrings.errorUrlRequired)
        }
        guard let url = URLComponents(string: trimmed), let host = url.host, !host.isEmpty else {
            return (false, ModelPageStrings.errorUrlInvalid)
        }
        if url.user != nil || url.password != nil || url.query != nil || trimmed.contains("?") || url.fragment != nil || trimmed.contains("#") {
            return (false, ModelPageStrings.errorUrlCredentials)
        }
        let isLocal = ["localhost", "127.0.0.1", "::1", "[::1]"].contains(host)
        if url.scheme == "https" || (url.scheme == "http" && isLocal) {
            return (true, nil)
        }
        return (false, ModelPageStrings.errorHttpsRequired)
    }

    public static func validEnvName(_ value: String) -> (ok: Bool, reason: String?) {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return (false, ModelPageStrings.errorEnvRequired)
        }
        let regex = try! NSRegularExpression(pattern: "^[A-Za-z_][A-Za-z0-9_]*$")
        let range = NSRange(location: 0, length: trimmed.utf16.count)
        if regex.firstMatch(in: trimmed, options: [], range: range) != nil {
            return (true, nil)
        }
        return (false, ModelPageStrings.errorEnvInvalid)
    }

    public static func validKeyFile(_ path: String) -> (ok: Bool, reason: String?) {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return (false, ModelPageStrings.errorFileRequired)
        }
        guard trimmed.hasPrefix("/") else {
            return (false, ModelPageStrings.errorFileNotAbsolute)
        }
        guard readKeyFile(trimmed) != nil else { return (false, ModelPageStrings.errorFilePermission) }
        return (true, nil)
    }

    static func readKeyFile(_ trimmed: String) -> String? {
        guard trimmed.hasPrefix("/") else { return nil }
        let fd = open(trimmed, O_RDONLY | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else {
            return nil
        }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? handle.close() }
        var info = stat()
        guard fstat(fd, &info) == 0,
              info.st_mode & S_IFMT == S_IFREG,
              info.st_mode & 0o777 == 0o600,
              info.st_uid == getuid() else {
            return nil
        }
        guard let data = try? handle.read(upToCount: 4097),
              let key = String(data: data, encoding: .utf8),
              validKeyContent(key) else {
            return nil
        }
        return key.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func validKeyContent(_ value: String) -> Bool {
        let key = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return !key.isEmpty && key.utf8.count <= 4096 && !key.contains(where: { $0.isWhitespace })
    }

    public static func isKeyConfigured(draft: ModelPageDraft) -> Bool {
        if draft.backend == "codex-exec" {
            return true
        }
        if draft.keySource == "env" {
            let env = draft.apiKeyEnv.trimmingCharacters(in: .whitespacesAndNewlines)
            guard validEnvName(env).ok else { return false }
            guard let val = ProcessInfo.processInfo.environment[env] else { return false }
            return validKeyContent(val)
        } else {
            return validKeyFile(draft.apiKeyFile).ok
        }
    }

    public static func validate(draft: ModelPageDraft) -> [String: String] {
        var errors: [String: String] = [:]

        // 超时时间
        let timeoutTrim = draft.timeoutSeconds.trimmingCharacters(in: .whitespacesAndNewlines)
        if let t = Int(timeoutTrim), (1...180).contains(t) {
            // ok
        } else {
            errors["timeout_seconds"] = ModelPageStrings.errorTimeoutRange
        }

        // 图片数
        if draft.supportsImages {
            let imgTrim = draft.imagesPerModelCall.trimmingCharacters(in: .whitespacesAndNewlines)
            if let img = Int(imgTrim), (1...16).contains(img) {
                // ok
            } else {
                errors["images_per_model_call"] = ModelPageStrings.errorImagesRange
            }
        }

        if draft.backend == "openai-compatible" {
            // base_url
            let urlCheck = validModelURL(draft.baseUrl)
            if !urlCheck.ok, let r = urlCheck.reason {
                errors["base_url"] = r
            }

            // model
            let modelTrim = draft.model.trimmingCharacters(in: .whitespacesAndNewlines)
            if !ModelDirectory.validName(modelTrim) {
                errors["model"] = ModelPageStrings.errorModelRequired
            }

            // key
            if draft.keySource == "env" {
                let envCheck = validEnvName(draft.apiKeyEnv)
                if !envCheck.ok, let r = envCheck.reason {
                    errors["api_key_env"] = r
                }
            } else {
                let fileCheck = validKeyFile(draft.apiKeyFile)
                if !fileCheck.ok, let r = fileCheck.reason {
                    errors["api_key_file"] = r
                }
            }
        }

        return errors
    }

    public static func isUnconfigured(draft: ModelPageDraft) -> Bool {
        if draft.backend == "codex-exec" {
            return false
        }
        let baseValid = validModelURL(draft.baseUrl).ok
        let modelValid = !draft.model.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let keyValid = isKeyConfigured(draft: draft)
        return !(baseValid && modelValid && keyValid)
    }
}

// MARK: - Probe Result & Runner

public enum ModelProbeResult: Equatable {
    case idle
    case success
    case failure(reason: String)
}

public protocol ModelProbeRunnerProtocol {
    func probe(config: ModelPageDraft, completion: @escaping (ModelProbeResult) -> Void)
}

public final class DefaultModelProbeRunner: ModelProbeRunnerProtocol {
    public init() {}

    public func probe(config: ModelPageDraft, completion: @escaping (ModelProbeResult) -> Void) {
        // 在后台线程执行只读探测，绝不暴露供应商原始报错或密钥
        DispatchQueue.global(qos: .userInitiated).async {
            if config.backend == "codex-exec" {
                // 检查本机 codex 是否存在且可执行
                let bin = ProcessInfo.processInfo.environment["WECHAT_CODEX_BIN"] ?? "codex"
                let ok: Bool
                if bin.contains("/") {
                    ok = FileManager.default.isExecutableFile(atPath: bin)
                } else if let paths = ProcessInfo.processInfo.environment["PATH"]?.split(separator: ":") {
                    ok = paths.contains { FileManager.default.isExecutableFile(atPath: String($0) + "/" + bin) }
                } else {
                    ok = false
                }
                DispatchQueue.main.async {
                    if ok {
                        completion(.success)
                    } else {
                        completion(.failure(reason: L10n.t(.modelCodexMissing)))
                    }
                }
                return
            }

            ModelDirectory.fetch(config, directKey: nil) { ids in
                completion(ids?.contains(config.model) == true ? .success : .failure(reason: ModelPageStrings.testFailedNote))
            }
        }
    }
}

// MARK: - Flipped Document View

public final class ModelPageFlippedView: NSView {
    public override var isFlipped: Bool { true }
}

// MARK: - ModelEditorController

public final class ModelEditorController: NSViewController {
    private let actionRow = NSStackView()
    private var editingID: String?
    private var inDialog = false
    var finish: (() -> Void)?
    private let advanced = NSButton()
    private let scrollView = NSScrollView()
    private let headingLabel = ThemePageStyle.sectionTitle("")
    var heading: String { L10n.t(editingID == nil ? .providerNew : .providerEditing) }
    var dialogSize: NSSize {
        let expanded = advanced.state == .on
        let custom = isViewLoaded ? !baseUrlField.isHidden : ModelProvider.index(for: currentDraft.baseUrl) == nil
        return NSSize(width: 612, height: expanded ? (custom ? 574 : 498) : (custom ? 446 : 366))
    }

    static func newDraft(_ library: ModelLibrary) -> ModelPageDraft {
        let preset = ModelProvider.catalog.first { library.match($0.endpoint) == nil }
        return ModelPageDraft(backend: "openai-compatible", baseUrl: preset?.endpoint ?? "",
                              model: preset?.suggestions.first ?? "", keySource: "direct")
    }

    func prepare(_ library: ModelLibrary, editing id: String?) {
        self.library = library
        editingID = id
        inDialog = true
    }

    private weak var context: AnyObject?
    private var probeRunner: ModelProbeRunnerProtocol
    private var isCoreRunningHandler: (() -> Bool)?
    private var saveHandler: (([String: Any]) throws -> Void)?

    // 表单状态
    public private(set) var savedDraft: ModelPageDraft
    public private(set) var currentDraft: ModelPageDraft
    public private(set) var hasPendingRestartBanner: Bool = false
    public private(set) var probeResult: ModelProbeResult = .idle

    // UI - Header
    private var library: ModelLibrary
    private let makeDefault = NSButton(checkboxWithTitle: L10n.t(.modelMakeDefault), target: nil, action: nil)
    private var automaticRequest: DispatchWorkItem?
    var directoryLoader: ((ModelPageDraft, String?, @escaping ([String]?) -> Void) -> Void)?
    private let topStatusTag = ThemeStatusTag(status: .normal, customText: ModelPageStrings.statusConfigured)
    private var showRequiredErrors = false
    private var pendingProbe: UUID?

    // UI - Banners
    private let bannerContainer = NSStackView()
    private var activeBanners: [NSView] = []

    // UI - Section 2: 连接 (Connection Card)
    private let connectionBox = NSBox()
    private let baseUrlField = ThemeFormField(label: ModelPageStrings.fieldBaseUrl, placeholder: ModelPageStrings.fieldBaseUrlPlaceholder, helper: ModelPageStrings.fieldBaseUrlHelper)
    private let provider = NSPopUpButton()
    private let modelChoice = NSComboBox()
    private lazy var modelField = ThemeFormField(label: ModelPageStrings.fieldModel,
        placeholder: ModelPageStrings.fieldModelPlaceholder, field: modelChoice)
    private let secret = NSSecureTextField()
    private lazy var secretField = ThemeFormField(label: ModelPageStrings.fieldKeySource,
        placeholder: L10n.t(.modelEnterKey), field: secret)
    private let refreshModels = NSButton()
    private let directoryHint = ThemePageStyle.caption("")
    private var listing: UUID?
    private var externalFile = ""
    private var customURL = ""
    private var customModel = ""
    private var isDirect: Bool { currentDraft.backend != "codex-exec" && currentDraft.keySource == "direct" }
    private var enteredKey: String { isDirect ? secret.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) : "" }
    private var hasManagedKey: Bool {
        isDirect && currentDraft.baseUrl == savedDraft.baseUrl && savedDraft.keySource == "direct" &&
            ModelKeyStore.local.owns(savedDraft.apiKeyFile) && ModelPageValidator.validKeyFile(savedDraft.apiKeyFile).ok
    }
    private var isModified: Bool {
        currentDraft != savedDraft || !enteredKey.isEmpty || makeDefault.state == .on
    }

    private let keySource = NSPopUpButton()
    private let keyInputField = ThemeFormField(label: ModelPageStrings.fieldKeySource, placeholder: "OPENAI_API_KEY", helper: ModelPageStrings.keySourceEnvHelper)
    private let keyStatusTag = ThemeStatusTag(status: .normal, customText: ModelPageStrings.keyStatusConfigured)

    // UI - Section 3: 参数设置 (Parameters Card)
    private let parametersBox = NSBox()
    private let timeoutField = ThemeFormField(label: ModelPageStrings.fieldTimeout, placeholder: "60", helper: ModelPageStrings.timeoutHelper)
    private let supportsImagesCheck = WorkspaceSwitch()
    private let imagesPerCallField = ThemeFormField(label: ModelPageStrings.fieldImagesPerCall, placeholder: "4", helper: ModelPageStrings.imagesPerCallHelper)
    private let jsonOutputCheck = WorkspaceSwitch()
    private let imageLimit = NSStackView()
    private let maxTokensValueLabel = NSTextField(labelWithString: ModelPageStrings.maxTokensReadOnly)

    // UI - Section 4: 操作栏
    private let testButton = BrainSecondaryButton(title: ModelPageStrings.buttonTest, target: nil, action: nil)
    private let saveButton = ThemePrimaryButton(title: ModelPageStrings.buttonSave)
    private let discardButton = BrainSecondaryButton(title: L10n.t(.cancel), target: nil, action: nil)

    // MARK: - Initializer

    public init(
        context: AnyObject? = nil,
        initialDraft: ModelPageDraft? = nil,
        probeRunner: ModelProbeRunnerProtocol = DefaultModelProbeRunner(),
        isCoreRunningHandler: (() -> Bool)? = nil,
        saveHandler: (([String: Any]) throws -> Void)? = nil
    ) {
        self.context = context
        self.probeRunner = probeRunner
        self.isCoreRunningHandler = isCoreRunningHandler
        self.saveHandler = saveHandler

        library = ModelLibrary((context as? StatusPanelController)?.currentRawConfig ?? [:])
        let draft: ModelPageDraft
        if let d = initialDraft {
            draft = d
        } else {
            draft = ModelPageDraft.fromConfig((context as? StatusPanelController)?.currentRawConfig ?? [:])
        }
        self.savedDraft = draft
        self.currentDraft = draft

        super.init(nibName: nil, bundle: nil)
    }

    public required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        self.view = NSView(frame: NSRect(origin: .zero, size: dialogSize))
    }

    public override func viewDidLoad() {
        super.viewDidLoad()
        setupUI()
        restoreProvider()
        syncDraftToUI()
        validateAndRefreshUI()
    }

    public override func viewWillAppear() {
        super.viewWillAppear()
        if let panel = context as? StatusPanelController {
            library = ModelLibrary(panel.currentRawConfig)
            validateAndRefreshUI()
            if !isModified { scheduleModels() }
        }
    }

    // MARK: - UI Setup

    private func setupUI() {
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.autohidesScrollers = true
        scrollView.hasVerticalScroller = true
        scrollView.drawsBackground = false

        ThemePageStyle.applyPageBackground(view)
        let docView = ModelPageFlippedView()
        docView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.documentView = docView
        view.addSubview(scrollView)
        headingLabel.stringValue = heading
        headingLabel.font = .systemFont(ofSize: 16, weight: .semibold)
        let header = NSStackView(views: [headingLabel, NSView(), topStatusTag])
        header.translatesAutoresizingMaskIntoConstraints = false
        actionRow.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(header)
        view.addSubview(actionRow)
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: view.topAnchor, constant: 22),
            header.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            header.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),
            scrollView.topAnchor.constraint(equalTo: header.bottomAnchor, constant: 12),
            scrollView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scrollView.bottomAnchor.constraint(equalTo: actionRow.topAnchor, constant: -10),
            actionRow.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            actionRow.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),
            actionRow.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -20)
        ])

        let rootStack = NSStackView()
        rootStack.orientation = .vertical
        rootStack.alignment = .leading
        rootStack.spacing = ThemePageStyle.cardSpacing
        rootStack.translatesAutoresizingMaskIntoConstraints = false
        docView.addSubview(rootStack)

        NSLayoutConstraint.activate([
            docView.topAnchor.constraint(equalTo: scrollView.contentView.topAnchor),
            docView.leadingAnchor.constraint(equalTo: scrollView.contentView.leadingAnchor),
            docView.trailingAnchor.constraint(equalTo: scrollView.contentView.trailingAnchor),
            docView.bottomAnchor.constraint(equalTo: rootStack.bottomAnchor, constant: 8),

            rootStack.topAnchor.constraint(equalTo: docView.topAnchor, constant: 8),
            rootStack.leadingAnchor.constraint(equalTo: docView.leadingAnchor, constant: 24),
            rootStack.trailingAnchor.constraint(equalTo: docView.trailingAnchor, constant: -24),
            rootStack.widthAnchor.constraint(equalTo: docView.widthAnchor, constant: -48)
        ])

        func append(_ item: NSView) {
            rootStack.addArrangedSubview(item)
            item.widthAnchor.constraint(equalTo: rootStack.widthAnchor).isActive = true
        }

        makeDefault.identifier = NSUserInterfaceItemIdentifier("model.default")
        makeDefault.font = .systemFont(ofSize: 12)
        makeDefault.target = self
        makeDefault.action = #selector(handleFieldChanged)
        bannerContainer.orientation = .vertical
        bannerContainer.alignment = .leading
        bannerContainer.spacing = 8
        append(bannerContainer)
        setupConnection()
        append(connectionBox)
        advanced.identifier = NSUserInterfaceItemIdentifier("model.advanced")
        advanced.setButtonType(.pushOnPushOff)
        advanced.isBordered = false
        advanced.font = .systemFont(ofSize: 12, weight: .medium)
        advanced.title = L10n.t(.providerMore)
        advanced.imagePosition = .imageLeading
        advanced.target = self
        advanced.action = #selector(toggleAdvanced)
        advanced.contentTintColor = Theme.Colors.textSecondary
        let options = NSStackView(views: [advanced, NSView(), makeDefault])
        options.heightAnchor.constraint(equalToConstant: 26).isActive = true
        append(options)
        setupParameters()
        append(parametersBox)
        toggleAdvanced()

        for (id, field) in [("url", baseUrlField), ("name", modelField), ("key", keyInputField), ("secret", secretField),
                            ("timeout", timeoutField), ("limit", imagesPerCallField)] {
            let text = field.input.textField
            text.identifier = NSUserInterfaceItemIdentifier("model." + id)
            text.setAccessibilityLabel(field.label.stringValue)
            text.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            text.target = self
            text.action = #selector(handleFieldChanged)
            for message in [field.errorLabel, field.helperLabel] {
                message.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
                message.widthAnchor.constraint(lessThanOrEqualTo: field.widthAnchor).isActive = true
            }
            field.input.layer?.cornerRadius = 8
            field.input.heightAnchor.constraint(greaterThanOrEqualToConstant: 36).isActive = true
            NotificationCenter.default.addObserver(self, selector: #selector(fieldDidChange(_:)),
                name: NSControl.textDidChangeNotification, object: text)
        }

        actionRow.orientation = .horizontal
        actionRow.alignment = .centerY
        actionRow.spacing = 8
        saveButton.identifier = NSUserInterfaceItemIdentifier("model.save")
        testButton.identifier = NSUserInterfaceItemIdentifier("model.test")
        testButton.target = self
        testButton.action = #selector(handleTestConnection)
        saveButton.target = self
        saveButton.action = #selector(handleSave)
        discardButton.target = self
        discardButton.identifier = NSUserInterfaceItemIdentifier("model.cancel")
        discardButton.action = #selector(cancelEditor)
        discardButton.keyEquivalent = "\u{1b}"
        saveButton.keyEquivalent = "\r"
        for item in [testButton, NSView(), discardButton, saveButton] as [NSView] {
            actionRow.addArrangedSubview(item)
        }
    }

    private func fitPanel() {
        guard let panel = view.window as? NSPanel, panel.sheetParent != nil else { return }
        panel.setContentSize(dialogSize)
    }

    @objc private func toggleAdvanced() {
        let expanded = advanced.state == .on
        advanced.image = NSImage(systemSymbolName: expanded ? "chevron.down" : "chevron.right", accessibilityDescription: nil)
        parametersBox.isHidden = !expanded
        fitPanel()
    }

    @objc private func cancelEditor() {
        resetFeedback()
        secret.stringValue = ""
        finish?()
    }

    public override func cancelOperation(_ sender: Any?) { cancelEditor() }

    private func setupConnection() {
        let fields = NSStackView()
        fields.orientation = .vertical
        fields.alignment = .leading
        fields.spacing = 14
        provider.identifier = NSUserInterfaceItemIdentifier("model.provider")
        provider.addItems(withTitles: ModelProvider.catalog.map { $0.name } + [L10n.t(.modelCustom)])
        for (i, preset) in ModelProvider.catalog.enumerated() {
            provider.item(at: i)?.image = ProviderLogo.image(preset.logo)
        }
        provider.isEnabled = editingID == nil
        if inDialog && editingID == nil {
            provider.autoenablesItems = false
            for (i, preset) in ModelProvider.catalog.enumerated() where library.match(preset.endpoint) != nil {
                provider.item(at: i)?.isEnabled = false
            }
        }
        provider.target = self
        provider.action = #selector(changeProvider)
        provider.setAccessibilityLabel(L10n.t(.modelProvider))
        provider.isBordered = false
        let providerBox = NSBox()
        ThemePageStyle.styleCard(providerBox)
        providerBox.setContent(provider, inset: 5)
        providerBox.heightAnchor.constraint(equalToConstant: 36).isActive = true
        let first = NSStackView(views: [ThemePageStyle.body(L10n.t(.modelProvider)), providerBox])
        first.orientation = .vertical
        first.alignment = .leading
        first.spacing = 6
        providerBox.widthAnchor.constraint(equalTo: first.widthAnchor).isActive = true

        modelChoice.completes = false
        modelChoice.numberOfVisibleItems = 9
        modelChoice.isEditable = true
        modelChoice.isBordered = false
        modelField.input.layer?.borderWidth = 0
        refreshModels.identifier = NSUserInterfaceItemIdentifier("model.refresh")
        refreshModels.image = NSImage(systemSymbolName: "arrow.clockwise", accessibilityDescription: L10n.t(.modelRefresh))
        refreshModels.isBordered = false
        refreshModels.toolTip = L10n.t(.modelRefresh)
        refreshModels.setAccessibilityLabel(L10n.t(.modelRefresh))
        refreshModels.contentTintColor = Theme.Colors.brand
        refreshModels.target = self
        refreshModels.action = #selector(fetchModels)
        let refreshSlot = NSView()
        refreshModels.translatesAutoresizingMaskIntoConstraints = false
        refreshSlot.addSubview(refreshModels)
        let endpoint = NSStackView(views: [first, modelField, refreshSlot])
        endpoint.spacing = 12
        endpoint.alignment = .top
        first.widthAnchor.constraint(equalTo: endpoint.widthAnchor, multiplier: 0.39).isActive = true
        refreshSlot.widthAnchor.constraint(equalToConstant: 24).isActive = true
        refreshSlot.heightAnchor.constraint(equalTo: modelField.heightAnchor).isActive = true
        refreshModels.centerXAnchor.constraint(equalTo: refreshSlot.centerXAnchor).isActive = true
        refreshModels.centerYAnchor.constraint(equalTo: modelField.input.centerYAnchor).isActive = true
        refreshModels.widthAnchor.constraint(equalToConstant: 24).isActive = true
        refreshModels.heightAnchor.constraint(equalToConstant: 36).isActive = true
        endpoint.setCustomSpacing(18, after: first)
        modelField.widthAnchor.constraint(equalTo: endpoint.widthAnchor, multiplier: 0.61, constant: -54).isActive = true
        baseUrlField.input.toolTip = ModelPageStrings.fieldBaseUrlHelper
        baseUrlField.input.textField.setAccessibilityHelp(ModelPageStrings.fieldBaseUrlHelper)

        keySource.identifier = NSUserInterfaceItemIdentifier("model.source")
        keySource.addItems(withTitles: [L10n.t(.modelDirect), ModelPageStrings.keySourceEnv, ModelPageStrings.keySourceFile])
        keySource.target = self
        keySource.action = #selector(handleKeySourceChanged(_:))
        keySource.setAccessibilityLabel(ModelPageStrings.fieldKeySource)
        keySource.isBordered = false
        keySource.font = .systemFont(ofSize: 12)
        keySource.setContentHuggingPriority(.required, for: .horizontal)
        keyStatusTag.toolTip = ModelPageStrings.keyNeverExposed
        let keyTitle = NSStackView(views: [ThemePageStyle.body(ModelPageStrings.fieldKeySource), keyStatusTag, NSView(), keySource])
        keyTitle.spacing = 8
        keyInputField.label.isHidden = true
        secretField.label.isHidden = true
        secret.cell?.sendsActionOnEndEditing = false
        directoryHint.isHidden = true
        for row in [endpoint, directoryHint, baseUrlField, keyTitle, keyInputField, secretField] as [NSView] {
            fields.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: fields.widthAnchor).isActive = true
        }
        fields.setCustomSpacing(6, after: keyTitle)
        ThemePageStyle.styleCard(connectionBox)
        connectionBox.setContent(fields, inset: 16)
    }

    private func setupParameters() {
        let list = NSStackView()
        list.orientation = .vertical
        list.alignment = .leading
        list.spacing = 10
        for field in [timeoutField, imagesPerCallField] {
            field.input.textField.alignment = .center
            field.label.isHidden = true
            field.widthAnchor.constraint(equalToConstant: 64).isActive = true
        }
        supportsImagesCheck.configure(label: ModelPageStrings.fieldSupportsImages, target: self,
                                      action: #selector(handleFieldChanged))
        supportsImagesCheck.identifier = NSUserInterfaceItemIdentifier("model.images")
        supportsImagesCheck.toolTip = ModelPageStrings.supportsImagesHelper
        jsonOutputCheck.configure(label: ModelPageStrings.fieldJsonOutput, target: self,
                                  action: #selector(handleFieldChanged))
        jsonOutputCheck.toolTip = ModelPageStrings.jsonOutputHelper

        imageLimit.orientation = .horizontal
        imageLimit.alignment = .centerY
        imageLimit.spacing = 6
        imageLimit.addArrangedSubview(ThemePageStyle.caption(ModelPageStrings.imagesPerCallHelper))
        imageLimit.addArrangedSubview(imagesPerCallField)
        maxTokensValueLabel.font = .systemFont(ofSize: 12)
        maxTokensValueLabel.textColor = Theme.Colors.textSecondary
        func option(_ name: String, _ controls: NSView...) -> NSStackView {
            let title = ThemePageStyle.body(name)
            title.lineBreakMode = .byTruncatingTail
            title.toolTip = name
            title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            let stack = NSStackView(views: [title, NSView()] + controls)
            stack.alignment = .centerY
            stack.spacing = 6
            return stack
        }
        let timeout = option(ModelPageStrings.fieldTimeout, ThemePageStyle.caption(ModelPageStrings.timeoutHelper), timeoutField)
        let images = option(ModelPageStrings.fieldSupportsImages, imageLimit, supportsImagesCheck)
        let output = option(ModelPageStrings.fieldJsonOutput, jsonOutputCheck)
        let limit = option(ModelPageStrings.fieldMaxTokens, maxTokensValueLabel)
        for pair in [[timeout, images], [limit, output]] {
            let row = NSStackView(views: pair)
            row.spacing = 24
            row.distribution = .fillEqually
            list.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
        }
        ThemePageStyle.styleCard(parametersBox)
        parametersBox.setContent(list, inset: 14)
    }

    // MARK: - State & UI Sync

    private func syncDraftToUI() {
        let isCodex = currentDraft.backend == "codex-exec"

        // 选 codex-exec 时隐藏三个字段与连接卡片
        connectionBox.isHidden = isCodex

        baseUrlField.input.stringValue = currentDraft.baseUrl
        modelField.input.stringValue = currentDraft.model

        let isEnv = currentDraft.keySource == "env"
        let direct = currentDraft.keySource == "direct"
        keySource.selectItem(at: direct ? 0 : (isEnv ? 1 : 2))
        secretField.isHidden = !direct
        keyInputField.isHidden = direct
        keyInputField.input.textField.setAccessibilityLabel(isEnv ? ModelPageStrings.keySourceEnv : ModelPageStrings.keySourceFile)
        keyInputField.input.placeholderString = isEnv ? "OPENAI_API_KEY" : "/Users/…/.wechat-mcp/model.key"
        keyInputField.input.stringValue = direct ? "" : (isEnv ? currentDraft.apiKeyEnv : currentDraft.apiKeyFile)

        timeoutField.input.stringValue = currentDraft.timeoutSeconds
        supportsImagesCheck.state = currentDraft.supportsImages ? .on : .off
        imagesPerCallField.input.stringValue = currentDraft.imagesPerModelCall
        jsonOutputCheck.state = currentDraft.jsonOutput ? .on : .off
    }

    private func syncUIToDraft() {

        currentDraft.baseUrl = baseUrlField.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        currentDraft.model = modelField.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)

        // Always write back to the source that supplied the text, before changing the selection.
        if currentDraft.keySource == "env" {
            currentDraft.apiKeyEnv = keyInputField.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        } else if currentDraft.keySource == "file" {
            currentDraft.apiKeyFile = keyInputField.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            externalFile = currentDraft.apiKeyFile
        } else {
            currentDraft.apiKeyFile = currentDraft.baseUrl == savedDraft.baseUrl && savedDraft.keySource == "direct"
                ? savedDraft.apiKeyFile : ""
        }

        currentDraft.timeoutSeconds = timeoutField.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        currentDraft.supportsImages = supportsImagesCheck.state == .on
        currentDraft.imagesPerModelCall = imagesPerCallField.input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        currentDraft.jsonOutput = jsonOutputCheck.state == .on
    }

    private func validationErrors() -> [String: String] {
        var errors = ModelPageValidator.validate(draft: currentDraft)
        if inDialog, let match = library.match(currentDraft.baseUrl), match.id != editingID {
            errors["base_url"] = L10n.t(.providerDuplicate)
        }
        if isDirect {
            errors.removeValue(forKey: "api_key_file")
            let input = enteredKey
            if input.isEmpty && !hasManagedKey {
                errors["direct"] = L10n.t(.modelEnterKey)
            } else if !input.isEmpty && !ModelKeyStore.valid(input) {
                errors["direct"] = L10n.t(.modelInvalidKey)
            }
        }
        return errors
    }

    public func validateAndRefreshUI() {
        syncUIToDraft()

        let errors = validationErrors()
        let isKeyOk = isDirect ? errors["direct"] == nil :
            (currentDraft.keySource == "file" ? errors["api_key_file"] == nil : ModelPageValidator.isKeyConfigured(draft: currentDraft))
        let isUnconfigured = !isKeyOk || errors["base_url"] != nil || errors["model"] != nil
        let isCodex = currentDraft.backend == "codex-exec"
        let primary = library.isPrimary(currentDraft) || (editingID != nil && library.isPrimary(savedDraft))
        makeDefault.isHidden = primary
        if primary { makeDefault.state = .off }
        let isDirty = isModified

        func validate(_ field: ThemeFormField, _ name: String, hint: String = "") {
            if let error = errors[name], showRequiredErrors || !field.input.stringValue.isEmpty {
                field.setError(error)
            } else {
                field.setNormal(helper: hint)
            }
        }
        let isEnv = currentDraft.keySource == "env"
        validate(baseUrlField, "base_url")
        validate(modelField, "model")
        modelField.input.layer?.borderWidth = modelField.input.state == .error ? 1 : 0
        secretField.input.placeholderString = hasManagedKey ? L10n.t(.modelReplaceKey) : L10n.t(.modelEnterKey)
        validate(secretField, "direct")
        validate(keyInputField, isEnv ? "api_key_env" : "api_key_file",
                 hint: isEnv ? ModelPageStrings.keySourceEnvHelper : ModelPageStrings.keySourceFileHelper)
        validate(timeoutField, "timeout_seconds")
        validate(imagesPerCallField, "images_per_model_call")
        imageLimit.isHidden = !currentDraft.supportsImages

        keyStatusTag.status = isKeyOk ? .normal : .warning
        let missingEnv = isEnv && !isKeyOk && errors["api_key_env"] == nil
        keyStatusTag.customText = missingEnv ? ModelPageStrings.keyStatusEnvNotFound :
            (isKeyOk ? ModelPageStrings.keyStatusConfigured : ModelPageStrings.keyStatusUnconfigured)
        topStatusTag.status = isUnconfigured ? .warning : .normal
        topStatusTag.customText = isUnconfigured ? ModelPageStrings.statusUnconfigured :
            (isDirty ? L10n.t(.modelUnsaved) : ModelPageStrings.statusConfigured)
        topStatusTag.toolTip = isUnconfigured ? ModelPageStrings.bannerUnset : nil
        keyStatusTag.isHidden = isKeyOk || isDirect
        topStatusTag.isHidden = (!isCodex && !isDirect && !isKeyOk) || (inDialog && editingID == nil && !isDirty)
        refreshModels.isEnabled = errors["base_url"] == nil && isKeyOk && listing == nil && pendingProbe == nil
        updateBanners()

        discardButton.isEnabled = true
        saveButton.isEnabled = !isCodex || primary || makeDefault.state == .on
        testButton.isEnabled = errors.isEmpty && pendingProbe == nil && listing == nil
        testButton.title = pendingProbe == nil ? ModelPageStrings.buttonTest : L10n.t(.modelTesting)
    }

    private func updateBanners() {
        for view in activeBanners {
            view.removeFromSuperview()
        }
        activeBanners.removeAll()

        // 1. 重启后生效横幅 (pending restart)
        if hasPendingRestartBanner {
            let banner = ThemeStatusBanner(
                status: .warning,
                title: L10n.t(.modelPendingTitle),
                message: ModelPageStrings.bannerPendingRestart,
                actionTitle: ModelPageStrings.buttonRestartCore,
                actionTarget: self,
                actionSelector: #selector(handleRestartCore)
            )
            bannerContainer.addArrangedSubview(banner)
            banner.widthAnchor.constraint(equalTo: bannerContainer.widthAnchor).isActive = true
            activeBanners.append(banner)
        }

        let local = currentDraft.backend == "codex-exec"
        switch probeResult {
        case .idle:
            break
        case .success:
            let banner = ThemeStatusBanner(
                status: .normal,
                title: local ? L10n.t(.modelLocalReady) : ModelPageStrings.testPassedTitle,
                message: ModelPageStrings.testPassedNote
            )
            bannerContainer.addArrangedSubview(banner)
            banner.widthAnchor.constraint(equalTo: bannerContainer.widthAnchor).isActive = true
            activeBanners.append(banner)
        case .failure:
            let banner = ThemeStatusBanner(
                status: .error,
                title: local ? L10n.t(.modelLocalCheck) : ModelPageStrings.testFailedTitle,
                message: local ? L10n.t(.modelCodexMissing) : ModelPageStrings.testFailedNote
            )
            bannerContainer.addArrangedSubview(banner)
            banner.widthAnchor.constraint(equalTo: bannerContainer.widthAnchor).isActive = true
            activeBanners.append(banner)
        }
        bannerContainer.isHidden = activeBanners.isEmpty
    }

    // MARK: - Action Handlers

    private func resetFeedback() {
        automaticRequest?.cancel()
        automaticRequest = nil
        pendingProbe = nil
        listing = nil
        directoryHint.isHidden = true
        probeResult = .idle
        saveButton.title = ModelPageStrings.buttonSave
    }

    private func restoreProvider() {
        secret.stringValue = ""
        externalFile = currentDraft.keySource == "file" ? currentDraft.apiKeyFile : ""
        customURL = ""
        customModel = ""
        if let index = ModelProvider.index(for: currentDraft.baseUrl) {
            provider.selectItem(at: index)
        } else if currentDraft.baseUrl.isEmpty && currentDraft.backend == "codex-exec" {
            provider.selectItem(at: 0)
        } else {
            provider.selectItem(at: ModelProvider.catalog.count)
            customURL = currentDraft.baseUrl
            customModel = currentDraft.model
        }
        applySuggestions()
    }

    private func applySuggestions() {
        let index = provider.indexOfSelectedItem
        let custom = !ModelProvider.catalog.indices.contains(index)
        baseUrlField.isHidden = !custom
        provider.toolTip = custom ? ModelPageStrings.fieldBaseUrlHelper : ModelProvider.catalog[index].endpoint
        modelChoice.removeAllItems()
        if !custom { modelChoice.addItems(withObjectValues: ModelProvider.catalog[index].suggestions) }
    }

    @objc private func changeProvider() {
        let index = provider.indexOfSelectedItem
        if !baseUrlField.isHidden {
            customURL = baseUrlField.input.stringValue
            customModel = modelField.input.stringValue
        }
        syncUIToDraft()
        let destination = ModelProvider.catalog.indices.contains(index) ? ModelProvider.catalog[index] : nil
        if baseUrlField.isHidden && ModelProvider.index(for: currentDraft.baseUrl) == index { return }
        if !baseUrlField.isHidden && destination == nil { return }
        let address = destination?.endpoint ?? customURL
        if !inDialog, let saved = library.match(address) {
            showProfile(saved.draft)
            return
        }
        makeDefault.state = .off
        resetFeedback()
        showRequiredErrors = false
        secret.stringValue = ""
        externalFile = ""
        if address == savedDraft.baseUrl && savedDraft.backend == "openai-compatible" {
            currentDraft = savedDraft
            if savedDraft.keySource == "file" { externalFile = savedDraft.apiKeyFile }
        } else {
            currentDraft = ModelPageDraft(backend: "openai-compatible", model: destination?.suggestions.first ?? customModel,
                                          keySource: "direct")
        }
        currentDraft.baseUrl = address
        applySuggestions()
        syncDraftToUI()
        validateAndRefreshUI()
        fitPanel()
    }

    func loadLibrary(_ raw: [String: Any]) {
        library = ModelLibrary(raw)
        showProfile(library.primary)
    }

    private func showProfile(_ draft: ModelPageDraft) {
        resetFeedback()
        showRequiredErrors = false
        makeDefault.state = .off
        savedDraft = draft
        currentDraft = draft
        restoreProvider()
        syncDraftToUI()
        validateAndRefreshUI()
        scheduleModels()
    }

    private func scheduleModels() {
        automaticRequest?.cancel()
        guard directoryLoader != nil || probeRunner is DefaultModelProbeRunner, currentDraft.backend == "openai-compatible",
              refreshModels.isEnabled else { return }
        let work = DispatchWorkItem { [weak self] in self?.fetchModels() }
        automaticRequest = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.65, execute: work)
    }

    @objc private func fetchModels() {
        automaticRequest?.cancel()
        automaticRequest = nil
        syncUIToDraft()
        guard refreshModels.isEnabled && currentDraft.backend == "openai-compatible" else { return }
        let request = UUID()
        listing = request
        validateAndRefreshUI()
        directoryHint.stringValue = L10n.t(.modelFetching)
        directoryHint.isHidden = false
        let loader = directoryLoader ?? ModelDirectory.fetch
        loader(currentDraft, enteredKey) { [weak self] names in
            guard let self = self, self.listing == request else { return }
            self.listing = nil
            if let names = names, !names.isEmpty {
                let selected = self.currentDraft.model
                self.modelChoice.removeAllItems()
                self.modelChoice.addItems(withObjectValues: names)
                let suggested = ModelProvider.index(for: self.currentDraft.baseUrl).flatMap { ModelProvider.catalog[$0].suggestions.first }
                let newPreset = self.library.match(self.currentDraft.baseUrl) == nil && suggested == selected
                self.modelChoice.stringValue = selected.isEmpty || (newPreset && !names.contains(selected)) ? names[0] : selected
                self.directoryHint.stringValue = L10n.t(.modelCount, String(names.count))
            } else {
                self.directoryHint.stringValue = L10n.t(.modelManual)
            }
            self.validateAndRefreshUI()
        }
    }

    @objc private func handleKeySourceChanged(_ sender: NSPopUpButton) {
        resetFeedback()
        showRequiredErrors = false
        syncUIToDraft()
        let source = ["direct", "env", "file"][sender.indexOfSelectedItem]
        if source != "direct" { secret.stringValue = "" }
        currentDraft.keySource = source
        currentDraft.apiKeyFile = source == "direct" ? "" : externalFile

        syncDraftToUI()
        validateAndRefreshUI()
    }

    @objc private func fieldDidChange(_ note: Notification) {
        if let text = note.object as? NSTextField, text === baseUrlField.input.textField,
           currentDraft.baseUrl != text.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) {
            secret.stringValue = ""
            externalFile = ""
            keyInputField.input.stringValue = ""
            currentDraft.apiKeyFile = ""
            currentDraft.apiKeyEnv = ""
            modelChoice.removeAllItems()
            makeDefault.state = .off
        }
        handleFieldChanged()
        if let field = note.object as? NSTextField, field === secret, !enteredKey.isEmpty {
            scheduleModels()
        }
    }

    @objc private func handleFieldChanged() {
        resetFeedback()
        validateAndRefreshUI()
    }

    @objc public func handleDiscard() {
        resetFeedback()
        showRequiredErrors = false
        currentDraft = savedDraft
        makeDefault.state = .off
        restoreProvider()
        syncDraftToUI()
        validateAndRefreshUI()
    }

    @objc public func handleTestConnection() {
        syncUIToDraft()
        let errors = validationErrors()
        guard errors.isEmpty else {
            if errors["timeout_seconds"] != nil || errors["images_per_model_call"] != nil {
                advanced.state = .on
                toggleAdvanced()
            }
            showRequiredErrors = true
            validateAndRefreshUI()
            return
        }

        guard pendingProbe == nil else { return }
        let request = UUID()
        pendingProbe = request
        probeResult = .idle
        validateAndRefreshUI()
        let finish: (ModelProbeResult) -> Void = { [weak self] result in
            guard let self = self, self.pendingProbe == request else { return }
            self.pendingProbe = nil
            self.probeResult = result
            self.validateAndRefreshUI()
        }
        if isDirect, probeRunner is DefaultModelProbeRunner {
            let model = currentDraft.model
            ModelDirectory.fetch(currentDraft, directKey: enteredKey) { ids in
                finish(ids?.contains(model) == true ? .success : .failure(reason: ModelPageStrings.testFailedNote))
            }
        } else {
            probeRunner.probe(config: currentDraft, completion: finish)
        }
    }

    @objc public func handleSave() {
        syncUIToDraft()
        if editingID != nil && !isModified {
            cancelEditor()
            return
        }
        let errors = validationErrors()
        guard errors.isEmpty else {
            if errors["timeout_seconds"] != nil || errors["images_per_model_call"] != nil {
                advanced.state = .on
                toggleAdvanced()
            }
            showRequiredErrors = true
            validateAndRefreshUI()
            return
        }

        let isRunning: Bool
        if let handler = isCoreRunningHandler {
            isRunning = handler()
        } else {
            isRunning = (context as? StatusPanelController)?.isBotRunning ?? false
        }

        let isDirty = isModified
        let changedNames = changedFieldDescriptions()

        // Bot 运行中修改任何模型字段并保存，都要弹二次确认（勾选才能确认），提示「重启后生效」
        if isRunning && isDirty {
            let namesStr = changedNames.joined(separator: "、")
            let body = String(format: ModelPageStrings.dialogConfirmBody, namesStr)
            let confirmed = ThemeConfirmDialog.show(
                title: ModelPageStrings.dialogConfirmTitle,
                message: body,
                checkboxText: ModelPageStrings.dialogConfirmCheckbox,
                confirmTitle: ModelPageStrings.dialogConfirmButton,
                cancelTitle: ModelPageStrings.dialogCancelButton
            )
            guard confirmed else {
                return
            }
        }

        do {
            try performSave()
            secret.stringValue = ""
            savedDraft = currentDraft
            makeDefault.state = .off
            hasPendingRestartBanner = saveHandler != nil && isRunning && (isDirty || hasPendingRestartBanner)
            resetFeedback()
            validateAndRefreshUI()
            saveButton.title = L10n.t(.uiSettings045)
            finish?()
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = L10n.t(.saveFailed, L10n.t(.navModel))
            alert.informativeText = L10n.t(.saveRejected)
            alert.runModal()
        }
    }

    func performSave() throws {
        var draft = currentDraft
        var staged: URL?
        guard validationErrors().isEmpty else { throw ModelKeyStore.Failure.invalid }
        if isDirect && !enteredKey.isEmpty {
            let url = try ModelKeyStore.local.create(enteredKey)
            staged = url
            draft.apiKeyFile = url.path
        }
        do {
            let form = draft.toModelConfigForm()
            if let handler = saveHandler {
                try handler(form)
            } else if let panel = context as? StatusPanelController {
                let original = panel.currentRawConfig
                let current = ModelLibrary(original)
                if inDialog, let match = current.match(draft.baseUrl), match.id != editingID {
                    throw ModelLibrary.ChangeError.duplicate
                }
                let updated = try current.saving(form, in: original, makeDefault: makeDefault.state == .on, editing: editingID)
                try panel.persistConfig(updated)
                library = ModelLibrary(updated)
            } else {
                throw ConfigFormError.writeFailed(L10n.t(.configUnavailable))
            }
            currentDraft = draft
        } catch {
            // Reload can fail after the config was atomically committed.
            if let url = staged, (context as? StatusPanelController)?.mayReferenceModelKey(url.path) != true {
                try? FileManager.default.removeItem(at: url)
            }
            throw error
        }
    }

    @objc private func handleRestartCore() {
        let alert = NSAlert()
        alert.messageText = L10n.t(.confirmRestartBotTitle)
        alert.informativeText = L10n.t(.confirmRestartBotBody)
        alert.addButton(withTitle: L10n.t(.confirmRestart))
        alert.addButton(withTitle: L10n.t(.cancel))
        if alert.runModal() == .alertFirstButtonReturn {
            (context as? StatusPanelController)?.restartBot()
        }
    }

    private func changedFieldDescriptions() -> [String] {
        var names: [String] = []
        if makeDefault.state == .on { names.append(L10n.t(.modelMakeDefault)) }
        if currentDraft.backend != savedDraft.backend { names.append(ModelPageStrings.sectionBackend) }
        if currentDraft.baseUrl != savedDraft.baseUrl { names.append(ModelPageStrings.fieldBaseUrl) }
        if currentDraft.model != savedDraft.model { names.append(ModelPageStrings.fieldModel) }
        if !enteredKey.isEmpty || currentDraft.keySource != savedDraft.keySource ||
           currentDraft.apiKeyEnv != savedDraft.apiKeyEnv ||
           currentDraft.apiKeyFile != savedDraft.apiKeyFile {
            names.append(ModelPageStrings.fieldKeySource)
        }
        if currentDraft.timeoutSeconds != savedDraft.timeoutSeconds { names.append(ModelPageStrings.fieldTimeout) }
        if currentDraft.supportsImages != savedDraft.supportsImages { names.append(ModelPageStrings.fieldSupportsImages) }
        if currentDraft.imagesPerModelCall != savedDraft.imagesPerModelCall { names.append(ModelPageStrings.fieldImagesPerCall) }
        if currentDraft.jsonOutput != savedDraft.jsonOutput { names.append(ModelPageStrings.fieldJsonOutput) }
        return names
    }

    // MARK: - Inspection Helpers (For Selftests and Automated Contract Tests)

    public var isConnectionCardHidden: Bool {
        return connectionBox.isHidden
    }

    public var isTopStatusConfigured: Bool {
        return topStatusTag.status == .normal
    }

    public var isTopStatusUnconfigured: Bool {
        return topStatusTag.status == .warning
    }

    public var isKeyStatusConfigured: Bool {
        return keyStatusTag.status == .normal
    }

    public var isKeyStatusUnconfigured: Bool {
        return keyStatusTag.status == .warning
    }

    public var renderedBannerCount: Int {
        return activeBanners.count
    }
}
