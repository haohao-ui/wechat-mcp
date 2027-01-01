//! Pure geometry and wiring checks for the compact host window, its menu bar item,
//! and its docking to the right of WeChat.

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn has_swiftc() -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    Command::new("which")
        .arg("swiftc")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[test]
fn test_host_window_docking_geometry_and_controls() {
    if !has_swiftc() {
        eprintln!("swiftc not available, skipping test");
        return;
    }
    let root = repo_root();
    let out_dir = root.join("target").join("swift_test_bin");
    std::fs::create_dir_all(&out_dir).expect("create swift test output directory");
    let binary = out_dir.join("host_window_docking_selftest");
    let status = Command::new("swiftc")
        .arg("-O")
        .arg(root.join("native/bootstrap/WindowDocking.swift"))
        .arg(root.join("tests/host_window_docking_selftest/main.swift"))
        .arg("-o")
        .arg(&binary)
        .status()
        .expect("run swiftc for window docking selftest");
    assert!(
        status.success(),
        "window docking selftest failed to compile"
    );

    let output = Command::new(&binary)
        .output()
        .expect("run window docking selftest");
    assert!(
        output.status.success(),
        "window docking selftest failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let main =
        std::fs::read_to_string(root.join("native/bootstrap/main.swift")).expect("read main.swift");
    assert!(main.contains("HostWindowLayout.defaultContentSize"));
    assert!(main.contains("HostMenuBarController"));
    assert!(main.contains("windowDock?.stop()"));
    assert!(main.contains("installMenuBar()"));
    assert!(main.contains("dock.start()"));
    assert!(main.contains("HostWindowDockController(window: window)"));

    let shell = std::fs::read_to_string(root.join("native/bootstrap/Shell.swift"))
        .expect("read Shell.swift");
    assert!(shell.contains("HostWindowLayout.defaultContentSize"));

    let menu = std::fs::read_to_string(root.join("native/bootstrap/MenuBarController.swift"))
        .expect("read MenuBarController.swift");
    assert!(menu.contains("NSStatusBar.system.statusItem"));
    assert!(menu.contains(".rightMouseUp"));
    assert!(menu.contains("statusItem.menu = menu"));
    assert!(menu.contains("menuWillOpen"));
}
