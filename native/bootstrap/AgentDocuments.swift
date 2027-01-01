import AppKit

enum AgentResources {
    static func file(_ folder: String, _ name: String) -> URL? {
        // A signed app reads only its own resources. swiftc test executables have no bundle.
        let root: URL?
        if Bundle.main.bundleURL.pathExtension == "app" {
            root = Bundle.main.resourceURL
        } else {
            root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        }
        return root?.appendingPathComponent(folder).appendingPathComponent(name)
    }
}

enum AgentFile: String, CaseIterable {
    case identity = "IDENTITY.md", soul = "SOUL.md", memory = "MEMORY.md"
    case agents = "AGENTS.md", heartbeat = "HEARTBEAT.md", tools = "TOOLS.md", user = "USER.md"

    static let editable: [AgentFile] = [.identity, .soul, .agents, .memory]
    var title: String {
        switch self {
        case .identity: return L10n.t(.docIdentity)
        case .soul: return L10n.t(.docSoul)
        case .memory: return L10n.t(.docMemory)
        case .agents: return L10n.t(.docWorkflow)
        case .heartbeat: return L10n.t(.docCheck)
        case .tools: return L10n.t(.docTools)
        case .user: return L10n.t(.docUser)
        }
    }

    static let defaults: [AgentFile: String] = {
        var result: [AgentFile: String] = [:]
        for file in allCases {
            guard let url = AgentResources.file("AgentDefaults", file.rawValue),
                  let body = try? String(contentsOf: url, encoding: .utf8) else { continue }
            result[file] = body.trimmingCharacters(in: .newlines)
        }
        return result
    }()
}

// The existing role revision already travels through draft, publish, history and
// snapshot assembly. Store the seven Markdown sections there, so a rollback also
// restores the exact instructions, even after the app's defaults change.
struct AgentDocuments: Equatable {
    private(set) var files: [AgentFile: String]

    init(legacy: String? = nil) {
        files = AgentFile.defaults
        if let legacy = legacy { files[.identity] = legacy }
    }

    init(persona: String) {
        self.init(legacy: persona)
        guard let end = persona.firstIndex(of: "\n") else { return }
        let rule = String(persona[..<end])
        guard rule.count >= 3, rule.allSatisfy({ $0 == "-" }) else { return }
        let sections = String(persona[persona.index(after: end)...]).components(separatedBy: "\n\n" + rule + "\n")
        guard sections.count == AgentFile.allCases.count else { return }
        var parsed: [AgentFile: String] = [:]
        for (file, section) in zip(AgentFile.allCases, sections) {
            let header = "# " + file.rawValue + "\n\n"
            guard section.hasPrefix(header) else { return }
            parsed[file] = String(section.dropFirst(header.count))
        }
        files = parsed
    }

    /// 旧版独立字段只在读取历史修订时兼容；新修订统一并入对应 Markdown。
    init(persona: String, tone: String, goals: [String], businessRules: [String]) {
        self.init(persona: persona)
        mergeLegacy(tone: tone, goals: goals, businessRules: businessRules)
    }

    mutating func mergeLegacy(tone: String, goals: [String], businessRules: [String]) {
        let toneText = tone.trimmingCharacters(in: .whitespacesAndNewlines)
        if !toneText.isEmpty {
            files[.soul] = Self.appending(toneText, to: files[.soul] ?? "", heading: "## 语气与表达")
        }
        let goalLines = goals.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !goalLines.isEmpty {
            var body = files[.identity] ?? ""
            for goal in goalLines {
                body = Self.appending("- " + goal, to: body, heading: "## 职责与目标")
            }
            files[.identity] = body
        }
        let ruleLines = businessRules.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !ruleLines.isEmpty {
            var body = files[.agents] ?? ""
            for rule in ruleLines {
                body = Self.appending("- " + rule, to: body, heading: "## 回复规则")
            }
            files[.agents] = body
        }
    }

    private static func appending(_ line: String, to body: String, heading: String) -> String {
        let trimmedLine = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedLine.isEmpty else { return body }
        if body.contains(trimmedLine) { return body }
        var text = body
        if let headingRange = text.range(of: heading) {
            let afterHeading = headingRange.upperBound
            let tail = text[afterHeading...]
            let nextHeading = tail.range(of: "\n## ")
            let insertionIndex = nextHeading.map {
                text.index(afterHeading, offsetBy: tail.distance(from: tail.startIndex, to: $0.lowerBound))
            } ?? text.endIndex
            let before = String(text[..<insertionIndex]).replacingOccurrences(
                of: "\n+$", with: "", options: .regularExpression
            )
            let after = String(text[insertionIndex...])
            text = before + "\n" + trimmedLine + (after.isEmpty ? "" : "\n" + after)
            return text
        }
        text = text.replacingOccurrences(of: "\n+$", with: "", options: .regularExpression)
        return (text.isEmpty ? "" : text + "\n\n") + heading + "\n" + trimmedLine
    }

    mutating func update(_ file: AgentFile, _ value: String) {
        if AgentFile.editable.contains(file) { files[file] = value }
    }

    var persona: String {
        // A longer Markdown rule avoids collisions with separators inside pasted text.
        var rule = "---"
        let lines = Set(files.values.flatMap { $0.components(separatedBy: .newlines) })
        while lines.contains(rule) { rule += "-" }
        return AgentFile.allCases.map { rule + "\n# " + $0.rawValue + "\n\n" + (files[$0] ?? "") }
            .joined(separator: "\n\n")
    }
}

final class AgentDocumentEditor: NSObject, NSTextViewDelegate {
    let view = NSStackView()
    let text = NSTextView()
    private let tabs = NSSegmentedControl()
    private let info = ThemePageStyle.caption("")
    private let restore = NSButton()
    private let policy = NSButton()
    private var undo = UndoManager()
    private(set) var selection = AgentFile.identity
    private(set) var documents = AgentDocuments()
    var onChange: (() -> Void)?

    override init() {
        super.init()
        tabs.segmentCount = AgentFile.editable.count
        tabs.segmentStyle = .rounded
        tabs.trackingMode = .selectOne
        tabs.font = .systemFont(ofSize: 12, weight: .medium)
        tabs.identifier = NSUserInterfaceItemIdentifier("agent.documents")
        for (i, file) in AgentFile.editable.enumerated() {
            tabs.setLabel(file.title, forSegment: i)
            tabs.setWidth(max(58, (file.title as NSString).size(withAttributes: [.font: tabs.font!]).width + 22), forSegment: i)
        }
        tabs.target = self
        tabs.action = #selector(switchFile)
        info.font = .systemFont(ofSize: 11)
        info.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        info.lineBreakMode = .byTruncatingMiddle
        restore.image = NSImage(systemSymbolName: "arrow.counterclockwise", accessibilityDescription: nil)
        restore.isBordered = false
        restore.toolTip = L10n.t(.actionRestoreDefaults)
        restore.setAccessibilityLabel(L10n.t(.actionRestoreDefaults))
        restore.contentTintColor = Theme.Colors.textSecondary
        restore.target = self
        restore.action = #selector(reset)
        policy.title = L10n.t(.docPolicies)
        policy.font = .systemFont(ofSize: 12)
        policy.image = NSImage(systemSymbolName: "chevron.down", accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: 10, weight: .medium))
        policy.imagePosition = .imageTrailing
        policy.isBordered = false
        policy.target = self
        policy.action = #selector(openPolicies)
        policy.identifier = NSUserInterfaceItemIdentifier("agent.policies")
        let header = NSStackView(views: [tabs, info, restore, NSView(), policy])
        header.spacing = 10
        header.alignment = .centerY
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.heightAnchor.constraint(equalToConstant: 142).isActive = true
        text.identifier = NSUserInterfaceItemIdentifier("agent.documentBody")
        text.isRichText = false
        text.allowsUndo = true
        text.isAutomaticQuoteSubstitutionEnabled = false
        text.isAutomaticDashSubstitutionEnabled = false
        text.isAutomaticTextReplacementEnabled = false
        text.font = .systemFont(ofSize: 13)
        text.drawsBackground = false
        text.frame = NSRect(x: 0, y: 0, width: 460, height: 142)
        text.isVerticallyResizable = true
        text.isHorizontallyResizable = false
        text.autoresizingMask = [.width]
        text.minSize = NSSize(width: 0, height: 142)
        text.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        text.textContainer?.widthTracksTextView = true
        text.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        text.textContainerInset = NSSize(width: 6, height: 7)
        text.delegate = self
        scroll.documentView = text
        view.orientation = .vertical
        view.spacing = 8
        view.alignment = .leading
        for row in [header, agentInput(scroll)] {
            view.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: view.widthAnchor).isActive = true
        }
        bind(AgentDocuments())
    }

    func bind(_ value: AgentDocuments) {
        documents = value
        select(.identity)
    }

    func select(_ file: AgentFile) {
        selection = file
        let index = AgentFile.editable.firstIndex(of: file)
        tabs.selectedSegment = index ?? -1
        restore.isHidden = index == nil
        policy.contentTintColor = index == nil ? Theme.Colors.brand : Theme.Colors.textSecondary
        info.stringValue = index == nil ? file.title + " · " + file.rawValue + " · " + L10n.t(.docReadOnly) : file.rawValue
        undo = UndoManager()
        text.isEditable = index != nil
        text.setAccessibilityLabel(file.title + " " + file.rawValue)
        text.string = documents.files[file] ?? ""
        text.setSelectedRange(NSRange(location: 0, length: 0))
        text.scrollToBeginningOfDocument(nil)
    }

    func undoManager(for view: NSTextView) -> UndoManager? { undo }

    func textDidChange(_ notification: Notification) {
        guard text.isEditable else { return }
        documents.update(selection, text.string)
        onChange?()
    }

    @objc private func switchFile() {
        let i = tabs.selectedSegment
        if AgentFile.editable.indices.contains(i) { select(AgentFile.editable[i]) }
    }

    @objc private func openPolicies() {
        let menu = NSMenu()
        for file in AgentFile.allCases where !AgentFile.editable.contains(file) {
            let item = menu.addItem(withTitle: file.title + " · " + file.rawValue, action: #selector(read(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = file.rawValue
            item.state = selection == file ? .on : .off
        }
        menu.popUp(positioning: nil, at: NSPoint(x: policy.bounds.width - menu.size.width, y: 0), in: policy)
    }

    @objc private func read(_ item: NSMenuItem) {
        if let name = item.representedObject as? String, let file = AgentFile(rawValue: name) { select(file) }
    }

    @objc private func reset() {
        guard text.isEditable, let original = AgentFile.defaults[selection], original != text.string else { return }
        let alert = NSAlert()
        alert.messageText = L10n.t(.docReset, selection.title)
        alert.addButton(withTitle: L10n.t(.actionRestoreDefaults))
        alert.addButton(withTitle: L10n.t(.cancel))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        text.insertText(original, replacementRange: NSRange(location: 0, length: text.string.utf16.count))
    }
}
