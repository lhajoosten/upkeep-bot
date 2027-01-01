#![allow(clippy::unwrap_used)]
use super::*;
use serde_json::json;
use std::fs;

fn member() -> Member {
    serde_json::from_value(json!({
 "declaration":{"manifest":"Cargo.toml","group":"dependencies/regex","name":"regex","ecosystem":"cargo","requirement":"=1.5.4","constraint":"=1.5.4"},
 "baseline":"1.5.4","target":"1.5.5","category":"patch","lockfile":"Cargo.lock","lockfile_only":false
 })).unwrap()
}

fn fixture(dir: &Path) -> String {
    let cache = dir.join("registry/cache/index.crates.io-1949cf8c6b5b557f");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("regex-1.5.4.crate"), b"archive").unwrap();
    format!(
        r#"version=4
[[package]]
name="app"
version="0.1.0"
dependencies=["regex"]
[[package]]
name="regex"
version="1.5.4"
source="registry+https://github.com/rust-lang/crates.io-index"
checksum="{}"
"#,
        digest_bytes(b"archive")
    )
}

#[test]
fn rejects_ambiguous_or_untrusted_graphs() {
    let d = tempfile::tempdir().unwrap();
    let text = fixture(d.path());
    for bad in [
        text.replace("github.com", "example.com"),
        text.replace(&digest_bytes(b"archive"), &"a".repeat(64)),
        text.replace("[\"regex\"]", "[\"regex\",\"other\"]"),
        format!("{text}\n[[package]]\nname='regex'\nversion='1.5.4'\ndependencies=['regex']"),
    ] {
        fs::write(d.path().join("Cargo.lock"), bad).unwrap();
        assert!(graph(d.path(), d.path(), &member(), "1.5.4").is_err());
    }
}

#[test]
fn complete_report_and_shared_patch_are_required() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("Cargo.lock"), fixture(root)).unwrap();
    let m = member();
    let locked = graph(root, root, &m, "1.5.4").ok().unwrap();
    let path = root.join("report.json");
    let original = json!({"SchemaVersion":2,"ArtifactType":"filesystem","Results":[{
 "Target":"Cargo.lock","Class":"lang-pkgs","Type":"cargo","Packages":[{"Name":"app","Version":"0.1.0"},{"Name":"regex","Version":"1.5.4"}],
 "Vulnerabilities":[{"VulnerabilityID":"CVE-2022-24713","PkgName":"regex","InstalledVersion":"1.5.4","Severity":"HIGH","FixedVersion":"1.5.10, 1.5.5"}]}]});
    let write = |v: &serde_json::Value| fs::write(&path, v.to_string()).unwrap();
    write(&original);
    assert_eq!(candidate(&path, "1.5.4").ok().as_deref(), Some("1.5.5"));
    assert!(assess(&path, &locked, &m, false).is_ok());
    assert!(assess(&path, &locked, &m, true).is_err());
    for (pointer, value) in [
        ("/Packages", json!([])),
        ("/Packages/1/Name", json!("app")),
        ("/Type", json!("npm")),
        ("/Vulnerabilities", json!([])),
        ("/Vulnerabilities/0/InstalledVersion", json!("1.5.3")),
        ("/Vulnerabilities/0/PkgName", json!("app")),
        ("/Vulnerabilities/0/FixedVersion", json!("2.0.0")),
    ] {
        let mut broken = original.clone();
        *broken["Results"][0].pointer_mut(pointer).unwrap() = value;
        write(&broken);
        assert!(assess(&path, &locked, &m, false).is_err(), "{pointer}");
    }
    assert!(candidate(&path, "1.5.4").is_err());
    let mut clean = original;
    clean["Results"][0]["Vulnerabilities"] = json!([]);
    write(&clean);
    assert!(assess(&path, &locked, &m, true).is_ok());
}
