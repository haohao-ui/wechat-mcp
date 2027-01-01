import AppKit

extension BrainClient {
    // Include both published and draft bindings. A role can have a newer draft
    // that no longer mentions the provider used by its published revision.
    func agentUsingProvider(_ id: String) throws -> String? {
        let response = executeAction("brain-list")
        guard response.status == 0, !response.timedOut, let text = String(data: response.output, encoding: .utf8)
        else { throw ModelLibrary.ChangeError.missing }
        let list = try BrainPageLogic.parseBrainList(jsonString: text)
        var revisions = [String: Set<String>]()
        for entry in list.roles where !entry.archived {
            revisions[entry.roleId, default: []].insert(entry.draftRevisionId)
            if let active = entry.activeRevisionId {
                revisions[entry.roleId, default: []].insert(active)
            }
        }
        for bindings in [list.active, list.draft].compactMap({ $0 }) {
            if let ref = bindings.defaultRef { revisions[ref.roleId, default: []].insert(ref.revisionId) }
            for ref in bindings.overrides { revisions[ref.roleId, default: []].insert(ref.revisionId) }
        }
        for (role, versions) in revisions {
            for revision in versions {
                let saved = try getRole(roleId: role, revisionId: revision)
                if ModelLibrary.parse(saved.modelRef)?.0 == id { return saved.name }
            }
        }
        return nil
    }
}

enum ProviderLogo {
    static func image(_ key: String, size: CGFloat = 16) -> NSImage? {
        guard let url = AgentResources.file("ProviderLogos", key + ".png"),
              let icon = NSImage(contentsOf: url) else { return nil }
        icon.size = NSSize(width: size, height: size)
        return icon
    }
}

final class ModelPageController: NSViewController, ShellPageActionProviding {
    private let context: StatusPanelController
    private let stack = NSStackView()
    private let notice = ThemePageStyle.caption("")
    private let add = ThemePrimaryButton(title: "＋ " + L10n.t(.providerAdd))
    private let scroll = NSScrollView()
    private var sheet: NSPanel?
    private var checking = false
    private var library: ModelLibrary { ModelLibrary(context.currentRawConfig) }

    init(context: StatusPanelController) {
        self.context = context
        super.init(nibName: nil, bundle: nil)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    func shellPageActionViews() -> [NSView] { [add] }

    override func loadView() {
        view = NSView(frame: NSRect(x: 0, y: 0, width: 740, height: 580))
        ThemePageStyle.applyPageBackground(view)
        add.target = self
        add.action = #selector(openNew)
        add.identifier = NSUserInterfaceItemIdentifier("providers.add")
        let document = FlippedView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.translatesAutoresizingMaskIntoConstraints = false
        document.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = document
        view.addSubview(scroll)
        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 14
        document.addSubview(stack)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: view.topAnchor),
            scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            stack.topAnchor.constraint(equalTo: document.topAnchor, constant: 18),
            stack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 24),
            stack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -24),
            stack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -24)
        ])
        render(library)
    }

    override func viewWillAppear() {
        super.viewWillAppear()
        render(library)
    }

    func render(_ state: ModelLibrary) {
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        func append(_ item: NSView) {
            stack.addArrangedSubview(item)
            item.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        }
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        let rows = NSStackView()
        rows.orientation = .vertical
        rows.alignment = .leading
        rows.spacing = 0
        var profiles = state.profiles
        let local = ModelLibrary.Profile(id: ModelLibrary.local, draft: .fromConfig([:]))
        if let index = profiles.firstIndex(where: { state.isPrimary($0.draft) }) {
            profiles.insert(profiles.remove(at: index), at: 0)
            profiles.append(local)
        } else { profiles.insert(local, at: 0) }
        for (index, item) in profiles.enumerated() {
            if index > 0 {
                let line = NSView()
                line.wantsLayer = true
                line.layer?.backgroundColor = Theme.Colors.cardBorder.cgColor
                line.heightAnchor.constraint(equalToConstant: 1).isActive = true
                rows.addArrangedSubview(line)
                line.widthAnchor.constraint(equalTo: rows.widthAnchor).isActive = true
            }
            let entry = row(item, primary: state.isPrimary(item.draft))
            rows.addArrangedSubview(entry)
            entry.widthAnchor.constraint(equalTo: rows.widthAnchor).isActive = true
        }
        box.setContent(rows, inset: 0)
        append(box)
        if state.profiles.isEmpty {
            let hint = ThemePageStyle.caption(L10n.t(.providerEmpty))
            hint.alignment = .center
            append(hint)
        }
        append(notice)
        notice.isHidden = !checking
    }

    private func row(_ entry: ModelLibrary.Profile, primary: Bool) -> NSView {
        let local = entry.id == ModelLibrary.local
        let key = local ? "codex" : ModelProvider.index(for: entry.draft.baseUrl).map { ModelProvider.catalog[$0].logo }
        let badge: NSView
        if let key = key, let image = ProviderLogo.image(key, size: 30) {
            let icon = NSImageView(image: image)
            icon.identifier = NSUserInterfaceItemIdentifier("logo." + key)
            icon.setAccessibilityElement(false)
            icon.imageScaling = .scaleProportionallyUpOrDown
            icon.widthAnchor.constraint(equalToConstant: 30).isActive = true
            icon.heightAnchor.constraint(equalToConstant: 30).isActive = true
            badge = icon
        } else {
            badge = agentIcon(local ? "terminal" : "network", color: Theme.Colors.textSecondary, size: 30)
        }

        func text(_ value: String, main: Bool) -> NSTextField {
            let label = ThemePageStyle.body(value)
            label.lineBreakMode = .byTruncatingMiddle
            label.maximumNumberOfLines = 1
            label.toolTip = value
            label.font = .systemFont(ofSize: main ? 14 : 12, weight: main ? .medium : .regular)
            label.textColor = main ? Theme.Colors.textPrimary : Theme.Colors.textSecondary
            label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            return label
        }
        let name = text(entry.title, main: true)
        let title = NSStackView(views: [name])
        title.spacing = 8
        if primary {
            let tag = ThemeStatusTag(status: .normal, customText: L10n.t(.modelDefault))
            tag.setContentCompressionResistancePriority(.required, for: .horizontal)
            title.addArrangedSubview(tag)
        }
        let detail = text(local ? L10n.t(.providerBuiltin) : entry.draft.model, main: false)
        let labels = NSStackView(views: [title, detail])
        labels.orientation = .vertical
        labels.alignment = .leading
        labels.spacing = 4
        let row = NSStackView(views: [badge, labels, NSView()])
        row.identifier = NSUserInterfaceItemIdentifier("providers.row." + entry.id)
        row.edgeInsets = NSEdgeInsets(top: 0, left: 18, bottom: 0, right: 16)
        row.spacing = 12
        row.alignment = .centerY
        row.heightAnchor.constraint(equalToConstant: 64).isActive = true
        if !local || !primary {
            let more = NSButton(image: NSImage(systemSymbolName: "ellipsis", accessibilityDescription: nil) ?? NSImage(),
                                target: self, action: #selector(openMenu(_:)))
            more.identifier = NSUserInterfaceItemIdentifier("providers.more." + entry.id)
            more.isBordered = false
            more.contentTintColor = Theme.Colors.textSecondary
            more.toolTip = L10n.t(.agentMore)
            more.setAccessibilityLabel(entry.title + " · " + L10n.t(.agentMore))
            more.widthAnchor.constraint(equalToConstant: 32).isActive = true
            more.heightAnchor.constraint(equalToConstant: 32).isActive = true
            more.menu = actions(entry.id, primary: primary)
            row.addArrangedSubview(more)
        }
        return row
    }

    private func actions(_ id: String, primary: Bool) -> NSMenu {
        let menu = NSMenu()
        func add(_ title: L10nKey, _ action: Selector, _ key: String, _ symbol: String) {
            let item = menu.addItem(withTitle: L10n.t(title), action: action, keyEquivalent: "")
            item.target = self
            item.identifier = NSUserInterfaceItemIdentifier("providers." + key + "." + id)
            item.representedObject = id
            item.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
        }
        if id != ModelLibrary.local { add(.providerEdit, #selector(edit(_:)), "edit", "pencil") }
        if !primary { add(.modelMakeDefault, #selector(makeDefault(_:)), "default", "star") }
        if id != ModelLibrary.local {
            menu.addItem(.separator())
            add(.actionDelete, #selector(remove(_:)), "delete", "trash")
        }
        return menu
    }

    @objc private func openMenu(_ sender: NSButton) {
        guard !checking, sheet == nil, let menu = sender.menu else { return }
        menu.popUp(positioning: nil, at: NSPoint(x: sender.bounds.width - menu.size.width,
            y: sender.isFlipped ? sender.bounds.height : 0), in: sender)
    }

    @objc private func openNew() { presentEditor(nil) }
    @objc private func edit(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String, let profile = library.profiles.first(where: { $0.id == id }) else { return }
        presentEditor(profile)
    }

    private func presentEditor(_ item: ModelLibrary.Profile?) {
        guard let window = view.window, sheet == nil, !checking else { return }
        let editor = ModelEditorController(context: context, initialDraft: item?.draft ?? ModelEditorController.newDraft(library))
        editor.prepare(library, editing: item?.id)
        let panel = NSPanel(contentRect: NSRect(origin: .zero, size: editor.dialogSize), styleMask: [.titled, .fullSizeContentView],
                            backing: .buffered, defer: false)
        panel.titlebarAppearsTransparent = true
        panel.titleVisibility = .hidden
        panel.isReleasedWhenClosed = false
        panel.contentViewController = editor
        panel.setContentSize(editor.dialogSize)
        panel.title = editor.heading
        editor.finish = { [weak window, weak panel] in
            if let panel = panel { window?.endSheet(panel) }
        }
        sheet = panel
        window.beginSheet(panel) { [weak self] _ in
            guard let self = self else { return }
            self.sheet = nil
            self.render(self.library)
        }
    }

    private func alert(_ title: String, body: String = "", action: String? = nil) -> Bool {
        let dialog = NSAlert()
        dialog.messageText = title
        dialog.informativeText = body
        if let action = action {
            dialog.addButton(withTitle: action)
            dialog.addButton(withTitle: L10n.t(.cancel))
            if action == L10n.t(.actionDelete) { dialog.buttons[0].hasDestructiveAction = true }
        }
        return dialog.runModal() == .alertFirstButtonReturn
    }

    private func commit(_ change: (ModelLibrary, ModelLibrary.Raw) throws -> ModelLibrary.Raw) {
        do {
            let raw = context.currentRawConfig
            try context.persistConfig(change(ModelLibrary(raw), raw))
            render(library)
        } catch {
            _ = alert(L10n.t(.saveFailed, L10n.t(.navModel)), body: L10n.t(.saveRejected))
        }
    }

    @objc private func makeDefault(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String else { return }
        guard !checking else { return }
        let title = library.profiles.first { $0.id == id }?.title ?? ModelPageStrings.backendCodexLabel
        if context.isBotRunning && !alert(L10n.t(.providerSwitch, title), body: L10n.t(.providerRestart), action: L10n.t(.modelMakeDefault)) { return }
        commit { try $0.settingDefault(id, in: $1) }
    }

    @objc private func remove(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String else { return }
        guard !checking, let entry = library.profiles.first(where: { $0.id == id }) else { return }
        if library.isPrimary(entry.draft) {
            _ = alert(L10n.t(.providerChangeFirst))
            return
        }
        let body = L10n.t(.providerRemoveBody) + (context.isBotRunning ? "\n" + L10n.t(.providerRestart) : "")
        guard alert(L10n.t(.providerRemove, entry.title), body: body, action: L10n.t(.actionDelete)) else { return }
        checking = true
        notice.stringValue = L10n.t(.providerChecking)
        notice.isHidden = false
        add.isEnabled = false
        let client = BrainClient()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.agentUsingProvider(id) }
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.checking = false
                self.notice.isHidden = true
                self.add.isEnabled = true
                switch result {
                case .success(nil):
                    self.commit { try $0.removing(id, in: $1) }
                case .success(let name?):
                    _ = self.alert(L10n.t(.providerUsed, name))
                case .failure:
                    _ = self.alert(L10n.t(.providerCheckFailed))
                }
            }
        }
    }
}
