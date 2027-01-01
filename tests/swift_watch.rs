#![cfg(target_os = "macos")]

use std::process::Command;

fn swift_fixture(name: &str, sources: &[&str]) {
    let dir = std::env::temp_dir().join(format!("wbot-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let bin = dir.join(name);
    let built = Command::new("swiftc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("-parse-as-library")
        .args(sources)
        .arg(format!("tests/{name}.swift"))
        .arg("-o")
        .arg(&bin)
        .status()
        .unwrap();
    assert!(built.success());
    let status = Command::new(&bin).status().unwrap();
    std::fs::remove_file(bin).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert!(status.success());
}

#[test]
fn watch_ignores_drafts_and_coalesces_unchanged_frames() {
    swift_fixture("message_watch", &["native/bot/MessageWatch.swift"]);
}

#[test]
fn list_theme_requires_consensus_at_both_scales() {
    swift_fixture(
        "list_theme",
        &[
            "native/common/Geometry.swift",
            "native/common/WechatLayout.swift",
            "native/eyes/Anchors.swift",
        ],
    );
}

#[test]
fn verified_quote_and_ocr_sequence() {
    swift_fixture("reply_evidence", &["native/common/ReplyEvidence.swift"]);
}
