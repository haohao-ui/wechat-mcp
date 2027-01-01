#!/bin/bash
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -f "$tmp/main.swift" "$tmp/panels"; rmdir "$tmp"' EXIT
cat > "$tmp/main.swift" <<'SWIFT'
import AppKit
func elements(_ v:NSView)->[NSView] { [v] + v.subviews.flatMap(elements) }
func checkPanels() {
    _ = NSApplication.shared
    let client = BrainClient(configPath:"/dev/null")
    let learn = SalesLearningPanel(client:client)
    learn.applyFixture(status:LearningStatus())
    let views = elements(learn.view)
    for id in ["learning.teach","learning.candidates","learning.learned"] {
        precondition(views.contains { $0.identifier?.rawValue == id && !$0.isHiddenOrHasHiddenAncestor }, id)
    }
    let settings = views.first { $0.identifier?.rawValue == "learning.overview" }!
    precondition(settings.isHiddenOrHasHiddenAncestor)
    let toggle = views.compactMap { $0 as? NSButton }.first { $0.title == "学习设置与历史" }!
    toggle.performClick(nil)
    precondition(!settings.isHiddenOrHasHiddenAncestor)
    let memories = FriendMemoryPanel(client:client)
    var a = FriendMemoryFriend(contactId:"a",displayName:"123",memoryCount:0)
    var b = FriendMemoryFriend(contactId:"b",displayName:"同名",memoryCount:1)
    a.recent = 1234567890
    b.recent = 1234567891
    b.searchNames = "小张"
    memories.applyFixture(list:FriendMemoryListPayload(accountId:"one",roleId:"role",friends:[a,b]),detail:nil)
    let search = elements(memories.view).compactMap { $0 as? NSSearchField }.first!
    search.stringValue = "小张"
    memories.controlTextDidChange(Notification(name:NSControl.textDidChangeNotification,object:search))
    let ids = elements(memories.view).compactMap { $0.identifier?.rawValue }
    precondition(ids.contains("memory.friend.b") && !ids.contains("memory.friend.a"))
    print("Learning and memory panel fixtures passed")
}
checkPanels()
exit(0)
SWIFT
cat native/bootstrap/main.swift >> "$tmp/main.swift"
swiftc -target "$(uname -m)-apple-macos12" $(find native/bootstrap -maxdepth 1 -name '*.swift' ! -name main.swift) native/eyes/Screens.swift "$tmp/main.swift" -o "$tmp/panels"
"$tmp/panels"
