import AppKit
import Foundation

struct AgentReference: Decodable {
    let path, body: String
}

struct AgentSkill: Decodable {
    let name, version, description, operation, digest, body: String
    let triggers: [String]
    let references: [AgentReference]?

    var title: String {
        switch operation {
        case "browser.read": return L10n.t(.agentBrowser)
        case "web.search": return L10n.t(.agentSearch)
        case "orders.read": return L10n.t(.agentOrder)
        case "shipments.read": return L10n.t(.agentShip)
        case "knowledge.read": return L10n.t(.agentReturns)
        case "calc": return L10n.t(.agentCalculator)
        case "datetime": return L10n.t(.agentDateTime)
        case "handoff": return L10n.t(.agentHandoff)
        default: return name
        }
    }

    var symbol: String {
        switch operation {
        case "browser.read": return "globe"
        case "web.search": return "magnifyingglass"
        case "orders.read": return "shippingbox"
        case "shipments.read": return "location"
        case "knowledge.read": return "book"
        case "calc": return "plus.forwardslash.minus"
        case "datetime": return "clock"
        case "handoff": return "person.crop.circle.badge.exclamationmark"
        default: return "doc.text"
        }
    }

    var requiresStore: Bool { operation == "orders.read" || operation == "shipments.read" }
    var subtitle: String {
        let base: String
        switch operation {
        case "browser.read": base = L10n.t(.agentBrowserHint)
        case "web.search": base = L10n.t(.agentSearchHint)
        case "calc": base = L10n.t(.agentCalculatorHint)
        case "datetime": base = L10n.t(.agentDateTimeHint)
        case "handoff": base = L10n.t(.agentHandoffHint)
        default: base = requiresStore ? L10n.t(.agentOnly) : (description.isEmpty ? L10n.t(.agentKB) : description)
        }
        if let count = references?.count, count > 0 {
            return base + " · " + L10n.t(.agentSkillReferencesFmt, count)
        }
        return base
    }
}

struct AgentPins: Codable {
    var skills: [String] = []
    var connection: String?
    enum CodingKeys: String, CodingKey { case skills, connection }

    var request: [String: Any] {
        var value: [String: Any] = ["skills": skills]
        if let id = connection { value["connection"] = id }
        return value
    }
}

extension AgentPins {
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        skills = try c.decodeIfPresent([String].self, forKey: .skills) ?? []
        connection = try c.decodeIfPresent(String.self, forKey: .connection)
    }
}

struct AgentLibrary: Decodable {
    struct Store: Decodable {
        let id, merchant, endpoint: String

        private enum CodingKeys: String, CodingKey { case id, merchant, endpoint }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
            merchant = try c.decodeIfPresent(String.self, forKey: .merchant) ?? ""
            endpoint = try c.decodeIfPresent(String.self, forKey: .endpoint) ?? ""
        }
    }
    struct Catalog: Decodable {
        let skills: [AgentSkill]
        let generation: UInt64
        let disabled: [String]
        /// Legacy compatibility field: the first (or only) connection.
        let connection: Store?
        /// Unified connector instances (built-in read-only gateway + remote MCP).
        let connections: [ConnectorInstance]

        private enum CodingKeys: String, CodingKey { case skills, generation, disabled, connection, connections }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            generation = try c.decodeIfPresent(UInt64.self, forKey: .generation) ?? 0
            skills = try c.decodeIfPresent([AgentSkill].self, forKey: .skills) ?? []
            disabled = try c.decodeIfPresent([String].self, forKey: .disabled) ?? []
            connection = try c.decodeIfPresent(Store.self, forKey: .connection)
            let decoded = try c.decodeIfPresent([ConnectorInstance].self, forKey: .connections) ?? []
            if !decoded.isEmpty {
                connections = decoded
            } else if let legacy = connection {
                connections = [ConnectorInstance.legacy(id: legacy.id, merchant: legacy.merchant, endpoint: legacy.endpoint)]
            } else {
                connections = []
            }
        }
    }
    let account_id: String
    let catalog: Catalog
    let selection: AgentPins

    private enum CodingKeys: String, CodingKey { case account_id, catalog, selection }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        account_id = try c.decodeIfPresent(String.self, forKey: .account_id) ?? ""
        catalog = try c.decode(Catalog.self, forKey: .catalog)
        selection = try c.decodeIfPresent(AgentPins.self, forKey: .selection) ?? AgentPins()
    }
}

private struct AgentTrace: Decodable {
    let state: String
    let name, version, operation, reply, instructions: String?
}

private func agentMessage(_ code: String) -> String {
    // Connector / MCP controls share the brain-agent channel; map their codes first.
    if ConnectorLogic.isConnectorErrorCode(code) {
        switch code {
        case "connection_required": return L10n.t(.agentUnbound)
        case "credential_required": return L10n.t(.agentKeyHelp)
        case "invalid_endpoint": return L10n.t(.agentEndpointHelp)
        default: return ConnectorLogic.errorMessage(code: code)
        }
    }
    let key: L10nKey
    switch code {
    case "normal": key = .agentNoMatch
    case "private_only": key = .agentGroup
    case "identity_unverified", "order_required": key = .agentUnverified
    case "manual_only", "ambiguous": key = .agentManual
    case "skill_not_enabled", "skill_disabled": key = .agentMissing
    case "knowledge_required": key = .agentNeedKB
    case "skill_conflict", "skill_format", "skill_frontmatter_invalid", "skill_reference_invalid", "skill_limit_exceeded": key = .agentInvalid
    case "matched": key = .agentFound
    default: return L10n.t(.agentFail) + " · " + code
    }
    return L10n.t(key)
}

extension BrainClient {
    func agent<T: Decodable>(_ request: [String: Any], as type: T.Type) throws -> T {
        let result = executeAction("brain-agent", requestObj: request)
        let obj = (try? JSONSerialization.jsonObject(with: result.output)) as? [String: Any]
        if result.status == 0, obj?["ok"] as? Bool == true, let data = obj?["data"] as? [String: Any] {
            return try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: data))
        }
        let errorObj = obj?["error"] as? [String: Any]
        let code = errorObj?["code"] as? String ?? (result.timedOut ? "connection_timeout" : "control")
        let message = errorObj?["message"] as? String ?? ""
        throw NSError(domain: "Wbot.Agent", code: 1, userInfo: [
            NSLocalizedDescriptionKey: agentMessage(code),
            "error_code": code,
            "error_message": message,
        ])
    }
}

func agentInput(_ control: NSView) -> NSView {
    if let input = control as? NSTextField {
        input.controlSize = .regular
        input.setContentHuggingPriority(.defaultLow, for: .horizontal)
        input.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let placeholder = input.placeholderString
        let field = ThemeTextField(placeholder: placeholder, field: input)
        if input is NSSearchField { input.placeholderString = placeholder }
        field.layer?.cornerRadius = 8
        field.heightAnchor.constraint(equalToConstant: 34).isActive = true
        return field
    }
    let box = NSBox()
    ThemePageStyle.styleCard(box)
    box.setContent(control, inset: 2)
    return box
}

func agentColumn() -> NSStackView {
    let v = NSStackView()
    v.orientation = .vertical
    v.alignment = .leading
    v.spacing = 10
    v.translatesAutoresizingMaskIntoConstraints = false
    return v
}

extension NSStackView {
    func agentRow(_ v: NSView) {
        v.translatesAutoresizingMaskIntoConstraints = false
        addArrangedSubview(v)
        v.widthAnchor.constraint(equalTo: widthAnchor).isActive = true
    }
    func agentBox(_ v: NSView) {
        let box = NSBox()
        ThemePageStyle.styleCard(box)
        box.setContent(v, inset: 13)
        agentRow(box)
    }
}

final class AgentPanel: NSObject {
    enum Scope { case editor, skills, connectors }
    let scope: Scope
    let view = agentColumn()
    private let client: BrainClient
    private(set) var library: AgentLibrary?
    private(set) var pins = AgentPins()
    private var role: [String: String]?
    private var account: String?
    private var token = UUID()
    private var pending = false
    private let notice = AgentNotice(wrappingLabelWithString: "")
    var debugOpen = false { didSet { if oldValue != debugOpen { render() } } }
    var wide = false {
        didSet { if oldValue != wide { render() } }
    }
    private let query = NSTextField()
    private lazy var queryBox = agentInput(query)
    private let privacy = NSButton(checkboxWithTitle: L10n.t(.brainChatKindGroupOption), target: nil, action: nil)
    private let trace = AgentNotice(wrappingLabelWithString: "")
    var onChange: (() -> Void)?
    var navigate: ((String) -> Void)?

    init(_ scope: Scope, client: BrainClient) {
        self.scope = scope
        self.client = client
        super.init()
        query.placeholderString = L10n.t(.agentSample)
        query.target = self
        query.action = #selector(simulate)
        query.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        query.setContentHuggingPriority(.defaultLow, for: .horizontal)
        privacy.font = ThemePageStyle.bodyFont
        trace.isSelectable = true
        trace.maximumNumberOfLines = 12
        notice.maximumNumberOfLines = 3
        for label in [notice, trace] {
            label.font = .systemFont(ofSize: 12)
            label.textColor = Theme.Colors.textSecondary
            label.isHidden = true
        }
        render()
    }

    var canSave: Bool { !pending && (library != nil || role?["revision_id"]?.hasPrefix("ag2_") != true) }
    var summary: String {
        guard let cat = library?.catalog else { return "" }
        let selected = cat.skills.filter { pins.skills.contains($0.digest) }
        var names = selected.map { $0.title + " v" + $0.version }
        if selected.contains(where: { $0.requiresStore }), let c = selectedConnection {
            names.append(c.name)
        }
        return names.joined(separator: " · ")
    }

    /// Only a connected instance can be pinned to an agent.
    private var selectedConnection: ConnectorInstance? {
        guard let id = pins.connection, let cat = library?.catalog else { return nil }
        return cat.connections.first { $0.id == id && $0.statusValue == .connected }
    }

    func bind(_ value: BrainRoleRevision, account: String?, saved: Bool) {
        self.account = account
        role = saved ? ["role_id": value.roleId, "revision_id": value.revisionId] : nil
        library = nil
        pins = AgentPins()
        query.stringValue = ""
        trace.stringValue = ""
        render()
        load(reset: true)
    }

    func apply(_ value: AgentLibrary, reset: Bool) {
        var next = reset ? value.selection : pins
        if scope == .editor {
            let connected = Set(value.catalog.connections.filter { $0.statusValue == .connected }.map { $0.id })
            if let id = next.connection, !connected.contains(id) { next.connection = nil }
            if next.connection == nil {
                let storeDigests = Set(value.catalog.skills.filter { $0.requiresStore }.map { $0.digest })
                next.skills.removeAll { storeDigests.contains($0) }
            }
        }
        pins = next
        library = value
        pending = false
        account = value.account_id
        render()
    }

    @objc func refresh() {
        if scope == .editor && account == nil { return }
        if scope != .editor { account = nil }
        load(reset: library == nil)
    }

    private func load(_ op: String = "list", _ extra: [String: Any] = [:], reset: Bool = false, keepNotice: Bool = false) {
        var request = extra
        request["op"] = op
        request["account_id"] = account
        request["role"] = role
        if let generation = library?.catalog.generation { request["generation"] = generation }
        let marker = UUID()
        token = marker
        pending = true
        if !keepNotice {
            notice.textColor = .secondaryLabelColor
            notice.stringValue = L10n.t(.loading)
        }
        let client = self.client
        let params = request
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.agent(params, as: AgentLibrary.self) }
            DispatchQueue.main.async {
                guard let self = self, self.token == marker else { return }
                self.pending = false
                switch result {
                case .success(let value):
                    if !keepNotice {
                        self.notice.stringValue = op == "list" ? "" : L10n.t(.agentDone)
                    }
                    self.apply(value, reset: reset)
                case .failure(let e):
                    self.notice.textColor = .systemRed
                    self.notice.stringValue = e.localizedDescription
                }
            }
        }
    }

    private func button(_ key: L10nKey, _ action: Selector) -> NSButton {
        let b = ThemePageStyle.secondaryButton(title: L10n.t(key), target: self, action: action)
        b.widthAnchor.constraint(greaterThanOrEqualToConstant: b.attributedTitle.size().width + 24).isActive = true
        return b
    }

    private func row(_ items: [NSView]) -> NSStackView {
        let r = NSStackView(views: items)
        r.alignment = .centerY
        r.spacing = 9
        return r
    }

    private func render() {
        for v in view.arrangedSubviews { view.removeArrangedSubview(v); v.removeFromSuperview() }
        let editor = scope == .editor
        let title = ThemePageStyle.sectionTitle(editor ? L10n.t(.agentPins, pins.skills.count) :
            (scope == .skills ? L10n.t(.agentPins, library?.catalog.skills.filter { library?.catalog.disabled.contains($0.name) == false }.count ?? 0) : L10n.t(.agentShop)))
        let top = row([title, NSView()])
        if editor {
            // 连接器管理统一走侧栏「连接器」或下方按需出现的绑定行，这里只保留技能库入口。
            top.addArrangedSubview(button(.agentManage, #selector(manageSkills)))
        } else if scope == .skills {
            top.addArrangedSubview(button(.agentImport, #selector(importSkill)))
        }
        let refresh = NSButton(image: NSImage(systemSymbolName: "arrow.clockwise", accessibilityDescription: L10n.t(.actionRefresh)) ?? NSImage(), target: self, action: #selector(refresh))
        refresh.toolTip = L10n.t(.actionRefresh)
        refresh.isBordered = false
        refresh.contentTintColor = Theme.Colors.textSecondary
        refresh.widthAnchor.constraint(equalToConstant: 26).isActive = true
        top.addArrangedSubview(refresh)
        view.agentRow(top)
        view.agentRow(notice)
        guard let cat = library?.catalog else { return }
        if scope == .connectors {
            view.agentBox(ThemePageStyle.caption(L10n.t(.connectorUsePage)))
            return
        }

        let test = agentColumn()
        let skills = agentColumn()
        if editor {
            let close = NSButton(image: NSImage(systemSymbolName: "xmark", accessibilityDescription: L10n.t(.agentProbe)) ?? NSImage(), target: self, action: #selector(closeDebug))
            close.isBordered = false
            test.agentRow(row([ThemePageStyle.sectionTitle(L10n.t(.agentProbe)), NSView(), close]))
            if wide {
                test.agentRow(queryBox)
                test.agentRow(row([privacy, NSView(), button(.agentRun, #selector(simulate))]))
            } else {
                test.agentRow(row([queryBox, privacy, button(.agentRun, #selector(simulate))]))
            }
            test.agentRow(ThemePageStyle.caption(L10n.t(.agentNoSend)))
            test.agentRow(trace)
            if cat.skills.contains(where: { $0.requiresStore }) {
                skills.agentBox(connectionSection(cat))
            }
        }
        let list = agentColumn()
        list.spacing = 15
        for (i,s) in cat.skills.enumerated() {
            if i > 0 { let line = NSBox(); line.boxType = .separator; list.agentRow(line) }
            let selected = pins.skills.contains(s.digest)
            let off = cat.disabled.contains(s.name)
            let info = agentColumn()
            info.spacing = 3
            let multiple = cat.skills.contains { $0.name == s.name && $0.digest != s.digest }
            let name = ThemePageStyle.body(s.title + (multiple || !editor ? "  ·  v" + s.version : ""))
            name.font = .systemFont(ofSize: 13, weight: .medium)
            name.lineBreakMode = .byTruncatingTail
            name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            info.agentRow(name)
            let description = s.operation == "orders.read" ? L10n.t(.agentStoreHint) : s.subtitle
            let caption = ThemePageStyle.caption(off ? L10n.t(.agentMissing) : description)
            caption.maximumNumberOfLines = 2
            caption.lineBreakMode = .byTruncatingTail
            if off { caption.textColor = .systemOrange }
            info.agentRow(caption)
            let color: NSColor
            switch s.operation {
            case "orders.read": color = .systemBlue
            case "shipments.read": color = Theme.Colors.brand
            case "calc": color = .systemBlue
            case "datetime": color = .systemTeal
            case "handoff": color = .systemOrange
            default: color = .systemPurple
            }
            let icon = agentIcon(s.symbol, color: color, size: 34)
            let detail = NSButton(image: NSImage(systemSymbolName: "chevron.right", accessibilityDescription: s.title) ?? NSImage(), target: self, action: #selector(details(_:)))
            detail.toolTip = s.title + " · v" + s.version
            detail.contentTintColor = Theme.Colors.textSecondary
            detail.widthAnchor.constraint(equalToConstant: 24).isActive = true
            detail.isBordered = false
            detail.tag = i
            let line = row([icon,info])
            line.spacing = 12
            let filler = NSView()
            filler.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
            line.insertArrangedSubview(filler, at: 2)
            info.widthAnchor.constraint(greaterThanOrEqualToConstant: 178).isActive = true
            info.widthAnchor.constraint(lessThanOrEqualTo: line.widthAnchor, constant: editor ? -145 : -185).isActive = true
            if editor {
                let toggle = WorkspaceSwitch()
                toggle.configure(label: s.title, target: self, action: #selector(selectSkill(_:)))
                toggle.state = selected ? .on : .off
                toggle.identifier = NSUserInterfaceItemIdentifier(s.digest)
                toggle.isEnabled = selected || !off
                line.addArrangedSubview(toggle)
            } else {
                let b = button(off ? .agentOn : .agentOff, #selector(toggleGlobal(_:)))
                b.tag = i
                line.addArrangedSubview(b)
            }
            line.addArrangedSubview(detail)
            list.agentRow(line)
        }
        skills.agentBox(list)
        if editor && debugOpen && wide {
            let right = agentColumn()
            right.agentBox(test)
            right.widthAnchor.constraint(equalToConstant: 270).isActive = true
            let columns = row([skills, right])
            columns.alignment = .top
            view.agentRow(columns)
        } else {
            view.agentRow(skills)
            if editor && debugOpen { view.agentBox(test) }
        }
    }

    private func connectionSection(_ cat: AgentLibrary.Catalog) -> NSView {
        let connected = cat.connections.filter { $0.statusValue == .connected }
        let label = NSTextField(labelWithString: L10n.t(.connectorSelectAccountLabel))
        label.font = .systemFont(ofSize: 13, weight: .medium)
        label.textColor = Theme.Colors.textPrimary
        label.setContentHuggingPriority(.required, for: .horizontal)
        let manage = ThemePageStyle.secondaryButton(title: L10n.t(.connectorManageConnectors), target: self, action: #selector(manageLinks))
        manage.identifier = NSUserInterfaceItemIdentifier("agent.connection.manage")
        manage.setAccessibilityLabel(L10n.t(.connectorManageConnectors))
        manage.setContentHuggingPriority(.required, for: .horizontal)
        let filler = NSView()
        filler.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        if connected.isEmpty {
            let caption = ThemePageStyle.caption(L10n.t(.connectorNoAccount))
            caption.font = .systemFont(ofSize: 12)
            caption.textColor = Theme.Colors.textSecondary
            caption.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            caption.setAccessibilityLabel(L10n.t(.connectorNoAccount))
            let line = row([caption, filler, manage])
            line.spacing = 8
            return line
        }
        let popup = NSPopUpButton()
        popup.removeAllItems()
        popup.addItem(withTitle: L10n.t(.connectorSelectAccount))
        popup.lastItem?.representedObject = nil
        for c in connected {
            let detail = c.kindValue == .readonlyGateway ? (c.merchant ?? c.endpoint) : c.endpoint
            popup.addItem(withTitle: c.name + " · " + detail + " · " + c.statusValue.title)
            popup.lastItem?.representedObject = c.id
        }
        if let selected = selectedConnection, let index = connected.firstIndex(where: { $0.id == selected.id }) {
            popup.selectItem(at: index + 1)
        } else {
            popup.selectItem(at: 0)
        }
        popup.target = self
        popup.action = #selector(selectConnection(_:))
        popup.identifier = NSUserInterfaceItemIdentifier("agent.connection")
        popup.setAccessibilityLabel(L10n.t(.connectorSelectAccountLabel))
        popup.controlSize = .regular
        popup.font = .systemFont(ofSize: 12)
        popup.lineBreakMode = .byTruncatingTail
        popup.widthAnchor.constraint(greaterThanOrEqualToConstant: 190).isActive = true
        popup.widthAnchor.constraint(lessThanOrEqualToConstant: 300).isActive = true
        popup.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        var items: [NSView] = [label, popup]
        if selectedConnection != nil {
            let test = ThemePageStyle.secondaryButton(title: L10n.t(.agentCheck), target: self, action: #selector(probeConnection))
            test.identifier = NSUserInterfaceItemIdentifier("agent.connection.test")
            test.toolTip = L10n.t(.agentCheck)
            test.setAccessibilityLabel(L10n.t(.agentCheck))
            test.setContentHuggingPriority(.required, for: .horizontal)
            items.append(test)
        }
        items.append(filler)
        items.append(manage)
        let line = row(items)
        line.spacing = 8
        return line
    }

    @objc private func selectConnection(_ sender: NSPopUpButton) {
        guard let cat = library?.catalog, !pending else { render(); return }
        let connectedIds = Set(cat.connections.filter { $0.statusValue == .connected }.map { $0.id })
        let requested = sender.selectedItem?.representedObject as? String
        let next = requested.flatMap { connectedIds.contains($0) ? $0 : nil }
        if let next = next {
            pins.connection = next
        } else {
            pins.connection = nil
            let storeDigests = Set(cat.skills.filter { $0.requiresStore }.map { $0.digest })
            pins.skills.removeAll { storeDigests.contains($0) }
        }
        changed()
    }

    @objc private func probeConnection() {
        guard let account = account, let c = selectedConnection, !pending else { return }
        let marker = UUID()
        token = marker
        pending = true
        notice.textColor = Theme.Colors.textSecondary
        notice.stringValue = L10n.t(.connectorTesting)
        render()
        let client = self.client
        let id = c.id
        let generation = library?.catalog.generation ?? 0
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.connectorProbe(id: id, account: account, generation: generation) }
            DispatchQueue.main.async {
                guard let self = self, self.token == marker else { return }
                self.pending = false
                switch result {
                case .success(let value):
                    self.notice.textColor = Theme.Colors.brand
                    self.notice.stringValue = L10n.t(.connectorTestingSuccess)
                    self.apply(value, reset: false)
                case .failure(let error):
                    self.notice.textColor = .systemRed
                    self.notice.stringValue = ConnectorControlError.localizedMessage(for: error)
                    self.load("list", reset: false, keepNotice: true)
                }
            }
        }
    }

    @objc private func closeDebug() { debugOpen = false }
    @objc private func manageSkills() { navigate?("skills") }
    @objc private func manageLinks() { navigate?("connectors") }

    @objc private func details(_ sender: NSButton) {
        guard let s = library?.catalog.skills[sender.tag] else { return }
        let alert = NSAlert()
        alert.messageText = s.title + " · v" + s.version
        alert.informativeText = [s.subtitle,s.operation,s.triggers.joined(separator: " / "),String(s.body.prefix(480))].joined(separator: "\n\n")
        alert.runModal()
    }

    private func confirm(_ key: L10nKey, _ message: String) -> Bool {
        let alert = NSAlert()
        alert.messageText = L10n.t(key)
        alert.informativeText = message
        alert.addButton(withTitle: L10n.t(.agentConfirm))
        alert.addButton(withTitle: L10n.t(.cancel))
        return alert.runModal() == .alertFirstButtonReturn
    }

    @objc private func selectSkill(_ sender: NSButton) {
        guard let d = sender.identifier?.rawValue, let cat = library?.catalog,
            let s = cat.skills.first(where: { $0.digest == d }), !pending else { render(); return }
        if sender.state == .on && s.requiresStore && selectedConnection == nil {
            sender.state = .off
            notice.textColor = .systemOrange
            notice.stringValue = L10n.t(.connectorSkillNeedsAccount)
            return
        }
        pins.skills.removeAll { hash in cat.skills.contains { $0.digest == hash && $0.name == s.name } }
        if sender.state == .on { pins.skills.append(d) }
        changed()
    }

    private func changed() {
        token = UUID()
        trace.stringValue = ""
        notice.textColor = Theme.Colors.brand
        notice.stringValue = ""
        onChange?()
        render()
    }

    @objc private func toggleGlobal(_ sender: NSButton) {
        guard let cat = library?.catalog, !pending else { return }
        let s = cat.skills[sender.tag]
        let enable = cat.disabled.contains(s.name)
        guard confirm(enable ? .agentOn : .agentOff, s.title + "\n" + L10n.t(.agentImpact)) else { return }
        load("toggle", ["digest": s.digest, "enabled": enable])
    }

    @objc private func importSkill() {
        guard library != nil, !pending else { return }
        let panel = NSOpenPanel()
        panel.message = L10n.t(.agentImportHint)
        panel.canChooseDirectories = true
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let picked = panel.url else { return }
        let root = picked.hasDirectoryPath ? picked : picked.deletingLastPathComponent()
        let skillURL = picked.hasDirectoryPath ? picked.appendingPathComponent("SKILL.md") : picked
        guard skillURL.lastPathComponent == "SKILL.md",
              let (source, refs, ignored) = Self.readSkillPackage(skillURL: skillURL, root: root) else {
            notice.stringValue = L10n.t(.agentInvalid)
            return
        }
        var preview = String(source.prefix(500))
        if !refs.isEmpty {
            preview += "\n\n" + refs.compactMap { $0["path"] }.joined(separator: "\n")
        }
        if !ignored.isEmpty {
            preview += "\n\n" + L10n.t(.agentImportIgnoredFmt, ignored.joined(separator: "/"))
        }
        guard confirm(.agentImport, preview) else { return }
        var request: [String: Any] = ["source": source]
        if !refs.isEmpty { request["references"] = refs }
        load("import", request)
    }

    private static func readSkillPackage(skillURL: URL, root: URL) -> (String, [[String: String]], [String])? {
        let fm = FileManager.default
        guard let meta = try? skillURL.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
              meta.isRegularFile == true, meta.isSymbolicLink != true, (meta.fileSize ?? Int.max) <= 32 * 1024,
              let data = try? Data(contentsOf: skillURL), data.count <= 32 * 1024,
              let source = String(data: data, encoding: .utf8), !source.contains("\0") else { return nil }
        var refs: [[String: String]] = []
        let refsURL = root.appendingPathComponent("references", isDirectory: true)
        if fm.fileExists(atPath: refsURL.path) {
            guard let refsMeta = try? refsURL.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey]),
                  refsMeta.isDirectory == true, refsMeta.isSymbolicLink != true,
                  let enumerator = fm.enumerator(at: refsURL, includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey, .isDirectoryKey, .fileSizeKey], options: [.skipsHiddenFiles]) else { return nil }
            for case let url as URL in enumerator {
                guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .isDirectoryKey, .fileSizeKey]) else { return nil }
                if values.isDirectory == true { continue }
                guard values.isRegularFile == true, values.isSymbolicLink != true else { return nil }
                let ext = url.pathExtension.lowercased()
                guard ext == "md" || ext == "txt", refs.count < 8, (values.fileSize ?? Int.max) <= 16 * 1024,
                      let data = try? Data(contentsOf: url), data.count <= 16 * 1024,
                      let text = String(data: data, encoding: .utf8),
                      !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
                let full = url.standardizedFileURL.path
                let prefix = refsURL.standardizedFileURL.path + "/"
                guard full.hasPrefix(prefix) else { return nil }
                refs.append(["path": "references/" + String(full.dropFirst(prefix.count)), "text": text])
            }
            refs.sort { ($0["path"] ?? "") < ($1["path"] ?? "") }
        }
        var ignored: [String] = []
        for name in ["scripts", "assets"] where fm.fileExists(atPath: root.appendingPathComponent(name).path) {
            ignored.append(name)
        }
        return (source, refs, ignored)
    }

    @objc private func simulate() {
        guard let account = account, !pending else { return }
        let marker = UUID()
        token = marker
        let text = query.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { query.stringValue = L10n.t(.agentSample) }
        var request: [String:Any] = ["op":"preview","account_id":account,"selection":pins.request,
                                    "text":query.stringValue,"group":privacy.state == .on]
        request["role"] = role
        trace.stringValue = L10n.t(.loading)
        let client = self.client
        let params = request
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { try client.agent(params, as: AgentTrace.self) }
            DispatchQueue.main.async {
                guard let self = self, self.token == marker else { return }
                do {
                    let t = try result.get()
                    let title = self.library?.catalog.skills.first { $0.name == t.name && $0.version == t.version }?.title
                    self.trace.stringValue = [title, t.reply ?? agentMessage(t.state), t.instructions].compactMap { $0 }.joined(separator: "\n")
                } catch { self.trace.stringValue = error.localizedDescription }
            }
        }
    }
}

final class AgentLibraryPage: NSViewController {
    let panel: AgentPanel
    init(scope: AgentPanel.Scope, client: BrainClient = BrainClient()) {
        panel = AgentPanel(scope, client: client)
        super.init(nibName: nil, bundle: nil)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func loadView() {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        let doc = FlippedView()
        doc.translatesAutoresizingMaskIntoConstraints = false
        doc.addSubview(panel.view)
        scroll.documentView = doc
        NSLayoutConstraint.activate([
            doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            doc.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            panel.view.topAnchor.constraint(equalTo: doc.topAnchor,constant: 12),
            panel.view.leadingAnchor.constraint(equalTo: doc.leadingAnchor,constant: 24),
            panel.view.trailingAnchor.constraint(equalTo: doc.trailingAnchor,constant: -24),
            panel.view.bottomAnchor.constraint(equalTo: doc.bottomAnchor,constant: -18)
        ])
        view = scroll
    }
    override func viewWillAppear() {
        super.viewWillAppear()
        panel.refresh()
    }
}
