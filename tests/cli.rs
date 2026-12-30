use std::fs;
use std::process::Command;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_omadisk"))
}

#[test]
fn reports_sizes_above_four_gib_on_every_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large");
    let bytes = (1_u64 << 32) + 123;
    fs::File::create_new(&path).unwrap().set_len(bytes).unwrap();
    fs::hard_link(&path, dir.path().join("second name")).unwrap();
    fs::write(dir.path().join("small"), b"data").unwrap();
    let output = cli()
        .arg("scan")
        .arg(dir.path())
        .args(["--apparent", "--json", "--top", "1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["bytes"], bytes + 4);
    assert_eq!(report["hard_links_excluded"], 1);
    let children = report["children"].as_array().unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["bytes"], bytes);
    assert_eq!(children[0]["name"], "large");
    assert_eq!(path.metadata().unwrap().len(), bytes);
}

#[test]
fn control_characters_in_paths_are_escaped_in_terminal_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("folder\n\x1b[1m");
    let scan = || cli().arg("scan").arg(&path).output().unwrap();
    let missing = scan();
    assert!(!missing.status.success());
    assert!(!missing.stderr.contains(&0x1b));
    fs::create_dir(&path).unwrap();
    fs::write(path.join("name\n\x1b[0m"), b"test").unwrap();
    let found = scan();
    assert!(found.status.success());
    let text = String::from_utf8(found.stdout).unwrap();
    assert!(!text.contains('\x1b'));
    assert!(text.contains(r"folder\n") && text.contains(r"name\n"));
}
