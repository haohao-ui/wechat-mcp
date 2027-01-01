import Foundation
import Darwin

// Only endpoints accepting the runtime's OpenAI chat-completions contract.
struct ModelProvider {
    let name: String
    let logo: String
    let endpoint: String
    let suggestions: [String]

    init(_ name: String, _ logo: String, _ endpoint: String, _ models: String...) {
        self.name = name
        self.logo = logo
        self.endpoint = endpoint
        suggestions = models
    }

    static let catalog: [ModelProvider] = [
        .init("DeepSeek", "deepseek", "https://api.deepseek.com", "deepseek-v4-flash", "deepseek-v4-pro"),
        .init("通义千问 · Qwen", "qwen", "https://dashscope.aliyuncs.com/compatible-mode/v1", "qwen-plus", "qwen-flash", "qwen-max"),
        .init("豆包 · 火山方舟", "doubao", "https://ark.cn-beijing.volces.com/api/v3", "doubao-seed-2-0-lite-260428", "doubao-seed-2-0-mini-260428"),
        .init("Kimi · 月之暗面", "kimi", "https://api.moonshot.cn/v1", "kimi-k2.5", "moonshot-v1-32k"),
        .init("智谱 · GLM", "zhipu", "https://open.bigmodel.cn/api/paas/v4", "glm-4.7-flash", "glm-5.2", "glm-4.7"),
        .init("MiniMax", "minimax", "https://api.minimaxi.com/v1", "MiniMax-M4", "MiniMax-M3.1-Flash"),
        .init("硅基流动 · SiliconFlow", "siliconcloud", "https://api.siliconflow.cn/v1", "deepseek-ai/DeepSeek-V4-Flash", "deepseek-ai/DeepSeek-V3.2"),
        .init("腾讯混元", "hunyuan", "https://api.hunyuan.cloud.tencent.com/v1", "hunyuan-turbos-latest", "hunyuan-t1"),
        .init("百度千帆", "baiducloud", "https://qianfan.baidubce.com/v2", "ernie-4.5-turbo-128k", "ernie-4.5-vl-28b-a3b"),
        .init("OpenAI", "openai", "https://api.openai.com/v1", "gpt-4.1-mini", "gpt-4.1", "gpt-4o-mini"),
        .init("Anthropic · Claude", "claude", "https://api.anthropic.com/v1", "claude-haiku-4-5", "claude-sonnet-4-6"),
        .init("Google · Gemini", "gemini", "https://generativelanguage.googleapis.com/v1beta/openai", "gemini-3.5-flash", "gemini-3.1-flash-lite"),
        .init("xAI · Grok", "grok", "https://api.x.ai/v1", "grok-4.3", "grok-4.6"),
        .init("OpenRouter", "openrouter", "https://openrouter.ai/api/v1", "openai/gpt-4.1-mini", "deepseek/deepseek-v4-flash"),
        .init("Groq", "groq", "https://api.groq.com/openai/v1", "llama-3.3-70b-versatile", "openai/gpt-oss-120b"),
        .init("Mistral", "mistral", "https://api.mistral.ai/v1", "mistral-small-latest", "mistral-large-latest"),
        .init("Kimi · Global", "kimi", "https://api.moonshot.ai/v1", "kimi-k2.5", "moonshot-v1-32k"),
        .init("MiniMax · Global", "minimax", "https://api.minimax.io/v1", "MiniMax-M4", "MiniMax-M3.1-Flash"),
        .init("Qwen · Global", "qwen", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", "qwen-plus", "qwen-flash")
    ]

    static func index(for address: String) -> Int? {
        let trimmed = address.hasSuffix("/") ? String(address.dropLast()) : address
        return catalog.firstIndex { $0.endpoint == trimmed }
    }
}

// Immutable files keep existing config backups usable. A new secret never overwrites
// the active one, or any user-managed file selected through advanced settings.
struct ModelKeyStore {
    let directory: URL
    static var local: ModelKeyStore {
        ModelKeyStore(directory: FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Wbot/ModelKeys", isDirectory: true))
    }

    enum Failure: Error { case invalid, storage }

    func owns(_ path: String) -> Bool {
        let url = URL(fileURLWithPath: path)
        return url.deletingLastPathComponent().path == directory.path && url.pathExtension == "key"
            && UUID(uuidString: url.deletingPathExtension().lastPathComponent) != nil
    }

    static func valid(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.count <= 4096 && value.utf8.allSatisfy { (33...126).contains($0) }
    }

    func create(_ value: String) throws -> URL {
        guard Self.valid(value) else { throw Failure.invalid }
        let fm = FileManager.default
        try fm.createDirectory(at: directory, withIntermediateDirectories: true,
                               attributes: [.posixPermissions: 0o700])
        let parent = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard parent >= 0 else { throw Failure.storage }
        defer { close(parent) }
        var info = stat()
        guard fstat(parent, &info) == 0, info.st_uid == getuid(), info.st_mode & 0o777 == 0o700 else {
            throw Failure.storage
        }
        let name = UUID().uuidString + ".key"
        let fd = openat(parent, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard fd >= 0 else { throw Failure.storage }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        do {
            try handle.write(contentsOf: Data(value.utf8))
            try handle.synchronize()
            try handle.close()
            return directory.appendingPathComponent(name)
        } catch {
            unlinkat(parent, name, 0)
            throw Failure.storage
        }
    }
}

private final class ModelRedirectPolicy: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

enum ModelDirectory {
    static func validName(_ value: String) -> Bool {
        !value.isEmpty && value.utf8.count <= 256 &&
            value == value.trimmingCharacters(in: .whitespacesAndNewlines) &&
            !value.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
    }

    static func names(_ data: Data) -> [String]? {
        guard data.count <= 4_194_304,
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let items = root["data"] as? [[String: Any]] else { return nil }
        var seen = Set<String>()
        return items.compactMap { item in
            guard let id = item["id"] as? String, validName(id),
                  seen.insert(id).inserted else { return nil }
            return id
        }
    }

    // No cookies, redirects, shared cache or provider error bodies.
    static func fetch(_ draft: ModelPageDraft, directKey: String?, completion: @escaping ([String]?) -> Void) {
        guard ModelPageValidator.validModelURL(draft.baseUrl).ok,
              let endpoint = URL(string: draft.baseUrl)?.appendingPathComponent("models") else {
            completion(nil)
            return
        }
        let token: String?
        if draft.keySource == "env" {
            token = ProcessInfo.processInfo.environment[draft.apiKeyEnv]
        } else if draft.keySource == "direct", let directKey = directKey, !directKey.isEmpty {
            token = directKey
        } else {
            token = ModelPageValidator.readKeyFile(draft.apiKeyFile)
        }
        guard let key = token?.trimmingCharacters(in: .whitespacesAndNewlines), ModelKeyStore.valid(key) else {
            completion(nil)
            return
        }
        var request = URLRequest(url: endpoint)
        request.setValue("Bearer \(key)", forHTTPHeaderField: "Authorization")
        request.timeoutInterval = Double(Int(draft.timeoutSeconds) ?? 60)
        let config = URLSessionConfiguration.ephemeral
        config.httpShouldSetCookies = false
        config.urlCache = nil
        let session = URLSession(configuration: config, delegate: ModelRedirectPolicy(), delegateQueue: nil)
        session.dataTask(with: request) { data, response, _ in
            defer { session.finishTasksAndInvalidate() }
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            let ids = (200...299).contains(status) ? data.flatMap(names)?.filter { !$0.contains(key) } : nil
            DispatchQueue.main.async { completion(ids) }
        }.resume()
    }
}

// Provider IDs survive credential rotation. Never derive an agent's destination from
// a display name, an editable URL, or a position in the preset list.
struct ModelLibrary {
    typealias Raw = [String: Any]
    static let follow = "config.model_config"
    static let local = "codex-exec"
    let primary: ModelPageDraft
    private var records: [String: Raw]

    init(_ raw: Raw) {
        primary = ModelPageDraft.fromConfig(raw)
        records = raw["model_providers"] as? [String: Raw] ?? [:]
        if raw["model_providers"] == nil, primary.backend == "openai-compatible",
           let config = raw["model_config"] as? Raw {
            records["legacy"] = ["model_config": config, "images_per_model_call": Int(primary.imagesPerModelCall) ?? 4]
        }
    }

    struct Profile {
        let id: String
        let draft: ModelPageDraft
        var title: String { ModelLibrary.name(draft) }
        var suggestions: [String] {
            let list = ModelProvider.index(for: draft.baseUrl).map { ModelProvider.catalog[$0].suggestions } ?? []
            return [draft.model] + list.filter { $0 != draft.model }
        }
    }

    static func name(_ draft: ModelPageDraft) -> String {
        if draft.backend == local { return ModelPageStrings.backendCodexLabel }
        if let i = ModelProvider.index(for: draft.baseUrl) { return ModelProvider.catalog[i].name }
        return draft.baseUrl.replacingOccurrences(of: "https://", with: "").replacingOccurrences(of: "http://", with: "")
    }

    var profiles: [Profile] {
        records.map { Profile(id: $0.key, draft: .fromConfig($0.value)) }
            .sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
    }

    func match(_ url: String) -> Profile? {
        let index = ModelProvider.index(for: url)
        return profiles.first { $0.draft.baseUrl == url || (index != nil && ModelProvider.index(for: $0.draft.baseUrl) == index) }
    }

    func isPrimary(_ draft: ModelPageDraft) -> Bool {
        primary.backend == draft.backend && (draft.backend == Self.local || primary.baseUrl == draft.baseUrl)
    }

    enum ChangeError: Error { case missing, duplicate, primary }

    func settingDefault(_ id: String, in original: Raw) throws -> Raw {
        var result = original
        if id == Self.local {
            result["model_config"] = ["backend": Self.local]
            result["images_per_model_call"] = 4
        } else {
            guard let profile = records[id], let config = profile["model_config"] else { throw ChangeError.missing }
            result["model_config"] = config
            result["images_per_model_call"] = profile["images_per_model_call"] ?? 4
        }
        // Promote a single-provider installation before changing its default.
        result["model_providers"] = records
        return result
    }

    func removing(_ id: String, in original: Raw) throws -> Raw {
        guard let entry = records[id] else { throw ChangeError.missing }
        guard !isPrimary(.fromConfig(entry)) else { throw ChangeError.primary }
        var result = original
        var remaining = records
        remaining.removeValue(forKey: id)
        result["model_providers"] = remaining
        return result
    }

    func saving(_ form: Raw, in original: Raw, makeDefault: Bool, editing id: String? = nil) throws -> Raw {
        let built = try ConfigFormLogic.buildUpdatedConfig(original: original, formInputs: ["model_config_form": form])
        let draft = ModelPageDraft.fromConfig(built)
        if let id = id, records[id] == nil { throw ChangeError.missing }
        let wasPrimary = id.flatMap { records[$0] }.map { isPrimary(.fromConfig($0)) } ?? false
        var result = makeDefault || wasPrimary || isPrimary(draft) ? built : original
        var all = records
        if draft.backend != Self.local {
            let existing = match(draft.baseUrl)?.id
            if let id = id, let existing = existing, id != existing { throw ChangeError.duplicate }
            let id = id ?? existing ?? UUID().uuidString.lowercased()
            guard let config = built["model_config"] as? Raw else { throw ModelKeyStore.Failure.invalid }
            all[id] = ["model_config": config, "images_per_model_call": Int(draft.imagesPerModelCall) ?? 4]
        }
        if !all.isEmpty { result["model_providers"] = all }
        return result
    }

    static func parse(_ ref: String) -> (String, String)? {
        let parts = ref.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count == 3, parts[0] == "provider" else { return nil }
        return (String(parts[1]), String(parts[2]))
    }
}
