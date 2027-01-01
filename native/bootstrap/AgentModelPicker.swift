import AppKit

/// Only the reference is part of a role revision. Load the provider's current
/// credentials when refreshing its model list, never into the role editor.
final class AgentModelPicker: NSObject, NSComboBoxDelegate {
    let row = NSStackView()
    private let providers = NSPopUpButton()
    private let models = NSComboBox()
    private lazy var modelBox = agentInput(models)
    private let refresh = NSButton()
    private let summary = ThemePageStyle.caption("")
    private var library = ModelLibrary([:])
    private var request: UUID?
    var onChange: (() -> Void)?
    var fetch = ModelDirectory.fetch

    override init() {
        super.init()
        providers.identifier = NSUserInterfaceItemIdentifier("agent.provider")
        providers.isBordered = false
        providers.font = .systemFont(ofSize: 13)
        providers.setAccessibilityLabel(L10n.t(.modelProvider))
        providers.target = self
        providers.action = #selector(changeProvider)
        providers.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let box = agentInput(providers)
        box.heightAnchor.constraint(equalToConstant: 34).isActive = true
        models.identifier = NSUserInterfaceItemIdentifier("agent.model")
        models.setAccessibilityLabel(L10n.t(.navModel))
        models.font = .systemFont(ofSize: 13)
        models.completes = false
        models.numberOfVisibleItems = 10
        models.isEditable = true
        models.delegate = self
        models.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        models.placeholderString = ModelPageStrings.fieldModel
        summary.lineBreakMode = .byTruncatingMiddle
        summary.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        refresh.image = NSImage(systemSymbolName: "arrow.clockwise", accessibilityDescription: L10n.t(.modelRefresh))
        refresh.isBordered = false
        refresh.contentTintColor = Theme.Colors.brand
        refresh.toolTip = L10n.t(.modelRefresh)
        refresh.target = self
        refresh.action = #selector(refreshModels)
        refresh.widthAnchor.constraint(equalToConstant: 24).isActive = true
        row.spacing = 12
        row.alignment = .centerY
        for item in [box, summary, modelBox, refresh] as [NSView] { row.addArrangedSubview(item) }
        box.widthAnchor.constraint(equalTo: row.widthAnchor, multiplier: 0.35).isActive = true
        bind(ModelLibrary.follow, raw: [:])
    }

    private var selection: String {
        providers.selectedItem?.representedObject as? String ?? ModelLibrary.follow
    }
    private var selected: ModelLibrary.Profile? { library.profiles.first { $0.id == selection } }
    var reference: String {
        if selection == ModelLibrary.follow || selection == ModelLibrary.local { return selection }
        return "provider:\(selection):\(models.stringValue.trimmingCharacters(in: .whitespacesAndNewlines))"
    }
    var error: String? {
        if selection == ModelLibrary.follow || selection == ModelLibrary.local { return nil }
        guard selected != nil else { return L10n.t(.modelUnavailable) }
        let name = models.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        return ModelDirectory.validName(name) ? nil : ModelPageStrings.errorModelRequired
    }

    func bind(_ ref: String, raw: [String: Any]) {
        library = ModelLibrary(raw)
        let choice = ModelLibrary.parse(ref)
        let id = choice?.0 ?? ref
        providers.removeAllItems()
        func add(_ title: String, _ value: String, _ logo: String? = nil) {
            let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
            if let logo = logo { item.image = ProviderLogo.image(logo) }
            item.representedObject = value
            providers.menu?.addItem(item)
            if id == value { providers.select(item) }
        }
        add(L10n.t(.modelFollow), ModelLibrary.follow)
        add(ModelPageStrings.backendCodexLabel, ModelLibrary.local, "codex")
        for entry in library.profiles {
            add(entry.title, entry.id, ModelProvider.index(for: entry.draft.baseUrl).map { ModelProvider.catalog[$0].logo })
        }
        if selection != id { add(L10n.t(.modelUnavailable), id) }
        display(choice?.1)
    }

    @objc private func changeProvider() {
        display(nil)
        onChange?()
    }

    private func display(_ pinned: String?) {
        request = nil
        models.removeAllItems()
        models.stringValue = pinned ?? selected?.draft.model ?? ""
        let manual = selected != nil
        summary.isHidden = manual
        modelBox.isHidden = !manual
        refresh.isHidden = !manual
        refresh.isEnabled = true
        if let profile = selected {
            models.addItems(withObjectValues: profile.suggestions)
            refreshModels()
        } else if selection == ModelLibrary.follow {
            let primary = library.primary
            summary.stringValue = [ModelLibrary.name(primary), primary.model].filter { !$0.isEmpty }.joined(separator: "  ·  ")
        } else {
            summary.stringValue = selection == ModelLibrary.local ? ModelPageStrings.backendCodexLabel : L10n.t(.modelUnavailable)
        }
        summary.toolTip = summary.stringValue
    }

    @objc private func refreshModels() {
        guard let profile = selected else { return }
        let token = UUID()
        request = token
        refresh.isEnabled = false
        refresh.toolTip = L10n.t(.modelFetching)
        fetch(profile.draft, nil) { [weak self] ids in
            guard let self = self, self.request == token else { return }
            self.refresh.isEnabled = true
            guard let ids = ids, !ids.isEmpty else {
                self.refresh.toolTip = L10n.t(.modelManual)
                return
            }
            let name = self.models.stringValue
            self.models.removeAllItems()
            self.models.addItems(withObjectValues: ids)
            self.models.stringValue = name
            self.refresh.toolTip = L10n.t(.modelCount, String(ids.count))
        }
    }

    func controlTextDidChange(_ obj: Notification) { onChange?() }
    func comboBoxSelectionDidChange(_ notification: Notification) { onChange?() }
}
