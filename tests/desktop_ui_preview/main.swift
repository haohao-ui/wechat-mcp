// Offscreen layout evidence. Never loads StatusPanel.view or starts the host services.
import AppKit
import Foundation

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let output = URL(fileURLWithPath: CommandLine.arguments[1])
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
let stub = ProcessInfo.processInfo.environment["WECHAT_MCP_BIN"] ?? ""
guard stub.hasPrefix(output.path), FileManager.default.isExecutableFile(atPath: stub) else {
    fatalError("Preview requires an isolated stub inside the evidence directory")
}
func descendants(_ view: NSView) -> [NSView] {
    [view] + view.subviews.flatMap(descendants)
}

func clickControl(_ view: NSView, id: String, tag: Int? = nil) {
    guard let owner = descendants(view).first(where: { $0.identifier?.rawValue == id }),
          let button = descendants(owner).compactMap({ $0 as? NSButton }).first(where: { tag == nil || $0.tag == tag }) else {
        fatalError("Missing control \(id)")
    }
    button.performClick(nil)
    view.layoutSubtreeIfNeeded()
    if let tabs = owner as? WorkspaceTabBar { precondition(tabs.selectedIndex == tag) }
}

func checkMcpControls(_ view: NSView, tools: Bool) {
    let controls = descendants(view)
    if !tools {
        guard let popup = controls.compactMap({ $0 as? NSPopUpButton }).first else {
            fatalError("Timeout policy missing")
        }
        for key in ["skip", "handoff", "builtin"] {
            let index = popup.indexOfItem(withRepresentedObject: key)
            precondition(index >= 0 && popup.item(at: index)?.title != key, "Missing localized timeout policy")
        }
        precondition(popup.isEnabled && !popup.isHiddenOrHasHiddenAncestor)
        return
    }
    for id in ["mcp.example", "mcp.technical"] {
        guard let button = controls.compactMap({ $0 as? NSButton }).first(where: { $0.identifier?.rawValue == id }) else {
            fatalError("Disclosure missing: \(id)")
        }
        precondition(button.state == .off)
        button.performClick(nil)
        view.layoutSubtreeIfNeeded()
        guard let panel = descendants(view).first(where: { $0 !== button && $0.identifier?.rawValue == id }) else {
            fatalError("Disclosure did not reveal \(id)")
        }
        precondition(!panel.isHidden && panel.bounds.height > 0)
        button.performClick(nil)
        precondition(panel.isHidden)
    }
}

final class OfflineProbe: ModelProbeRunnerProtocol {
    var finish: ((ModelProbeResult) -> Void)?
    func probe(config: ModelPageDraft, completion: @escaping (ModelProbeResult) -> Void) {
        finish = completion
    }
}

func modelControl<T: NSView>(_ page: ModelEditorController, _ name: String) -> T {
    guard let control = descendants(page.view).first(where: { $0.identifier?.rawValue == "model." + name }) as? T else {
        fatalError("Missing model control: \(name)")
    }
    return control
}

func setModelText(_ page: ModelEditorController, _ name: String, _ text: String) {
    let input: NSTextField = modelControl(page, name)
    input.stringValue = text
    NotificationCenter.default.post(name: NSControl.textDidChangeNotification, object: input)
}

func chooseKeySource(_ page: ModelEditorController, _ index: Int) {
    let popup: NSPopUpButton = modelControl(page, "source")
    popup.selectItem(at: index + 1)
    precondition(popup.sendAction(popup.action, to: popup.target))
}

// Keep the credential check deterministic and independent of the developer's environment.
setenv("WBOT_PREVIEW_DEMO_KEY", "synthetic-offline-only", 1)
unsetenv("OPENAI_API_KEY")
func checkModelSave() {
    var saved: [[String: Any]] = []
    let controller = ModelEditorController(initialDraft: ModelPageDraft(backend: "openai-compatible",
        baseUrl: "https://api.example.com/v1", model: "demo", apiKeyEnv: "WBOT_PREVIEW_DEMO_KEY"),
        probeRunner: OfflineProbe(), isCoreRunningHandler: { false }, saveHandler: { saved.append($0) })
    _ = controller.view
    setModelText(controller, "timeout", "181")
    controller.handleSave()
    precondition(saved.isEmpty)
    setModelText(controller, "timeout", "90")
    clickControl(controller.view, id: "model.images")
    setModelText(controller, "limit", "17")
    controller.handleSave()
    precondition(saved.isEmpty)
    setModelText(controller, "limit", "8")
    controller.handleSave()
    precondition(saved.count == 1 && saved[0]["api_key_env"] as? String == "WBOT_PREVIEW_DEMO_KEY")
    precondition(saved[0]["images_per_model_call"] as? Int == 8 && saved[0]["timeout_seconds"] as? Int == 90)
    precondition(saved[0]["api_key_file"] == nil && !String(describing: saved).contains("synthetic-offline-only"))
    let save: NSButton = modelControl(controller, "save")
    precondition(save.title == L10n.t(.uiSettings045))
    setModelText(controller, "name", "modified")
    precondition(save.title == ModelPageStrings.buttonSave)
    controller.handleDiscard()
    precondition(controller.currentDraft == controller.savedDraft && controller.currentDraft.model == "demo")
}
checkModelSave()

func checkDirectKeys() throws {
    let fs = FileManager.default
    let store = ModelKeyStore.local
    precondition(store.directory.path.hasPrefix(output.path + "/home/"), "Refuse to test in a real key store")
    let catalog = ModelProvider.catalog
    precondition(catalog.count >= 15 && Set(catalog.map { $0.endpoint }).count == catalog.count)
    precondition(catalog.allSatisfy { ModelPageValidator.validModelURL($0.endpoint).ok && !$0.suggestions.isEmpty })
    let data = Data(#"{"data":[{"id":"a"},{"id":"a"},{"id":""},{"id":"b"}]}"#.utf8)
    precondition(ModelDirectory.names(data) == ["a","b"])
    var persisted: [String: Any] = [:]
    var writes = 0
    var reject = false
    var staged = ""
    let controller = ModelEditorController(initialDraft: ModelEditorController.newDraft(ModelLibrary([:])),
        probeRunner: OfflineProbe(), isCoreRunningHandler: { false }, saveHandler: { form in
            writes += 1
            staged = form["api_key_file"] as? String ?? ""
            if reject { throw ModelKeyStore.Failure.storage }
            persisted = try ConfigFormLogic.buildUpdatedConfig(original: [:], formInputs: ["model_config_form": form])
        })
    _ = controller.view
    let picker: NSPopUpButton = modelControl(controller, "provider")
    let secure: NSSecureTextField = modelControl(controller, "secret")
    controller.handleSave()
    precondition(writes == 0)
    setModelText(controller, "secret", "two words")
    controller.handleSave()
    precondition(writes == 0)
    setModelText(controller, "secret", "fixture-A-only")
    picker.selectItem(at: 1)
    precondition(picker.sendAction(picker.action, to: picker.target))
    precondition(secure.stringValue.isEmpty && controller.currentDraft.baseUrl == catalog[1].endpoint)
    setModelText(controller, "secret", "fixture-B-only")
    precondition(picker.sendAction(picker.action, to: picker.target))
    precondition(secure.stringValue == "fixture-B-only")
    controller.handleSave()
    let old = staged
    defer { try? fs.removeItem(atPath: old) }
    precondition(writes == 1 && store.owns(old) && secure.stringValue.isEmpty)
    precondition(!String(describing: persisted).contains("fixture-B-only"))
    precondition(ModelPageValidator.readKeyFile(old) == "fixture-B-only")
    let reopened = ModelPageDraft.fromConfig(persisted)
    precondition(reopened.keySource == "direct" && reopened.apiKeyFile == old)
    let restored = ModelEditorController(initialDraft: reopened, probeRunner: OfflineProbe(), saveHandler: { _ in })
    _ = restored.view
    let empty: NSSecureTextField = modelControl(restored, "secret")
    precondition(empty.stringValue.isEmpty && restored.isTopStatusConfigured)
    setModelText(controller, "timeout", "75")
    controller.handleSave()
    precondition(staged == old && writes == 2)
    setModelText(controller, "secret", "fixture-C-only")
    reject = true
    do { try controller.performSave(); fatalError("Rejected config must not commit") }
    catch ModelKeyStore.Failure.storage {}
    precondition(staged != old && !fs.fileExists(atPath: staged) && ModelPageValidator.readKeyFile(old) == "fixture-B-only")
    reject = false
    controller.handleSave()
    let replacement = staged
    defer { try? fs.removeItem(atPath: replacement) }
    precondition(replacement != old && ModelPageValidator.readKeyFile(replacement) == "fixture-C-only")
    precondition(ModelPageValidator.readKeyFile(old) == "fixture-B-only")
    picker.selectItem(at: 0)
    precondition(picker.sendAction(picker.action, to: picker.target))
    precondition(controller.currentDraft.apiKeyFile.isEmpty && !controller.isTopStatusConfigured)
    controller.handleDiscard()
    precondition(controller.currentDraft.apiKeyFile == replacement)
}
try checkDirectKeys()
// Exercise the same profile persistence, selection and delayed responses as the live pages.
func checkProviders() throws -> [String: Any] {
    var raw: [String: Any] = ["model_config": ["backend":"codex-exec"]]
    let store = ModelKeyStore.local
    var paths: [String] = []
    for i in [0, 1, 9] {
        let preset = ModelProvider.catalog[i]
        let file = try store.create("preview-only-\(i)")
        paths.append(file.path)
        let draft = ModelPageDraft(backend: "openai-compatible", baseUrl: preset.endpoint,
            model: preset.suggestions[0], keySource: "direct", apiKeyFile: file.path)
        raw = try ModelLibrary(raw).saving(draft.toModelConfigForm(), in: raw, makeDefault: i == 0)
    }
    let library = ModelLibrary(raw)
    let a = library.match(ModelProvider.catalog[0].endpoint)!
    let b = library.match(ModelProvider.catalog[1].endpoint)!
    precondition(library.profiles.count == 3 && library.primary == a.draft)
    precondition(a.draft.apiKeyFile == paths[0] && b.draft.apiKeyFile == paths[1])
    precondition(!String(describing: raw).contains("preview-only-"))
    // Saving a new draft must not hide the provider still used by the active revision.
    let lookup = BrainClient(executor: { _, args, _ in
        var result: [String:Any] = [:]
        if args.contains("brain-list") {
            result = ["generation": 2, "execution_mode":"managed",
                      "roles":[["role_id":"r","draft_revision_id":"new"]],
                      "active":["default":["role_id":"r","revision_id":"live"], "overrides":[]]]
        } else {
            let live = args.last?.contains("live") == true
            let ref = "provider:\(live ? a.id : b.id):choice"
            let role = BrainRoleRevision(roleId:"r", revisionId:live ? "live":"new",
                name:live ? "Published" : "Draft", modelRef:ref)
            result = try! JSONSerialization.jsonObject(with: JSONEncoder().encode(role)) as! [String:Any]
        }
        return ControlRun(status:0,output:try! JSONSerialization.data(withJSONObject:["ok":true,"data":result]),timedOut:false)
    })
    let published = try lookup.agentUsingProvider(a.id)
    let draftUsage = try lookup.agentUsingProvider(b.id)
    let unused = try lookup.agentUsingProvider("unused")
    precondition(published == "Published" && draftUsage == "Draft" && unused == nil)
    var closed = false
    let unchanged = ModelEditorController(initialDraft: b.draft, probeRunner: OfflineProbe(),
        isCoreRunningHandler: { fatalError("No restart check for an unchanged provider") },
        saveHandler: { _ in fatalError("Unchanged edit must not write") })
    unchanged.prepare(library, editing: b.id)
    unchanged.finish = { closed = true }
    _ = unchanged.view
    unchanged.handleSave()
    precondition(closed)
    let promoted = try library.settingDefault(b.id, in: raw)
    let promotedLibrary = ModelLibrary(promoted)
    precondition(promotedLibrary.primary == b.draft && promotedLibrary.profiles.count == 3)
    do {
        _ = try promotedLibrary.removing(b.id, in: promoted)
        fatalError("A provider used as default cannot be deleted")
    } catch ModelLibrary.ChangeError.primary {}
    let removed = try promotedLibrary.removing(a.id, in: promoted)
    precondition(ModelLibrary(removed).match(a.draft.baseUrl) == nil && ModelLibrary(removed).primary == b.draft)
    let switchedLocal = try promotedLibrary.settingDefault(ModelLibrary.local, in: promoted)
    precondition(ModelLibrary(switchedLocal).primary.backend == ModelLibrary.local)
    let legacy = ModelLibrary(["model_config":raw["model_config"]!])
    precondition(legacy.profiles.count == 1 && legacy.profiles[0].id == "legacy")
    let migrated = try legacy.settingDefault(ModelLibrary.local, in: [:])
    precondition(ModelLibrary(migrated).profiles.first?.draft == a.draft)
    var moved = b.draft
    moved.baseUrl = "https://example.com/new"
    let edited = try promotedLibrary.saving(moved.toModelConfigForm(), in: promoted, makeDefault: false, editing: b.id)
    precondition(ModelLibrary(edited).match(moved.baseUrl)?.id == b.id && ModelLibrary(edited).primary == moved)
    do {
        _ = try library.saving(a.draft.toModelConfigForm(), in: raw, makeDefault: false, editing: b.id)
        fatalError("Never overwrite another provider")
    } catch ModelLibrary.ChangeError.duplicate {}
    var changed = b.draft
    let rotated = try store.create("preview-rotated")
    defer { try? FileManager.default.removeItem(at: rotated) }
    changed.apiKeyFile = rotated.path
    let updated = try library.saving(changed.toModelConfigForm(), in: raw, makeDefault: true)
    let next = ModelLibrary(updated)
    precondition(next.primary == changed && next.match(a.draft.baseUrl)?.draft == a.draft)
    precondition(next.match(b.draft.baseUrl)?.id == b.id)
    let local = try next.saving(ModelPageDraft().toModelConfigForm(), in: updated, makeDefault: true)
    precondition(ModelLibrary(local).primary.backend == "codex-exec" && ModelLibrary(local).profiles.count == 3)

    var handlers: [([String]?) -> Void] = []
    let editor = AgentModelPicker()
    editor.fetch = { _,_,done in handlers.append(done) }
    editor.bind("provider:\(a.id):org/alpha:v2", raw: raw)
    editor.bind("provider:\(b.id):beta", raw: raw)
    let combo = descendants(editor.row).compactMap { $0 as? NSComboBox }.first!
    handlers[1](["beta","next"])
    handlers[0](["late"])
    precondition(editor.reference == "provider:\(b.id):beta" && combo.numberOfItems == 2)
    editor.bind("provider:\(a.id):org/alpha:v2", raw: raw)
    handlers[2](nil)
    precondition(editor.reference == "provider:\(a.id):org/alpha:v2" && editor.error == nil)
    editor.bind("provider:\(a.id):org/alpha:v2", raw: [:])
    precondition(editor.error != nil)
    editor.bind(ModelLibrary.follow, raw: raw)
    precondition(editor.error == nil && editor.reference == ModelLibrary.follow)

    let page = ModelEditorController(initialDraft: .fromConfig([:]), probeRunner: OfflineProbe())
    _ = page.view
    var loaded: [String] = []
    page.directoryLoader = { draft,key,done in
        loaded.append(draft.baseUrl)
        precondition(key?.isEmpty == true && draft.apiKeyFile == paths[1])
        done(["beta","gamma"])
    }
    page.loadLibrary(raw)
    let picker: NSPopUpButton = modelControl(page, "provider")
    picker.selectItem(at: 1)
    precondition(picker.sendAction(picker.action, to: picker.target))
    RunLoop.current.run(until: Date().addingTimeInterval(0.85))
    let choices: NSComboBox = modelControl(page, "name")
    precondition(loaded == [b.draft.baseUrl] && choices.numberOfItems == 2)
    precondition(page.currentDraft == b.draft)
    let secret: NSSecureTextField = modelControl(page, "secret")
    precondition(secret.stringValue.isEmpty)
    return raw
}
let multi = try checkProviders()
precondition(AgentFile.defaults.count == 7)
precondition((ModelProvider.catalog.map { $0.logo } + ["codex"]).allSatisfy { ProviderLogo.image($0)?.isValid == true })
defer {
    for entry in ModelLibrary(multi).profiles where ModelKeyStore.local.owns(entry.draft.apiKeyFile) {
        try? FileManager.default.removeItem(atPath: entry.draft.apiKeyFile)
    }
}
let probe = OfflineProbe()
let context = StatusPanelController(worker: SocketWorker(), coreSupervisor: CoreSupervisor())
let brainClient = BrainClient(configPath: output.appendingPathComponent("config.json").path, executor: { _, args, _ in
    if args.contains("brain-list") {
        return ControlRun(status: 0, output: Data(#"{"ok":true,"data":{"generation":1,"roles":[],"execution_mode":"managed","account_id":"fixture"}}"#.utf8), timedOut: false)
    }
    if args.contains("brain-agent") {
        let data = Data("{\"ok\":true,\"data\":".utf8) + fixtureData + Data("}".utf8)
        return ControlRun(status: 0, output: data, timedOut: false)
    }
    return ControlRun(status: 1, output: Data(), timedOut: false)
})
let updateClient = UpdateClient(configPath: output.appendingPathComponent("config.json").path, executor: { _, _, _ in
    ControlRun(status: 1, output: Data(), timedOut: false)
})
let fixtureData = Data("""
{"account_id":"fixture","selection":{"skills":["s1","s2"],"connection":"c1"},"catalog":{"generation":1,"skills":[
{"name":"order-status","version":"1.0.0","triggers":["订单"],"description":"","digest":"s1","operation":"orders.read","body":""},
{"name":"track-shipment","version":"1.0.0","triggers":["物流"],"description":"","digest":"s2","operation":"shipments.read","body":""},
{"name":"return-guide","version":"1.0.0","triggers":["退货"],"description":"","digest":"s3","operation":"knowledge.read","body":""}],
"connection":{"id":"c1","endpoint":"http://127.0.0.1:9090/","merchant":"east-demo"},"disabled":[]}}
""".utf8)
let agentFixture = try JSONDecoder().decode(AgentLibrary.self, from: fixtureData)
let update = UpdatePageController(context: context, client: updateClient)
let pages: [(String, String, NSViewController)] = [
    ("overview", L10n.t(.navOverview), OverviewPageController(context: context)),
    ("sessions", L10n.t(.navSessions), SessionsPageController(context: context)),
    ("contacts", L10n.t(.navContacts), ContactsPageController(context: context)),
    ("brain", L10n.t(.termPersona), BrainPageController(context: context, client: brainClient)),
    ("skills", L10n.t(.agentSkills), AgentLibraryPage(scope: .skills, client: brainClient)),
    ("connectors", L10n.t(.agentLinks), AgentLibraryPage(scope: .connectors, client: brainClient)),
    ("model", L10n.t(.navModel), ModelPageController(context: context)),
    ("mcp", L10n.t(.navMcp), McpPageController(context: context)),
    ("settings", L10n.t(.navSettings), SettingsPageController(context: context)),
    ("logs", L10n.t(.navLogs), LogsPageController(context: context)),
    ("update", L10n.t(.navUpdate), update)
]
let shell = ShellViewController()
for (id, title, controller) in pages { shell.register(page: controller, id: id, title: title) }
let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1180, height: 800), styleMask: [.titled, .resizable], backing: .buffered, defer: false)
window.isReleasedWhenClosed = false
window.contentViewController = shell
var results: [[String: Any]] = []
for appearanceName in [NSAppearance.Name.aqua, .darkAqua] {
    let mode = appearanceName == .aqua ? "light" : "dark"
    window.appearance = NSAppearance(named: appearanceName)
    for size in [NSSize(width: 900, height: 640), NSSize(width: 1180, height: 800), NSSize(width: 1440, height: 900)] {
        window.setContentSize(size)
        shell.view.frame = NSRect(origin: .zero, size: size)
        for (id, _, controller) in pages {
            shell.selectPage(id: id)
            let tabCount = ["brain": 12, "settings": 3, "mcp": 3, "sessions": 2, "model": 7][id] ?? 1
            var editor: ModelEditorController?
            for tab in 0..<tabCount {
            var overlay: NSView?
            defer { overlay?.removeFromSuperview() }
            if let list = controller as? ModelPageController {
                let library = ModelLibrary(multi)
                list.render(tab == 6 ? ModelLibrary([:]) : library)
                let controls = descendants(list.view)
                let rows = controls.filter { $0.identifier?.rawValue.hasPrefix("providers.row.") == true }
                let buttons = controls.compactMap { $0 as? NSButton }.filter { $0.identifier?.rawValue.hasPrefix("providers.more.") == true }
                precondition(buttons.count == (tab == 6 ? 0 : 4))
                precondition(controls.filter { $0.identifier?.rawValue.hasPrefix("logo.") == true }.count == rows.count)
                let actions = buttons.flatMap { $0.menu?.items ?? [] }.compactMap { $0.identifier?.rawValue }
                for button in buttons {
                    for item in button.menu!.items where item.action != nil {
                        precondition(button.identifier!.rawValue == "providers.more." + (item.representedObject as! String))
                        precondition(item.target === list && list.responds(to: item.action))
                    }
                }
                for kind in ["default", "delete", "edit"] {
                    precondition(actions.filter { $0.hasPrefix("providers." + kind + ".") }.count == (tab == 6 ? 0 : 3))
                }
                precondition(rows.count == (tab == 6 ? 1 : 4))
                if tab == 1 || tab == 5 {
                    let saved = tab == 5 ? library.match(ModelProvider.catalog[1].endpoint) : nil
                    let form = ModelEditorController(initialDraft: saved?.draft ?? ModelEditorController.newDraft(library),
                        probeRunner: probe, saveHandler: { _ in fatalError("Unexpected preview save") })
                    form.prepare(library, editing: saved?.id)
                    editor = form
                } else if tab == 0 || tab == 6 { editor = nil }
            }
            if let model = editor {
                // The sheet is a separate native window in the app. Mount its content in
                // the offscreen shell to include both surfaces in a single bitmap.
                let shade = NSView(frame: shell.view.bounds)
                shade.wantsLayer = true
                shade.layer?.backgroundColor = NSColor.black.withAlphaComponent(0.14).cgColor
                shell.view.addSubview(shade)
                overlay = shade
                shade.addSubview(model.view)
                model.view.layer?.cornerRadius = 14
                switch tab {
                case 1:
                    precondition(model.renderedBannerCount == 0)
                    let password: NSSecureTextField = modelControl(model, "secret")
                    precondition(!password.isHiddenOrHasHiddenAncestor && model.currentDraft.keySource == "direct")
                    precondition(model.currentDraft == ModelEditorController.newDraft(ModelLibrary(multi)))
                    let provider: NSPopUpButton = modelControl(model, "provider")
                    precondition(provider.isEnabled && provider.item(at: 0)?.isEnabled == false)
                case 2:
                    let picker: NSPopUpButton = modelControl(model, "provider")
                    picker.selectItem(at: ModelProvider.catalog.count)
                    precondition(picker.sendAction(picker.action, to: picker.target))
                    chooseKeySource(model, 0)
                    setModelText(model, "url", "https://api.example.com/v1")
                    setModelText(model, "name", "demo-vision")
                    setModelText(model, "key", "WBOT_PREVIEW_DEMO_KEY")
                    chooseKeySource(model, 1)
                    precondition(model.currentDraft.apiKeyFile.isEmpty)
                    setModelText(model, "key", output.appendingPathComponent("missing.key").path)
                    chooseKeySource(model, 0)
                    precondition(model.currentDraft.apiKeyEnv == "WBOT_PREVIEW_DEMO_KEY")
                    precondition(model.currentDraft.apiKeyFile.hasSuffix("missing.key"))
                    clickControl(model.view, id: "model.advanced")
                    clickControl(model.view, id: "model.images")
                    precondition(model.currentDraft.supportsImages)
                    setModelText(model, "limit", "6")
                    precondition(model.isTopStatusConfigured)
                    probe.finish = nil
                    model.handleTestConnection()
                    precondition(probe.finish != nil)
                    setModelText(model, "name", "demo-chat")
                    probe.finish?(.success)
                    precondition(model.probeResult == .idle && model.renderedBannerCount == 0)
                    model.handleTestConnection()
                    probe.finish?(.success)
                    precondition(model.probeResult == .success)
                    setModelText(model, "name", "demo-vision")
                case 3:
                    chooseKeySource(model, 1)
                    precondition(model.currentDraft.apiKeyFile.hasSuffix("missing.key"))
                    setModelText(model, "key", "")
                    clickControl(model.view, id: "model.images")
                    precondition(!model.currentDraft.supportsImages)
                    clickControl(model.view, id: "model.advanced")
                case 4:
                    setModelText(model, "url", "http://example.com/v1")
                    model.handleSave()
                    precondition(model.savedDraft.baseUrl != "http://example.com/v1")
                case 5:
                    let picker: NSPopUpButton = modelControl(model, "provider")
                    precondition(!picker.isEnabled && model.isTopStatusConfigured)
                    precondition(model.currentDraft.baseUrl == ModelProvider.catalog[1].endpoint)
                default: break
                }
                let dialog = model.dialogSize
                model.view.frame = NSRect(x: (size.width-dialog.width)/2, y: (size.height-dialog.height)/2, width: dialog.width, height: dialog.height)
            }
            if id == "settings" { clickControl(controller.view, id: "settings.tabs", tag: tab) }
            if id == "mcp" {
                clickControl(controller.view, id: "mcp.tabs", tag: tab == 2 ? 1 : 0)
                if tab < 2 {
                    clickControl(controller.view, id: tab == 0 ? "mcp.builtin" : "mcp.external")
                    let popup = descendants(controller.view).compactMap { $0 as? NSPopUpButton }.first
                    precondition((popup?.isHiddenOrHasHiddenAncestor ?? true) == (tab == 0))
                }
            }
            if let sessions = controller as? SessionsPageController {
                sessions.applyFixtureState(sessions: tab == 0 ? ["林晓": SessionHealthInput(state: "watching"), "许安": SessionHealthInput(state: "handoff", handoff: true)] : [:], selectedTurnDetail: nil)
            }
            if let brain = controller as? BrainPageController, id == "brain" { let demoRole = BrainRoleRevision(roleId: "sample", revisionId: "rev_1", name: "售后助手", persona: "处理订单、物流和售后咨询。", goals: ["帮助顾客解决售后问题"], tone: "自然、耐心", businessRules: ["未核实前不承诺退款"])
                let entry = BrainRoleEntry(roleId: "sample", draftRevisionId: "rev_1", activeRevisionId: "rev_1", name: "售后助手", activeBindingCount: 1)
                brain.applyFixtureState(payload: BrainListPayload(generation: 1, executionMode: "managed", roles: [entry], modelSummary: BrainModelSummary(mode: "builtin", timeoutSeconds: nil), accountId: "fixture"), role: demoRole, accountId: "fixture")
                let selected = ModelLibrary(multi).match(ModelProvider.catalog[1].endpoint)!
                brain.modelPicker.fetch = { _,_,done in done(["qwen-plus","qwen-max","qwen-flash"]) }
                brain.modelPicker.bind("provider:\(selected.id):qwen-plus", raw: multi)
                brain.agentPanel.apply(agentFixture, reset: true)
                brain.agentPanel.debugOpen = tab == 7
                if tab == 11 {
                    let entries = [
                        FriendMemoryEntry(entryId: "mem_1", contactId: "c1", category: "preference", content: "偏好工作日傍晚收货", origin: "auto", locked: false, confidence: "high", createdAt: 1, updatedAt: 2),
                        FriendMemoryEntry(entryId: "mem_2", contactId: "c1", category: "communication", content: "称呼小满，一次只确认一个问题", origin: "manual", locked: true, confidence: "high", createdAt: 1, updatedAt: 2)
                    ]
                    let friends = [
                        FriendMemoryFriend(contactId: "c1", displayName: "林小满", memoryCount: 2, updatedAt: 2, pendingCount: 1, lastSummaryAt: 2),
                        FriendMemoryFriend(contactId: "c2", displayName: "阿哲", memoryCount: 0, updatedAt: nil)
                    ]
                    let list = FriendMemoryListPayload(accountId: "fixture", roleId: "sample", autoSummarize: true, friends: friends)
                    let detail = FriendMemoryDetail(contactId: "c1", displayName: "林小满", autoSummarize: true, entries: entries, latestSeq: 2, summarizedThroughSeq: 1, pendingCount: 1)
                    brain.memoryPanel.applyFixture(list: list, detail: detail)
                    brain.selectTab(index: 7)
                    precondition(brain.memoryPanel.selectedFriendId() == "c1" && brain.memoryPanel.detailEntries().count == 2)
                } else {
                    brain.selectTab(index: tab >= 8 ? 0 : (tab == 7 ? 6 : tab))
                    if tab >= 8 {
                        let tabs = descendants(brain.view).first { $0.identifier?.rawValue == "agent.documents" } as! NSSegmentedControl
                        tabs.selectedSegment = tab - 7
                        precondition(tabs.sendAction(tabs.action, to: tabs.target))
                        precondition(brain.documentEditor.selection == (tab == 8 ? .soul : (tab == 9 ? .agents : .memory)))
                        precondition(brain.documentEditor.text.isEditable)
                    }
                }
            }
            if let catalog = controller as? AgentLibraryPage { catalog.panel.apply(agentFixture, reset: true) }
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
            if let contacts = controller as? ContactsPageController {
                try contacts.applyMockPayload(json: """
                {"sync":{"complete":true},"contacts":[
                  {"contact_id":"1","category":"personal","display_name":"林晓","wechat_id":"demo_lin","handling":"auto_reply","message_count":12},
                  {"contact_id":"2","category":"personal","display_name":"许安","wechat_id":"demo_xu","handling":"record_only","message_count":5}
                ]}
                """)
            }
            if id == "update" {
                update.applyStatusPayload(UpdateStatusPayload(currentRelease: UpdateReleaseInfo(releaseId: nil, architecture: "unknown"), candidateRelease: nil, transaction: UpdateTransactionInfo(status: .idle), guardInfo: UpdateGuardInfo(highestAcceptedSequence: nil, maintenanceActive: false)))
                update.applyCheckResult(UpdateCheckResult(status: .unconfigured, reason: nil, candidate: nil, verification: nil))
            }
            shell.view.layoutSubtreeIfNeeded()
            if let model = editor {
                precondition(!descendants(model.view).compactMap { $0 as? NSTextField }.contains { $0.stringValue.contains("synthetic-offline-only") })
                let save: NSButton = modelControl(model, "save")
                let frame = save.convert(save.bounds, to: shell.view)
                precondition(shell.view.bounds.contains(frame), "Save outside viewport")
                if tab != 0 {
                    let key: NSTextField = modelControl(model, model.currentDraft.keySource == "direct" ? "secret" : "key")
                    let name: NSTextField = modelControl(model, "name")
                    let keyRight = key.convert(key.bounds, to: model.view).maxX
                    let nameRight = name.convert(name.bounds, to: model.view).maxX
                    precondition(abs(keyRight - nameRight) <= 66, "Credential field must fill the form")
                }
                if tab == 2 {
                    let limit: NSTextField = modelControl(model, "limit")
                    precondition(limit.isEditable && !limit.isHiddenOrHasHiddenAncestor)
                }
                if tab == 4 {
                    let url: NSTextField = modelControl(model, "url")
                    precondition((url.superview as? ThemeTextField)?.state == .error)
                }
            }
            if id == "settings" || id == "mcp" {
                let save = descendants(shell.view).compactMap { $0 as? ThemePrimaryButton }
                    .contains { !$0.isHiddenOrHasHiddenAncestor && $0.title == L10n.t(.actionSaveConfig) }
                precondition(save == (id == "settings" ? tab == 0 : tab < 2), "Incorrect toolbar on \(id) tab \(tab)")
            }
            if id == "contacts" {
                guard let table = descendants(controller.view).compactMap({ $0 as? NSTableView }).first,
                      let scroll = table.enclosingScrollView else { fatalError("Contacts table missing") }
                let cell = table.frameOfCell(atColumn: table.numberOfColumns - 1, row: 0)
                precondition(cell.minX + 92 <= table.visibleRect.maxX, "Contact action clipped at \(size)")
                precondition(scroll.bounds.height > controller.view.bounds.height - 160, "Unused space above contacts")
            }
            if id == "mcp" && tab < 2 {
                guard let copy = descendants(controller.view).first(where: { $0.identifier?.rawValue == "mcp.copyToken" }) else {
                    fatalError("Missing token action")
                }
                precondition(copy.bounds.width <= copy.intrinsicContentSize.width + 2)
            }
            if id == "mcp" && tab > 0 && size.width == 900 && mode == "light" {
                checkMcpControls(controller.view, tools: tab == 2)
                shell.view.layoutSubtreeIfNeeded()
            }
            window.display()
            guard abs(shell.view.bounds.width - size.width) < 1, abs(shell.view.bounds.height - size.height) < 1 else {
                fatalError("Layout grew beyond viewport: \(id) tab \(tab), requested \(size), actual \(shell.view.bounds.size)")
            }
            guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { fatalError("bitmap") }
            rep.size = size
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            window.appearance?.performAsCurrentDrawingAppearance {
                NSColor.windowBackgroundColor.setFill()
                NSRect(origin: .zero, size: size).fill()
                shell.view.displayIgnoringOpacity(shell.view.bounds, in: NSGraphicsContext.current!)
            }
            NSGraphicsContext.restoreGraphicsState()
            let pageName = tab > 0 ? "\(id)-tab\(tab)" : id
            let name = "\(pageName)-\(Int(size.width))-\(mode).png"
            try rep.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent(name))
            results.append(["page": pageName, "width": Int(size.width), "height": Int(size.height), "mode": mode, "file": name, "actual_width": shell.view.bounds.width, "actual_height": shell.view.bounds.height])
            }
        }
    }
}
try JSONSerialization.data(withJSONObject: results, options: [.prettyPrinted, .sortedKeys]).write(to: output.appendingPathComponent("screenshots.json"))
print("Rendered \(results.count) isolated page snapshots")

let figures = results.map { item -> String in
    let name = item["file"] as! String
    let page = item["page"] as! String
    return "<figure data-page='\(page)'><a href='\(name)'><img loading='lazy' src='\(name)' alt='\(name)'></a><figcaption>\(name)</figcaption></figure>"
}.joined(separator: "\n")
let options = Set(results.map { $0["page"] as! String }).sorted().map { "<option>\($0)</option>" }.joined()
let html = """
<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>桌面界面实际渲染</title>
<style>body{font:15px system-ui;margin:28px;background:#f4f6f5;color:#18231e}header{position:sticky;top:0;background:#f4f6f5;padding:12px 0}main{display:grid;grid-template-columns:repeat(auto-fit,minmax(420px,1fr));gap:24px}figure{margin:0;background:white;border:1px solid #dce3de;border-radius:8px;overflow:hidden}img{width:100%;height:auto}figcaption{padding:10px;color:#47564d}select{padding:8px}p{max-width:900px;line-height:1.6}</style>
<header><h1>桌面界面实际渲染</h1><p>共 \(results.count) 张离屏预览，含模拟数据。点击查看原图。</p><label>页面 <select id="page"><option value="all">全部</option>\(options)</select></label></header>
<main>\(figures)</main><script>document.querySelector('#page').onchange=e=>{document.querySelectorAll('figure').forEach(f=>f.hidden=e.target.value!=='all'&&f.dataset.page!==e.target.value)};</script></html>
"""
try html.write(to: output.appendingPathComponent("index.html"), atomically: true, encoding: .utf8)
