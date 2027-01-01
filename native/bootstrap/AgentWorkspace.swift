import AppKit
import PDFKit
import UniformTypeIdentifiers

struct WorkspaceResult: Decodable {
    struct Grant: Decodable {
        let all: Bool
        let contacts: [String]
        enum CodingKeys: String, CodingKey { case all = "private", contacts }
    }
    let retrieval: Bool?
    let changed: Int?
    struct Entry: Decodable {
        let grant: Grant?
        let status: String?
        let explicit: Bool?
        let name: String
        let folder: Bool
        let size: Int64
    }
    let entries: [Entry]?
    struct Defaults: Decodable {
        let sources, templates, output: String
    }
    let defaults: Defaults?
    let generation: Int?
    let sources, templates, fields: [String]?
    let output, path, text, digest: String?
    let binary: Data?

    func matches(_ operation: String) -> Bool {
        switch operation {
        case "sync": return changed != nil
        case "library": return retrieval != nil && generation != nil
        case "get", "save": return generation != nil && sources != nil && templates != nil && defaults != nil
        case "inspect": return fields?.isEmpty == false && digest != nil
        case "preview": return text != nil || binary != nil
        case "browse": return entries != nil
        case "order", "fill", "folder", "upload": return path?.hasPrefix("/") == true
        default: return false
        }
    }
}

extension BrainClient {
    // Paths and order details must stay off the process command line.
    func workspace(_ request: [String: Any]) throws -> WorkspaceResult {
        let input = try JSONSerialization.data(withJSONObject: request)
        guard input.count <= 524288 else { throw workspaceError(.wsLimit) }
        let run = runLocalControl(executable: controlBinaryPath(),
                                  arguments: ["control", "brain-agent", "--config", getConfigPath(), "--workspace-stdin"],
                                  timeout: 20, input: input)
        struct Response: Decodable {
            let data: WorkspaceResult?
            let error: BrainControlError?
        }
        let result = try? JSONDecoder().decode(Response.self, from: run.output)
        if run.status == 0, let data = result?.data {
            // Older cores ignore --workspace-stdin and return the skill catalog with ok=true.
            guard let op = request["op"] as? String, data.matches(op) else { throw workspaceError(.wsVersion) }
            if op == "save" {
                guard let before = request["generation"] as? Int, data.generation == before + 1,
                      data.sources == request["sources"] as? [String],
                      data.templates == request["templates"] as? [String],
                      data.output == request["output"] as? String else { throw workspaceError(.wsStale) }
            }
            return data
        }
        switch result?.error?.code {
        case "workspace_exists": throw workspaceError(.wsExists)
        case "workspace_overlap": throw workspaceError(.wsOverlap)
        case "workspace_format": throw workspaceError(.wsFormat)
        case "workspace_changed": throw workspaceError(.wsStale)
        case "workspace_limit": throw workspaceError(.wsLimit)
        case "workspace_fields": throw workspaceError(.wsFields)
        case "workspace_table": throw workspaceError(.wsTable)
        default: throw workspaceError(.wsError)
        }
    }

    private func workspaceError(_ key: L10nKey) -> NSError {
        NSError(domain: "Wbot.Workspace", code: 1, userInfo: [NSLocalizedDescriptionKey: L10n.t(key)])
    }
}

final class AgentWorkspace: NSObject {
    enum Page { case directories, files, knowledge }
    var contacts = [BrainAllowlistContact]()
    var didChangePolicy: (() -> Void)?
    private var rootIndex = 0
    private var subfolders = [String]()
    private var entries = [WorkspaceResult.Entry]()
    private var listPage = 0
    private var previewing = false
    private var pendingRefresh: DispatchWorkItem?
    private let pageSize = 10
    private var page: Page = .directories
    let view = agentColumn()
    private let client: BrainClient
    private let pick: (NSOpenPanel) -> [URL]
    private var account: String?
    private var role: String?
    private var token = UUID()
    private var settings: WorkspaceResult?
    private var busy = false
    private let notice = ThemePageStyle.caption("")
    private let editor = agentColumn()
    private let result = agentColumn()
    private let table = NSTextView()
    private let format = NSSegmentedControl()
    private var template: (url: URL, digest: String)?
    private var inputs = [String: NSTextField]()
    private var generated: URL?
    private static let sourceTypes = ["xlsx","xls","ods","csv","tsv","docx","pdf","txt","md","json","xml","png","jpg","jpeg","webp"]
    private static let templateTypes = ["xlsx","docx","txt","md"]

    init(client: BrainClient, page: Page = .directories, pick: @escaping (NSOpenPanel) -> [URL] = { $0.runModal() == .OK ? $0.urls : [] }) {
        self.client = client
        self.page = page
        self.pick = pick
        super.init()
        view.appearance = NSAppearance(named: .aqua)
        table.isRichText = false
        table.backgroundColor = Theme.Colors.cardBackground
        table.textColor = Theme.Colors.textPrimary
        table.insertionPointColor = Theme.Colors.brand
        table.isAutomaticQuoteSubstitutionEnabled = false
        table.isAutomaticDashSubstitutionEnabled = false
        table.isAutomaticTextReplacementEnabled = false
        table.isAutomaticLinkDetectionEnabled = false
        table.isContinuousSpellCheckingEnabled = false
        table.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        table.textContainerInset = NSSize(width: 8, height: 8)
        format.segmentCount = 3
        format.trackingMode = .selectOne
        for (index, label) in ["XLSX", "CSV", "TSV"].enumerated() {
            format.setLabel(label, forSegment: index)
            format.setWidth(58, forSegment: index)
        }
        format.selectedSegment = 0
        ThemePageStyle.styleSegmented(format)
        format.widthAnchor.constraint(equalToConstant: 184).isActive = true
        render()
    }

    func bind(account: String?, role: String?) {
        guard self.account != account || self.role != role else { return }
        token = UUID()
        busy = false
        self.account = account
        self.role = role
        settings = nil
        entries = []
        subfolders = []
        rootIndex = 0
        listPage = 0
        previewing = false
        table.string = ""
        table.undoManager?.removeAllActions(withTarget: table)
        render()
    }

    func show(_ page: Page) {
        if self.page != page {
            self.page = page
            render(clearForm: false)
        }
        refreshIfNeeded()
    }

    func invalidateSettings() {
        settings = nil
        refreshIfNeeded()
    }

    func refreshIfNeeded() {
        if settings == nil { refresh() }
    }

    @objc private func refresh() {
        performLocal("get") { [weak self] data in
            guard let self else { return }
            if self.page == .knowledge && self.settings?.generation != data.generation {
                self.rootIndex = 0
                self.subfolders = []
            }
            self.settings = data
            self.render()
            if self.page == .knowledge { self.browse() }
        }
    }

    private func performLocal(_ op: String, _ args: [String: Any] = [:], done: @escaping (WorkspaceResult) -> Void) {
        guard !busy, let account, let role else { return }
        busy = true
        let active = token
        var request = args
        request["op"] = op
        request["role_id"] = role
        request["account_id"] = account
        request["generation"] = settings?.generation ?? 0
        notice.stringValue = "…"
        notice.textColor = Theme.Colors.textSecondary
        notice.isHidden = false
        DispatchQueue.global(qos: .userInitiated).async { [weak self, client, request] in
            let response = Result { try client.workspace(request) }
            DispatchQueue.main.async {
                guard let self, self.token == active else { return }
                self.busy = false
                self.notice.isHidden = true
                switch response {
                case .success(let data): done(data)
                case .failure(let error): self.warn(error.localizedDescription)
                }
            }
        }
    }

    private func warn(_ message: String) {
        notice.stringValue = message
        notice.textColor = .systemRed
        notice.isHidden = false
        notice.scrollToVisible(notice.bounds)
    }

    private func row(_ views: [NSView]) -> NSStackView {
        let stack = NSStackView(views: views)
        stack.alignment = .centerY
        stack.spacing = 9
        return stack
    }

    private func button(_ key: L10nKey, _ action: Selector, tag: Int = 0) -> NSButton {
        let b = ThemePageStyle.secondaryButton(title: L10n.t(key), target: self, action: action)
        b.widthAnchor.constraint(greaterThanOrEqualToConstant: b.attributedTitle.size().width + 24).isActive = true
        b.tag = tag
        return b
    }

    private func icon(_ symbol: String, _ key: L10nKey, _ action: Selector, tag: Int = 0) -> NSButton {
        let title = L10n.t(key)
        let image = NSImage(systemSymbolName: symbol, accessibilityDescription: title) ?? NSImage()
        let b = NSButton(image: image, target: self, action: action)
        b.isBordered = false
        b.toolTip = title
        b.contentTintColor = Theme.Colors.textSecondary
        b.tag = tag
        return b
    }

    private func reset(_ stack: NSStackView) {
        stack.arrangedSubviews.forEach { stack.removeArrangedSubview($0); $0.removeFromSuperview() }
    }

    private func clearEditor() {
        inputs.removeAll()
        template = nil
        generated = nil
        notice.isHidden = true
        reset(editor)
        reset(result)
        result.isHidden = true
        editor.isHidden = true
    }

    // The native borderless button cell can crop the top of CJK glyphs on
    // Monterey. Keep a full-height click target and lay out its label separately.
    private final class PathButton: NSButton {
        override func hitTest(_ point: NSPoint) -> NSView? {
            super.hitTest(point) == nil ? nil : self
        }
    }

    private func pathButton(_ path: String, tag: Int) -> NSButton {
        let button = PathButton(frame: .zero)
        button.title = ""
        button.target = self
        button.action = #selector(openFolder(_:))
        button.tag = tag
        button.isBordered = false
        button.toolTip = path
        button.setAccessibilityLabel(L10n.t(.wsOpen) + " " + path)
        let label = NSTextField(labelWithString: (path as NSString).abbreviatingWithTildeInPath)
        label.font = .systemFont(ofSize: 12)
        label.textColor = Theme.Colors.textPrimary
        label.lineBreakMode = .byTruncatingMiddle
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setContentHuggingPriority(.defaultLow, for: .horizontal)
        label.embedSingleLine(in: button, inset: 0)
        button.setContentHuggingPriority(.defaultLow, for: .horizontal)
        button.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return button
    }

    private func render(clearForm: Bool = true) {
        if clearForm { clearEditor() }
        reset(view)
        guard account != nil, role != nil else {
            view.agentRow(ThemePageStyle.caption(L10n.t(.wsSaveFirst)))
            return
        }
        let reload = icon("arrow.clockwise", .actionRefresh, #selector(refresh))
        if page == .knowledge {
            view.agentRow(row([ThemePageStyle.caption(L10n.t(.wsLocalKnowledge)), NSView(), reload]))
            view.agentRow(notice)
            return
        }
        if page == .files {
            let actions = row([])
            if settings != nil {
                for group in Folder.allCases {
                    let action = button(group.action, #selector(start(_:)), tag: group.rawValue)
                    action.toolTip = group.hint
                    actions.addArrangedSubview(action)
                }
            }
            actions.addArrangedSubview(NSView())
            actions.addArrangedSubview(reload)
            view.agentRow(actions)
            view.agentRow(notice)
            view.agentRow(editor)
            view.agentRow(result)
            return
        }
        view.agentRow(row([ThemePageStyle.caption(L10n.t(.wsLocal)), NSView(), reload]))
        view.agentRow(notice)
        guard settings != nil else { return }
        let folders = agentColumn()
        folders.spacing = 14
        for group in Folder.allCases {
            if group != .sources {
                let separator = NSBox()
                separator.boxType = .separator
                folders.agentRow(separator)
            }
            let custom = locations(group)
            let usesDefault = custom.isEmpty
            let paths = usesDefault ? [defaultPath(group)] : custom
            let heading = row([ThemePageStyle.sectionTitle(L10n.t(group.title))])
            if usesDefault {
                heading.addArrangedSubview(ThemePageStyle.caption(L10n.t(.wsDefault)))
            } else {
                if group != .output {
                    heading.addArrangedSubview(icon("plus.circle", .wsAdd, #selector(addFolder(_:)), tag: group.rawValue))
                }
                heading.addArrangedSubview(icon("arrow.uturn.backward", .wsRestore, #selector(restoreFolder(_:)), tag: group.rawValue))
            }
            let section = agentColumn()
            section.spacing = 6
            section.addArrangedSubview(heading)
            for (index, path) in paths.enumerated() {
                let tag = group.rawValue * 100 + index
                let field = pathButton(path, tag: tag)
                let folder = NSImageView(image: NSImage(systemSymbolName: "folder", accessibilityDescription: nil) ?? NSImage())
                folder.contentTintColor = Theme.Colors.textSecondary
                folder.widthAnchor.constraint(equalToConstant: 16).isActive = true
                let content = row([folder, field])
                content.spacing = 6
                content.distribution = .fill
                let box = NSBox()
                ThemePageStyle.styleCard(box)
                box.fillColor = Theme.Colors.pageBackground
                box.contentViewMargins = .zero
                content.edgeInsets = NSEdgeInsets(top: 0, left: 10, bottom: 0, right: 10)
                box.setContent(content, inset: 0)
                box.heightAnchor.constraint(greaterThanOrEqualToConstant: 34).isActive = true
                let choose = button(.wsChoose, #selector(chooseFolder(_:)), tag: tag)
                choose.toolTip = L10n.t(group.title)
                choose.widthAnchor.constraint(equalToConstant: max(64, choose.attributedTitle.size().width + 24)).isActive = true
                box.setContentHuggingPriority(.defaultLow, for: .horizontal)
                box.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
                let line = row([box])
                if paths.count > 1 {
                    line.addArrangedSubview(icon("minus.circle", .wsRemove, #selector(removeFolder(_:)), tag: tag))
                }
                line.addArrangedSubview(choose)
                choose.trailingAnchor.constraint(equalTo: line.trailingAnchor).isActive = true
                line.distribution = .fill
                section.agentRow(line)
            }
            folders.agentRow(section)
        }
        view.agentBox(folders)
    }

    private var libraryRoots: [String] {
        let custom = locations(.sources)
        return custom.isEmpty ? [defaultPath(.sources)] : custom
    }

    private func browse(index: Int? = nil, folders: [String]? = nil, highlight: String? = nil) {
        let nextRoot = index ?? rootIndex
        let nextPath = folders ?? subfolders
        performLocal("browse", ["index":nextRoot, "relative":nextPath.joined(separator: "/")]) { [weak self] data in
            guard let self else { return }
            self.rootIndex = nextRoot
            self.subfolders = nextPath
            self.entries = (data.entries ?? []).sorted {
                if $0.folder != $1.folder { return $0.folder }
                return $0.name.localizedStandardCompare($1.name) == .orderedAscending
            }
            self.listPage = (self.entries.firstIndex { $0.name == highlight } ?? 0) / self.pageSize
            self.renderLibrary()
        }
    }

    private func renderLibrary(previewURL: URL? = nil, data: WorkspaceResult? = nil) {
        clearEditor()
        reset(view)
        previewing = previewURL != nil
        pendingRefresh?.cancel()
        if !previewing && entries.contains(where: { $0.status == "pending" }) {
            let active = token
            let task = DispatchWorkItem { [weak self] in
                guard let self, self.token == active, self.view.window != nil, !self.busy, !self.previewing else { return }
                self.browse(highlight: self.entries.dropFirst(self.listPage * self.pageSize).first?.name)
            }
            pendingRefresh = task
            DispatchQueue.main.asyncAfter(deadline: .now() + 4, execute: task)
        }
        let header = row([])
        if previewing || !subfolders.isEmpty {
            header.addArrangedSubview(icon("chevron.left", .wsBack, #selector(libraryBack)))
        }
        let roots = libraryRoots
        let title = (roots[rootIndex] as NSString).abbreviatingWithTildeInPath
        let path = ([title] + subfolders).joined(separator: "/")
        if roots.count > 1 && subfolders.isEmpty && !previewing {
            let picker = NSPopUpButton()
            for (i, root) in roots.enumerated() {
                picker.addItem(withTitle: "\(i + 1)  " + (root as NSString).abbreviatingWithTildeInPath)
            }
            picker.selectItem(at: rootIndex)
            picker.target = self
            picker.action = #selector(selectLibrary(_:))
            picker.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            header.addArrangedSubview(picker)
        } else {
            let label = ThemePageStyle.caption(path)
            label.lineBreakMode = .byTruncatingMiddle
            label.maximumNumberOfLines = 1
            label.toolTip = path
            label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            header.addArrangedSubview(label)
        }
        header.addArrangedSubview(NSView())
        header.addArrangedSubview(icon("arrow.clockwise", .actionRefresh, #selector(refresh)))
        if !previewing {
            let upload = button(.wsUpload, #selector(uploadFile))
            upload.toolTip = Folder.sources.hint
            header.addArrangedSubview(upload)
        }
        view.agentRow(header)
        view.agentRow(notice)
        if let previewURL, let data {
            view.agentRow(editor)
            preview(previewURL, data)
            return
        }
        let toggle = NSButton(checkboxWithTitle: L10n.t(.kbEnable), target: self, action: #selector(toggleRetrieval(_:)))
        toggle.state = settings?.retrieval == true ? .on : .off
        toggle.toolTip = L10n.t(.kbNotice)
        let options = row([toggle, NSView(), icon("ellipsis", .kbScope, #selector(indexMenu(_:)))])
        view.agentRow(options)
        let list = agentColumn()
        list.spacing = 8
        if entries.isEmpty {
            let empty = ThemePageStyle.caption(L10n.t(.wsEmpty))
            empty.alignment = .center
            list.agentRow(empty)
        }
        let first = listPage * pageSize
        for i in first..<min(entries.count, first + pageSize) {
            if i > first {
                let divider = NSBox()
                divider.boxType = .separator
                list.agentRow(divider)
            }
            let item = entries[i]
            let name = NSButton(title: item.name, target: self, action: #selector(openEntry(_:)))
            name.tag = i
            name.isBordered = false
            name.alignment = .left
            name.font = .systemFont(ofSize: 13)
            name.contentTintColor = Theme.Colors.textPrimary
            name.toolTip = item.name
            name.cell?.lineBreakMode = .byTruncatingMiddle
            name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            name.setContentHuggingPriority(.defaultLow, for: .horizontal)
            let symbol = item.folder ? "folder" : "doc.text"
            let image = NSImageView(image: NSImage(systemSymbolName: symbol, accessibilityDescription: nil) ?? NSImage())
            image.contentTintColor = item.folder ? Theme.Colors.brand : Theme.Colors.textSecondary
            image.widthAnchor.constraint(equalToConstant: 18).isActive = true
            let line = row([image, name])
            if let status = item.status {
                let key: L10nKey
                switch status {
                case "ready": key = .kbReady
                case "failed": key = .kbFailed
                case "preview": key = .wsPreview
                default: key = .kbPending
                }
                let label = ThemePageStyle.caption(L10n.t(key))
                if status == "ready" { label.textColor = Theme.Colors.brand }
                if status == "failed" { label.textColor = .systemRed }
                line.addArrangedSubview(label)
            } else if !item.folder {
                line.addArrangedSubview(ThemePageStyle.caption(ByteCountFormatter.string(fromByteCount: item.size, countStyle: .file)))
            }
            let key: L10nKey = item.grant?.all == true ? .kbPrivate : (item.grant?.contacts.isEmpty == false ? .kbContacts : .kbLocal)
            let scope = NSButton(title: L10n.t(key), target: self, action: #selector(permissionMenu(_:)))
            scope.image = NSImage(systemSymbolName: "chevron.down", accessibilityDescription: nil)?.withSymbolConfiguration(.init(pointSize: 9, weight: .medium))
            scope.imagePosition = .imageTrailing
            scope.tag = i
            scope.isBordered = false
            scope.font = .systemFont(ofSize: 12)
            scope.contentTintColor = key == .kbLocal ? Theme.Colors.textSecondary : Theme.Colors.brand
            scope.toolTip = L10n.t(.kbScope)
            line.addArrangedSubview(scope)
            let open = icon(item.folder ? "chevron.right" : "eye", item.folder ? .wsOpen : .wsPreview, #selector(openEntry(_:)), tag: i)
            line.addArrangedSubview(open)
            line.distribution = .fill
            line.heightAnchor.constraint(equalToConstant: 26).isActive = true
            list.agentRow(line)
        }
        view.agentBox(list)
        if entries.count > pageSize {
            let prev = icon("chevron.left", .wsPrevious, #selector(movePage(_:)), tag: -1)
            let next = icon("chevron.right", .wsNext, #selector(movePage(_:)), tag: 1)
            prev.isEnabled = listPage > 0
            next.isEnabled = first + pageSize < entries.count
            let count = ThemePageStyle.caption("\(listPage + 1) / \((entries.count + pageSize - 1) / pageSize)")
            view.agentRow(row([NSView(), prev, count, next]))
        }
    }

    private func saveAccess(_ args: [String: Any]) {
        performLocal("library", args) { [weak self] data in
            guard let self else { return }
            self.settings = data
            self.didChangePolicy?()
            self.browse()
        }
    }

    private func confirmKnowledge(_ title: String) -> Bool {
        let active = token
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = L10n.t(.kbNotice)
        alert.addButton(withTitle: L10n.t(.actionConfirm))
        alert.addButton(withTitle: L10n.t(.cancel))
        return alert.runModal() == .alertFirstButtonReturn && token == active
    }

    @objc private func toggleRetrieval(_ sender: NSButton) {
        let enabled = sender.state == .on
        sender.state = enabled ? .off : .on
        guard !busy, !enabled || confirmKnowledge(L10n.t(.kbEnable)) else { return }
        saveAccess(["enabled":enabled])
    }

    @objc private func indexMenu(_ sender: NSButton) {
        let menu = NSMenu()
        menu.addItem(withTitle: L10n.t(.kbSync), action: #selector(syncLibrary), keyEquivalent: "").target = self
        menu.addItem(withTitle: L10n.t(.kbReset), action: #selector(clearAccess), keyEquivalent: "").target = self
        menu.popUp(positioning: nil, at: NSPoint(x:0,y:sender.bounds.height), in:sender)
    }

    @objc private func clearAccess() {
        let alert = NSAlert()
        alert.messageText = L10n.t(.kbReset)
        alert.addButton(withTitle: L10n.t(.actionConfirm))
        alert.addButton(withTitle: L10n.t(.cancel))
        let active = token
        if alert.runModal() == .alertFirstButtonReturn && token == active { saveAccess(["reset":true]) }
    }

    @objc private func syncLibrary() {
        performLocal("sync", ["force":true]) { [weak self] _ in self?.browse() }
    }

    @objc private func permissionMenu(_ sender: NSButton) {
        guard !busy, entries.indices.contains(sender.tag) else { return }
        let entry = entries[sender.tag]
        let menu = NSMenu()
        func option(_ menu: NSMenu, _ label: String, _ value: String, _ chosen: Bool) {
            let item = menu.addItem(withTitle: label, action: #selector(changeAccess(_:)), keyEquivalent: "")
            item.target = self
            item.tag = sender.tag
            item.representedObject = value
            item.state = chosen ? .on : .off
        }
        option(menu, L10n.t(.kbLocal), "local", entry.grant?.all != true && entry.grant?.contacts.isEmpty != false)
        option(menu, L10n.t(.kbPrivate), "private", entry.grant?.all == true)
        if !contacts.isEmpty {
            let chats = NSMenu()
            for c in contacts {
                let label = (c.chatKind == "group" ? "群 · " : "") + c.displayName
                option(chats, label, "contact:" + c.contactId, entry.grant?.contacts.contains(c.contactId) == true)
            }
            menu.addItem(withTitle: L10n.t(.kbContacts), action: nil, keyEquivalent: "").submenu = chats
        }
        if entry.explicit == true {
            menu.addItem(.separator())
            option(menu, L10n.t(.kbInherit), "inherit", false)
        }
        menu.popUp(positioning: nil, at: NSPoint(x:0,y:sender.bounds.height), in:sender)
    }

    @objc private func changeAccess(_ sender: NSMenuItem) {
        guard !busy, entries.indices.contains(sender.tag), let action = sender.representedObject as? String else { return }
        let entry = entries[sender.tag]
        let name = (subfolders + [entry.name]).joined(separator: "/")
        var grant: Any = [String:Any]()
        var confirm = true
        if action == "inherit" {
            grant = NSNull()
        } else if action == "private" {
            grant = ["private":true]
        } else if action.hasPrefix("contact:") {
            let id = String(action.dropFirst("contact:".count))
            var ids = entry.grant?.contacts ?? []
            if ids.contains(id) { ids.removeAll { $0 == id }; confirm = false }
            else { ids.append(id) }
            grant = ["contacts":ids]
        } else { confirm = false }
        guard !confirm || confirmKnowledge(entry.name + " · " + sender.title) else { return }
        saveAccess(["index":rootIndex,"name":name,"grant":grant])
    }

    @objc private func selectLibrary(_ sender: NSPopUpButton) {
        let index = sender.indexOfSelectedItem
        sender.selectItem(at: rootIndex)
        if libraryRoots.indices.contains(index) { browse(index: index, folders: []) }
    }

    @objc private func movePage(_ sender: NSButton) {
        guard !busy, entries.indices.contains((listPage + sender.tag) * pageSize) else { return }
        listPage += sender.tag
        renderLibrary()
    }

    @objc private func libraryBack() {
        guard !busy else { return }
        if previewing { renderLibrary() }
        else { browse(folders: Array(subfolders.dropLast()), highlight: subfolders.last) }
    }

    @objc private func openEntry(_ sender: NSButton) {
        guard !busy, entries.indices.contains(sender.tag) else { return }
        let item = entries[sender.tag]
        if item.folder { browse(folders: subfolders + [item.name]); return }
        let root = URL(fileURLWithPath: libraryRoots[rootIndex], isDirectory: true)
        let url = (subfolders + [item.name]).reduce(root) { $0.appendingPathComponent($1) }
        performLocal("preview", ["path":url.path, "index":rootIndex]) { [weak self] data in
            self?.renderLibrary(previewURL: url, data: data)
        }
    }

    @objc private func uploadFile() {
        guard !busy, page == .knowledge, view.window != nil else { return }
        let panel = NSOpenPanel()
        panel.allowedContentTypes = Self.sourceTypes.compactMap { UTType(filenameExtension: $0) }
        panel.resolvesAliases = false
        panel.message = L10n.t(.wsUpload)
        let active = token
        guard let url = pick(panel).first, token == active else { return }
        let args: [String: Any] = ["path":url.path, "index":rootIndex, "relative":subfolders.joined(separator: "/")]
        performLocal("upload", args) { [weak self] _ in self?.browse(highlight: url.lastPathComponent) }
    }

    private enum Folder: Int, CaseIterable {
        case sources, templates, output
        var title: L10nKey { [.wsSources, .wsTemplates, .wsOutput][rawValue] }
        var action: L10nKey { [.wsPreview, .wsUse, .wsOrder][rawValue] }
        var key: String { ["sources", "templates", "output"][rawValue] }
        var hint: String {
            switch self {
            case .sources: return AgentWorkspace.sourceTypes.joined(separator: " · ").uppercased()
            case .templates: return "XLSX · DOCX · TXT · MD\n" + L10n.t(.wsPlaceholder)
            case .output: return "XLSX · CSV · TSV"
            }
        }
    }

    private func locations(_ group: Folder) -> [String] {
        switch group {
        case .sources: return settings?.sources ?? []
        case .templates: return settings?.templates ?? []
        case .output: return settings?.output.map { [$0] } ?? []
        }
    }

    private func defaultPath(_ group: Folder) -> String {
        guard let defaults = settings?.defaults else { return "" }
        switch group {
        case .sources: return defaults.sources
        case .templates: return defaults.templates
        case .output: return defaults.output
        }
    }

    private func update(_ group: Folder, _ paths: [String]) {
        guard let settings else { return }
        var args: [String: Any] = ["sources": settings.sources ?? [], "templates": settings.templates ?? []]
        args["output"] = settings.output
        switch group {
        case .sources: args["sources"] = paths
        case .templates: args["templates"] = paths
        case .output: args["output"] = paths.first
        }
        performLocal("save", args) { [weak self] saved in
            guard let self else { return }
            self.settings = saved
            self.render()
        }
    }

    @objc private func openFolder(_ sender: NSButton) {
        guard let group = Folder(rawValue: sender.tag / 100) else { return }
        performLocal("folder", ["group": group.key, "index": sender.tag % 100]) { [weak self] result in
            guard let path = result.path else { return }
            if !NSWorkspace.shared.open(URL(fileURLWithPath: path, isDirectory: true)) {
                self?.warn(L10n.t(.wsError))
            }
        }
    }

    @objc private func restoreFolder(_ sender: NSButton) {
        guard let group = Folder(rawValue: sender.tag) else { return }
        update(group, [])
    }

    @objc private func addFolder(_ sender: NSButton) {
        guard let group = Folder(rawValue: sender.tag) else { return }
        selectFolder(group, replacing: nil)
    }

    @objc private func chooseFolder(_ sender: NSButton) {
        guard let group = Folder(rawValue: sender.tag / 100) else { return }
        selectFolder(group, replacing: sender.tag % 100)
    }

    private func selectFolder(_ group: Folder, replacing index: Int?) {
        guard !busy, settings != nil else { return }
        let panel = NSOpenPanel()
        panel.message = L10n.t(group.title) + " · " + L10n.t(.wsPickFolder)
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = group != .output
        var list = locations(group)
        if let index, list.indices.contains(index) {
            panel.directoryURL = URL(fileURLWithPath: list[index])
        } else if group == .output {
            panel.directoryURL = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first
        }
        let active = token
        let urls = pick(panel)
        guard !urls.isEmpty, active == token else { return }
        if let index, list.indices.contains(index) { list.remove(at: index) }
        let position = min(index ?? list.count, list.count)
        var added = [String]()
        for url in urls where !list.contains(url.path) && !added.contains(url.path) { added.append(url.path) }
        list.insert(contentsOf: added, at: position)
        update(group, list)
    }

    @objc private func removeFolder(_ sender: NSButton) {
        guard !busy, let group = Folder(rawValue: sender.tag / 100) else { return }
        var list = locations(group)
        guard list.indices.contains(sender.tag % 100) else { return }
        list.remove(at: sender.tag % 100)
        update(group, list)
    }

    @objc private func start(_ sender: NSButton) {
        guard let group = Folder(rawValue: sender.tag) else { return }
        run(group)
    }

    private func run(_ group: Folder) {
        guard page == .files, !busy, settings != nil else { return }
        if group == .output { newOrder(); return }
        performLocal("folder", ["group": group.key]) { [weak self] result in
            guard let path = result.path else { return }
            self?.pickFile(group, path: path)
        }
    }

    private func pickFile(_ group: Folder, path: String) {
        guard page == .files, view.window != nil else { return }
        let panel = NSOpenPanel()
        panel.directoryURL = URL(fileURLWithPath: path)
        panel.allowedContentTypes = (group == .sources ? Self.sourceTypes : Self.templateTypes).compactMap { UTType(filenameExtension: $0) }
        panel.message = group.hint
        panel.resolvesAliases = false
        let active = token
        guard let url = pick(panel).first, active == token else { return }
        clearEditor()
        performLocal(group == .sources ? "preview" : "inspect", ["path": url.path]) { [weak self] data in
            guard let self else { return }
            if group == .sources { self.preview(url, data) }
            else { self.form(url, data) }
        }
    }

    private func preview(_ url: URL, _ data: WorkspaceResult) {
        let content: NSView
        if let text = data.text {
            let scroll = NSTextView.scrollableTextView()
            if let field = scroll.documentView as? NSTextView {
                field.isEditable = false
                field.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
                field.string = text
            }
            content = scroll
        } else if let bytes = data.binary, url.pathExtension.lowercased() == "pdf",
                  let doc = PDFDocument(data: bytes), !doc.isLocked {
            let pdf = PDFView()
            pdf.document = doc
            pdf.autoScales = true
            content = pdf
        } else if let bytes = data.binary, let image = NSImage(data: bytes) {
            let imageView = NSImageView(image: image)
            imageView.imageScaling = .scaleProportionallyUpOrDown
            content = imageView
        } else { warn(L10n.t(.wsFormat)); return }
        content.heightAnchor.constraint(equalToConstant: 320).isActive = true
        editor.agentRow(ThemePageStyle.sectionTitle(url.lastPathComponent))
        editor.agentRow(content)
        editor.isHidden = false
        view.layoutSubtreeIfNeeded()
        content.scrollToVisible(content.bounds)
    }

    private func form(_ url: URL, _ data: WorkspaceResult) {
        guard let digest = data.digest, let fields = data.fields else { return }
        template = (url, digest)
        let box = agentColumn()
        box.agentRow(ThemePageStyle.sectionTitle(url.lastPathComponent))
        for name in fields {
            let field = NSTextField()
            inputs[name] = field
            field.setAccessibilityLabel(name)
            let label = ThemePageStyle.body(name)
            label.widthAnchor.constraint(equalToConstant: 120).isActive = true
            label.lineBreakMode = .byTruncatingTail
            label.toolTip = name
            box.agentRow(row([label, agentInput(field)]))
        }
        box.agentRow(row([NSView(), button(.wsGenerate, #selector(generate))]))
        editor.agentBox(box)
        editor.isHidden = false
        view.layoutSubtreeIfNeeded()
        if let first = fields.first, let input = inputs[first] {
            input.scrollToVisible(input.bounds)
            view.window?.makeFirstResponder(input)
        }
    }

    private func newOrder() {
        guard !busy else { return }
        clearEditor()
        let box = agentColumn()
        box.agentRow(row([ThemePageStyle.sectionTitle(L10n.t(.wsOrder)), NSView(), format]))
        box.agentRow(ThemePageStyle.caption(L10n.t(.wsHint)))
        let scroll = NSScrollView()
        scroll.documentView = table
        scroll.hasVerticalScroller = true
        table.isVerticallyResizable = true
        table.autoresizingMask = [.width]
        table.textContainer?.widthTracksTextView = true
        scroll.heightAnchor.constraint(equalToConstant: 150).isActive = true
        box.agentRow(agentInput(scroll))
        box.agentRow(row([NSView(), button(.wsGenerate, #selector(generate))]))
        editor.agentBox(box)
        editor.isHidden = false
        view.layoutSubtreeIfNeeded()
        editor.scrollToVisible(editor.bounds)
        view.window?.makeFirstResponder(table)
    }

    @objc private func generate() {
        guard !busy else { return }
        reset(result)
        generated = nil
        result.isHidden = true
        if let template {
            performLocal("fill", ["path":template.url.path, "digest":template.digest,
                                  "values":inputs.mapValues { $0.stringValue }], done: showPath)
        } else {
            performLocal("order", ["table":table.string, "format":format.label(forSegment: max(0, format.selectedSegment))?.lowercased() ?? "xlsx"], done: showPath)
        }
    }

    private func showPath(_ data: WorkspaceResult) {
        guard let path = data.path else { return }
        generated = URL(fileURLWithPath: path)
        let link = NSButton(title: path, target: self, action: #selector(reveal))
        link.attributedTitle = NSAttributedString(string: (path as NSString).abbreviatingWithTildeInPath, attributes: [
            .foregroundColor: Theme.Colors.brand, .font: NSFont.systemFont(ofSize: 13),
            .underlineStyle: NSUnderlineStyle.single.rawValue
        ])
        link.setAccessibilityLabel(path)
        link.isBordered = false
        link.alignment = .left
        link.contentTintColor = Theme.Colors.brand
        link.cell?.lineBreakMode = .byTruncatingMiddle
        link.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        link.toolTip = L10n.t(.wsReveal) + "\n" + path
        result.agentRow(row([link, icon("folder", .wsReveal, #selector(reveal))]))
        result.isHidden = false
        view.layoutSubtreeIfNeeded()
        link.scrollToVisible(link.bounds)
    }

    @objc private func reveal() {
        if let generated { NSWorkspace.shared.activateFileViewerSelecting([generated]) }
    }
}
