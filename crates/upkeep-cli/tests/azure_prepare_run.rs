//! Fixed-run preparation refuses incomplete or stale plans before publishing evidence.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn incomplete_stale_and_failed_preparation_publish_no_run() {
    let checkout = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let root = checkout.path();
    fs::create_dir(root.join(".upkeep")).unwrap();
    fs::write(root.join(".upkeep/azure.json"), json!({"organization":"example", "project_id":"00000000-0000-4000-8000-000000000001", "repository_id":"00000000-0000-4000-8000-000000000002", "branch":"main"}).to_string()).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"demo","dependencies":{"widget":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(root.join("package-lock.json"), json!({"lockfileVersion":3,"packages":{"":{"name":"demo","dependencies":{"widget":"1.0.0"}},"node_modules/widget":{"version":"1.0.0"}}}).to_string()).unwrap();
    for args in [
        &["init", "--quiet"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "seed",
        ],
    ] {
        assert!(
            Command::new("git")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let plan = cargo_bin_cmd!("upkeep").current_dir(root).args(["plan", "--stdin", "--format", "json"]).write_stdin(json!({"npm":{"widget":{"name":"widget","versions":{"1.0.1":{}},"time":{"1.0.1":"2024-01-01T00:00:00Z"}}}}).to_string()).assert().success();
    let mut report: Value = serde_json::from_slice(&plan.get_output().stdout).unwrap();
    let saved = operator.path().join("plan.json");
    let output = operator.path().join("artifact");
    let invoke = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .arg("azure-prepare-run")
            .arg("--plan")
            .arg(&saved)
            .args([
                "--creation-budget",
                "1",
                "--resolver-image",
                "invalid",
                "--resolver-cache",
            ])
            .arg(operator.path())
            .arg("--output")
            .arg(&output)
            .assert()
            .code(5)
    };
    report["complete"] = false.into();
    fs::write(&saved, report.to_string()).unwrap();
    assert!(String::from_utf8_lossy(&invoke().get_output().stderr).contains("complete plan"));
    assert!(!output.exists());
    report["complete"] = true.into();
    fs::write(&saved, report.to_string()).unwrap();
    fs::write(root.join("package-lock.json"), "changed").unwrap();
    assert!(String::from_utf8_lossy(&invoke().get_output().stderr).contains("plan input changed"));
    assert!(!output.exists());
    assert!(
        Command::new("git")
            .current_dir(root)
            .args(["checkout", "--", "package-lock.json"])
            .status()
            .unwrap()
            .success()
    );
    invoke();
    assert!(!output.join("run.json").exists());
    let target_file = root.join(".upkeep/azure.json");
    let original_target = fs::read(&target_file).unwrap();
    let mut other_target: Value = serde_json::from_slice(&original_target).unwrap();
    other_target["branch"] = "other".into();
    fs::write(&target_file, other_target.to_string()).unwrap();
    assert!(
        String::from_utf8_lossy(&invoke().get_output().stderr).contains("requires the main branch")
    );
    fs::write(&target_file, original_target).unwrap();
    let mut many = report.clone();
    let original = report["entries"][0].clone();
    many["entries"] = (0..11)
        .map(|i| {
            let mut entry = original.clone();
            entry["declaration"]["name"] = format!("widget-{i}").into();
            entry
        })
        .collect::<Vec<_>>()
        .into();
    fs::write(&saved, many.to_string()).unwrap();
    assert!(
        String::from_utf8_lossy(&invoke().get_output().stderr).contains("exceeds 10 candidates")
    );
    assert!(!output.exists());
    let mut advisory = report.clone();
    advisory["advisory_assessment"] = json!({"complete": true, "report_sha256": "a".repeat(64)});
    advisory["entries"][0]["reported_fix_for"] = json!(["CVE-2024-1234"]);
    fs::write(&saved, advisory.to_string()).unwrap();
    assert!(
        String::from_utf8_lossy(&invoke().get_output().stderr).contains("requires --scanner-image")
    );
    let advisory_invoke = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .arg("azure-prepare-run")
            .arg("--plan")
            .arg(&saved)
            .args([
                "--creation-budget",
                "1",
                "--resolver-image",
                "invalid",
                "--scanner-image",
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "--resolver-cache",
            ])
            .arg(operator.path())
            .arg("--output")
            .arg(&output)
            .assert()
            .code(5)
    };
    let mut multiple = advisory.clone();
    let mut second = multiple["entries"][0].clone();
    second["target"] = "1.0.2".into();
    multiple["entries"].as_array_mut().unwrap().push(second);
    for grouped in [false, true] {
        if grouped {
            for entry in multiple["entries"].as_array_mut().unwrap() {
                entry["matched_groups"] = json!(["security"]);
            }
        }
        fs::write(&saved, multiple.to_string()).unwrap();
        assert!(
            String::from_utf8_lossy(&advisory_invoke().get_output().stderr)
                .contains("multiple proposed targets")
        );
        assert!(!output.exists());
    }
    advisory["entries"][0]["reported_fix_for"] = json!([]);
    fs::write(&saved, advisory.to_string()).unwrap();
    assert!(
        String::from_utf8_lossy(&advisory_invoke().get_output().stderr)
            .contains("lacks remediation evidence")
    );
    advisory["entries"] = json!([]);
    fs::write(&saved, advisory.to_string()).unwrap();
    advisory["advisory_assessment"]["complete"] = false.into();
    fs::write(&saved, advisory.to_string()).unwrap();
    assert!(
        String::from_utf8_lossy(&advisory_invoke().get_output().stderr)
            .contains("complete advisory plan")
    );
    assert!(!output.exists());
    advisory["advisory_assessment"]["complete"] = true.into();
    fs::write(&saved, advisory.to_string()).unwrap();
    let invalid = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .arg("azure-prepare-run")
        .arg("--plan")
        .arg(&saved)
        .args([
            "--creation-budget",
            "0",
            "--resolver-image",
            "unused",
            "--scanner-image",
            "invalid",
            "--resolver-cache",
        ])
        .arg(operator.path())
        .arg("--output")
        .arg(&output)
        .assert()
        .code(5);
    assert!(
        String::from_utf8_lossy(&invalid.get_output().stderr).contains("immutable sha256 image ID")
    );
    assert!(!output.exists());
    cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .arg("azure-prepare-run")
        .arg("--plan")
        .arg(&saved)
        .args([
            "--creation-budget",
            "0",
            "--resolver-image",
            "unused",
            "--scanner-image",
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--resolver-cache",
        ])
        .arg(operator.path())
        .arg("--output")
        .arg(&output)
        .assert()
        .success();
    let empty: Value = serde_json::from_slice(&fs::read(output.join("run.json")).unwrap()).unwrap();
    assert_eq!(empty["candidates"], json!([]));
    fs::remove_dir_all(&output).unwrap();
    report["entries"] = json!([]);
    fs::write(&saved, json!({"plan":report}).to_string()).unwrap();
    cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .arg("azure-prepare-run")
        .arg("--plan")
        .arg(&saved)
        .args([
            "--creation-budget",
            "0",
            "--resolver-image",
            "unused",
            "--resolver-cache",
        ])
        .arg(operator.path())
        .arg("--output")
        .arg(&output)
        .assert()
        .success();
    let run: Value = serde_json::from_slice(&fs::read(output.join("run.json")).unwrap()).unwrap();
    assert_eq!(run["target"], "/workspace/.upkeep/azure.json");
    assert_eq!(run["path"], "/workspace");
    assert_eq!(run["candidates"], json!([]));
}
