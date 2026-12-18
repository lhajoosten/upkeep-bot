//! Cargo inventory reads workspace and lock identity without running Cargo.
use std::{fs, path::Path};
use upkeep_managers::{CargoError, cargo_inventory};

fn fixture(root: &Path) -> std::io::Result<()> {
    fs::create_dir_all(root.join("workspace/member"))?;
    fs::create_dir_all(root.join("external"))?;
    fs::write(
        root.join("workspace/Cargo.toml"),
        r#"[workspace]
members = ["member"]
resolver = "3"
[workspace.package]
version = "1.0.0"
[workspace.dependencies]
renamed = { package = "widget", version = "=1.2.3", features = ["some"] }
"#,
    )?;
    fs::write(
        root.join("workspace/member/Cargo.toml"),
        r#"[package]
name = "member"
version.workspace = true
[dependencies]
renamed.workspace = true
external = { path = "../../external" }
"#,
    )?;
    fs::write(
        root.join("external/Cargo.toml"),
        r#"[package]
name = "external"
version = "1.0.0"
[dependencies]
widget = "1"
unused = { version = "1", optional = true }
[dev-dependencies]
only_dev = "1"
"#,
    )?;
    fs::write(
        root.join("workspace/Cargo.lock"),
        format!(
            r#"version = 4
[[package]]
name = "member"
version = "1.0.0"
dependencies = ["widget", "external"]
[[package]]
name = "external"
version = "1.0.0"
dependencies = ["widget"]
[[package]]
name = "widget"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{}"
"#,
            "a".repeat(64)
        ),
    )
}

#[test]
fn binds_workspace_owner_alias_and_external_path_dependency()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    fixture(root.path())?;
    let inventory = cargo_inventory(root.path(), Path::new("workspace"))?;
    assert_eq!(inventory.manifests.len(), 3);
    assert_eq!(inventory.dependencies.len(), 2);
    let renamed = inventory
        .dependencies
        .iter()
        .find(|dep| dep.alias == "renamed")
        .ok_or("missing inherited declaration")?;
    assert_eq!(renamed.manifest, Path::new("workspace/Cargo.toml"));
    assert_eq!(renamed.group, ["workspace", "dependencies"]);
    assert_eq!(renamed.name, "widget");
    assert_eq!(renamed.version, "1.2.3");
    assert_eq!(renamed.requirement, "=1.2.3");
    assert_eq!(inventory.input_sha256.len(), 4);
    Ok(())
}

#[test]
fn rejects_unapproved_transitive_origin_and_missing_required_edge()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    fixture(root.path())?;
    let lock = root.path().join("workspace/Cargo.lock");
    let original = fs::read_to_string(&lock)?;
    fs::write(
        &lock,
        original.replace(
            "registry+https://github.com/rust-lang/crates.io-index",
            "registry+https://unapproved.invalid/index",
        ),
    )?;
    assert_eq!(
        cargo_inventory(root.path(), Path::new("workspace")).err(),
        Some(CargoError::Lock)
    );
    fs::write(
        &lock,
        original.replace(
            "dependencies = [\"widget\", \"external\"]",
            "dependencies = [\"external\"]",
        ),
    )?;
    assert_eq!(
        cargo_inventory(root.path(), Path::new("workspace")).err(),
        Some(CargoError::Lock)
    );
    Ok(())
}

#[test]
fn binds_exact_ancestor_rust_toolchain_to_inventory() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    fixture(root.path())?;
    let toolchain = root.path().join("rust-toolchain.toml");
    fs::write(&toolchain, "[toolchain]\nchannel = \"1.100.0\"\n")?;
    let inventory = cargo_inventory(root.path(), Path::new("workspace"))?;
    assert_eq!(inventory.toolchain.as_deref(), Some("1.100.0"));
    assert!(
        inventory
            .input_sha256
            .contains_key(Path::new("rust-toolchain.toml"))
    );
    fs::write(&toolchain, "[toolchain]\nchannel = \"nightly\"\n")?;
    assert_eq!(
        cargo_inventory(root.path(), Path::new("workspace")).err(),
        Some(CargoError::Manifest)
    );
    Ok(())
}
