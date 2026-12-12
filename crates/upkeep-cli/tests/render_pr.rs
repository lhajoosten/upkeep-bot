//! Verify deterministic, inert Markdown for a trusted preparation report.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::fs;

#[test]
fn single_update_renders_scope_and_escapes_untrusted_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let patch = b"verified patch fixture\n";
    let hash = ring::digest::digest(&ring::digest::SHA256, patch)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::write(root.join("patch"), patch).unwrap();
    let report = json!({
        "schema_version":1,"base_revision":"1".repeat(40),"patch_sha256":hash,"resolver_image":format!("sha256:{}","2".repeat(64)),
        "update_group":null,"updates":[{
            "declaration":{"ecosystem":"python","manifest":"[link](https://x)/<img>/pyproject.toml","name":"widget","group":"project","requirement":"widget==1.0.0","constraint":"==1.0.0"},
            "baseline":"1.0.0","target":"1.1.0","category":"minor","release_notes":"https://example.org/changes",
            "lockfile":"[link](https://x)/<img>/uv.lock","lockfile_only":false
        }]
    });
    fs::write(root.join("report"), report.to_string()).unwrap();
    let run = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args(["render-pr", "--report", "report", "--patch", "patch"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    let first = run();
    assert_eq!(first, run());
    let result: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(
        result["title"],
        "chore(deps): Update widget from 1.0.0 to 1.1.0"
    );
    let body = result["body"].as_str().unwrap();
    assert!(body.contains("[Release notes](<https://example.org/changes>)"));
    assert!(body.contains("manifest and lockfile"));
    assert!(body.contains("Check new defaults"));
    assert!(body.contains("No advisory scan evidence was supplied."));
    assert!(body.contains("The patch matches SHA-256"));
    assert!(!body.contains("Offline resolution verified"));
    assert!(!body.contains("<img>") && !body.contains("[link]"));
    assert!(body.contains("&#60;img&#62;"));
    let mut security_report = report;
    security_report["security"] = json!({
        "scanner_image":format!("sha256:{}","3".repeat(64)), "planning_report_sha256":"4".repeat(64),
        "before_sha256":"5".repeat(64), "after_sha256":"6".repeat(64),
        "checks":[{"package":"widget","lockfile":"uv.lock","baseline":"1.0.0","target":"1.1.0",
                   "cleared":["TEST-1"],"remaining":["TEST-2"]}],
        "unresolved_findings":[{"package":"inner","version":"2.0.0","lockfile":"uv.lock","location":"inner==2.0.0","advisory":"TEST-TRANSITIVE","severity":"CRITICAL"}]
    });
    fs::write(root.join("report"), security_report.to_string()).unwrap();
    fs::write(
        root.join("template"),
        r#"{"title":"Review","body":"Custom review instructions"}"#,
    )
    .unwrap();
    let custom = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .args([
            "render-pr",
            "--report",
            "report",
            "--patch",
            "patch",
            "--template",
            "template",
        ])
        .assert()
        .success();
    let rendered: Value = serde_json::from_slice(&custom.get_output().stdout).unwrap();
    let body = rendered["body"].as_str().unwrap();
    assert!(body.starts_with("Custom review instructions"));
    assert!(body.contains("cleared <code>TEST&#45;1</code>"));
    assert!(body.contains("Remaining for this package: <code>TEST&#45;2</code>"));
    assert!(body.contains(&"6".repeat(64)));
    assert!(body.contains("Post-scan unresolved findings: 1"));
    assert!(body.contains("TEST&#45;TRANSITIVE"));
    assert!(body.contains("CRITICAL"));
}

#[test]
fn full_render_limit_includes_literal_suffix_and_appended_advisory_context() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let patch = b"review fixture";
    let digest = ring::digest::digest(&ring::digest::SHA256, patch);
    let hash: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    fs::write(path.join("patch"), patch).unwrap();
    let mut report = json!({
        "schema_version":1, "base_revision":"1".repeat(40),"patch_sha256":hash,"resolver_image":"fixture",
        "update_group":"x".repeat(1024*1024 - "Update dependency group ".len()),"updates":[{
            "declaration":{"ecosystem":"npm","manifest":"package.json","name":"tool","group":"dependencies","requirement":"1","constraint":"1"},
            "baseline":"1","target":"2","category":"major","release_notes":null,"lockfile":"package-lock.json","lockfile_only":false
        }]
    });
    let run = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(path)
            .args([
                "render-pr",
                "--report",
                "report",
                "--patch",
                "patch",
                "--template",
                "template",
            ])
            .output()
            .unwrap()
    };
    fs::write(path.join("report"), report.to_string()).unwrap();
    fs::write(
        path.join("template"),
        r#"{"title":"{{summary}}","body":"Review"}"#,
    )
    .unwrap();
    assert!(run().status.success());
    fs::write(
        path.join("template"),
        r#"{"title":"{{summary}}!","body":"Review"}"#,
    )
    .unwrap();
    let suffix = run();
    assert_eq!(suffix.status.code(), Some(5));
    assert!(suffix.stdout.is_empty());
    report["update_group"] = json!("tools");
    report["security"] = json!({"scanner_image":"scanner","planning_report_sha256":"1".repeat(64),
        "before_sha256":"2".repeat(64),"after_sha256":"3".repeat(64),
        "checks":[{"package":"tool","lockfile":"package-lock.json","baseline":"1","target":"2",
                   "cleared":["TEST-1"],"remaining":(0..10000).map(|i| format!("TEST-{i:05}-{}","X".repeat(85))).collect::<Vec<_>>() }]});
    fs::write(path.join("report"), report.to_string()).unwrap();
    let evidence = run();
    assert_eq!(evidence.status.code(), Some(5));
    assert!(evidence.stdout.is_empty());
    assert!(String::from_utf8_lossy(&evidence.stderr).contains("exceeds 1 MiB"));
}

#[test]
fn azure_budgets_whole_finding_rows_in_utf16_and_keeps_mandatory_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let hash = |bytes: &[u8]| -> String {
        ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let patch = b"patch";
    fs::write(root.join("patch"), patch).unwrap();
    let content = "changed";
    let file = json!({"before":"1".repeat(64),"after":hash(content.as_bytes()),"content":content});
    let findings: Vec<_> = (0..21).map(|i| json!({"package":"inner😀","version":"2.0.0", "lockfile":"package-lock.json", "location":"node_modules/inner", "advisory":format!("TEST-{i:02}"), "severity":"HIGH"})).collect();
    let report = json!({"schema_version":1,"base_revision":"a".repeat(40),"patch_sha256":hash(patch),"resolver_image":"fixture","update_group":null,
      "files":{"package.json":file,"package-lock.json":file},
      "updates":[{"declaration":{"ecosystem":"npm","manifest":"package.json","name":"widget","group":"dependencies","requirement":"1.0.0","constraint":"1.0.0"},"baseline":"1.0.0","target":"1.0.1","category":"patch","release_notes":null,"lockfile":"package-lock.json","lockfile_only":false}],
      "security":{"scanner_image":"scanner","planning_report_sha256":"1".repeat(64),"before_sha256":"2".repeat(64),"after_sha256":"3".repeat(64),"checks":[{"package":"widget","lockfile":"package-lock.json","baseline":"1.0.0","target":"1.0.1","cleared":["TEST-FIX"],"remaining":[]}],"unresolved_findings":findings}});
    fs::write(root.join("report"), report.to_string()).unwrap();
    fs::write(root.join("target"), json!({"organization":"fixture","project_id":"00000000-0000-4000-8000-000000000001","repository_id":"00000000-0000-4000-8000-000000000002","branch":"main"}).to_string()).unwrap();
    let run = || {
        cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args([
                "azure-preview",
                "--report",
                "report",
                "--patch",
                "patch",
                "--target",
                "target",
                "--template",
                "template",
            ])
            .output()
            .unwrap()
    };
    fs::write(
        root.join("template"),
        json!({"title":"Test","body":"😀".repeat(500)}).to_string(),
    )
    .unwrap();
    let result = run();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let value: Value = serde_json::from_slice(&result.stdout).unwrap();
    let body = value["pull_request"]["description"].as_str().unwrap();
    assert!(body.encode_utf16().count() <= 4000);
    assert!(body.contains("Post-scan unresolved findings: 21."));
    assert!(body.contains("omitted. Additional findings"));
    assert!(body.contains("TEST&#45;FIX") && body.contains(&"3".repeat(64)));
    let lines: Vec<_> = body.lines().filter(|line| line.starts_with("- ")).collect();
    assert!(!lines.is_empty() && lines.len() < 20);
    assert!(lines.iter().all(|line| line.ends_with("</code>).")));
    fs::write(
        root.join("template"),
        json!({"title":"Test","body":"😀".repeat(2001)}).to_string(),
    )
    .unwrap();
    let too_long = run();
    assert_eq!(too_long.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&too_long.stderr).contains("exceeds 4000"));
}

#[test]
fn grouped_review_scopes_security_claims_to_the_exact_installation_and_transition() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let patch = b"grouped fixture";
    let hash: String = ring::digest::digest(&ring::digest::SHA256, patch)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    fs::write(root.join("patch"), patch).unwrap();
    let update = |path: &str| {
        json!({
            "declaration":{"ecosystem":"npm","manifest":format!("{path}/package.json"),"name":"widget","group":"dependencies","requirement":"1.0.0","constraint":"1.0.0"},
            "baseline":"1.0.0","target":"2.0.0","category":"major","lockfile":format!("{path}/package-lock.json"),"lockfile_only":false,
            "release_notes":"https://example.org/changes?token=untrusted"
        })
    };
    let mut second = update("web");
    second["declaration"]["requirement"] = json!(">=1");
    second["declaration"]["constraint"] = json!(">=1");
    second["lockfile_only"] = json!(true);
    second["release_notes"] = Value::Null;
    let mut report = json!({
        "schema_version":1,"base_revision":"1".repeat(40),"patch_sha256":hash,"resolver_image":"fixture",
        "update_group":"tools","updates":[update("api"),second],
        "security":{"scanner_image":"scanner","planning_report_sha256":"1".repeat(64),
          "before_sha256":"2".repeat(64),"after_sha256":"3".repeat(64),
          "checks":[{"package":"widget","lockfile":"api/package-lock.json","baseline":"1.0.0","target":"2.0.0",
                   "cleared":["TEST-1"],"remaining":["TEST-2"]}]}
    });
    let preview = |report: &Value, extra: &[&str]| -> Value {
        fs::write(root.join("report"), report.to_string()).unwrap();
        let result = cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args(["render-pr", "--report", "report", "--patch", "patch"])
            .args(extra)
            .assert()
            .success();
        serde_json::from_slice(&result.get_output().stdout).unwrap()
    };
    let result = preview(&report, &[]);
    assert_eq!(result["title"], "fix(deps): Update 1 package in tools");
    let body = result["body"].as_str().unwrap();
    assert!(body.contains("Major releases can break APIs"));
    assert!(body.contains("lockfile only"));
    assert_eq!(body.matches("rescan reports cleared advisories").count(), 1);
    assert_eq!(
        body.matches("No release notes link in the preparation report")
            .count(),
        1
    );
    assert_eq!(
        body.matches("Supplied release notes link failed validation")
            .count(),
        1
    );
    assert!(!body.contains("unavailable for"));
    assert!(!body.contains("token=untrusted"));
    assert!(body.contains("TEST&#45;1") && body.contains("TEST&#45;2"));
    assert!(body.contains("Complete post-scan finding inventory unavailable"));
    fs::write(
        root.join("template"),
        r#"{"title":"Review {{summary}}","body":"{{updates}}"}"#,
    )
    .unwrap();
    let custom = preview(&report, &["--template", "template"]);
    assert_eq!(custom["title"], "Review Update dependency group tools");
    assert!(custom["body"].as_str().unwrap().contains("TEST&#45;2"));

    for (field, value) in [
        ("baseline", json!("0.9.0")),
        ("target", json!("1.1.0")),
        ("package", json!("other")),
        ("lockfile", json!("elsewhere/package-lock.json")),
        ("cleared", json!([])),
    ] {
        let mut changed = report.clone();
        changed["security"]["checks"][0][field] = value;
        let result = preview(&changed, &[]);
        assert_eq!(result["title"], "chore(deps): Update 1 package in tools");
        assert!(
            !result["body"]
                .as_str()
                .unwrap()
                .contains("rescan reports cleared advisories")
        );
    }
    report["security"] = Value::Null;
    let ordinary = preview(&report, &[]);
    assert_eq!(ordinary["title"], "chore(deps): Update 1 package in tools");
    assert!(
        ordinary["body"]
            .as_str()
            .unwrap()
            .contains("No advisory scan evidence")
    );
}

fn grouped_report(root: &std::path::Path, count: usize) -> Value {
    let digest = |bytes: &[u8]| -> String {
        ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    fs::write(root.join("patch"), "group patch").unwrap();
    let mut files = json!({});
    let mut updates = Vec::new();
    for index in 0..count {
        let (ecosystem, manifest, lockfile, group) = if index % 2 == 0 {
            (
                "npm",
                "frontend/package.json",
                "frontend/package-lock.json",
                "dependencies",
            )
        } else {
            (
                "python",
                "backend/pyproject.toml",
                "backend/uv.lock",
                "project",
            )
        };
        for file in [manifest, lockfile] {
            files[file] =
                json!({"before":"a".repeat(64),"after":digest(file.as_bytes()),"content":file});
        }
        let name = format!("dependency-{index:03}");
        updates.push(json!({
            "declaration":{"ecosystem":ecosystem,"manifest":manifest,"name":name,"group":group,
                "requirement":"1.0.0","constraint":"1.0.0"},
            "baseline":"1.0.0","target":"1.0.1","category":"patch","lockfile":lockfile,"lockfile_only":false,
            "release_notes":format!("https://example.test/{name}/changes")
        }));
    }
    json!({"schema_version":1,"base_revision":"1".repeat(40),"patch_sha256":digest(b"group patch"),
        "resolver_image":"fixture","update_group":"web","updates":updates,"files":files})
}

#[test]
fn azure_groups_keep_all_transitions_and_budget_optional_links_before_publication() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = "00000000-0000-4000-8000-000000000002";
    fs::write(root.join("target"), json!({"organization":"fixture","project_id":"00000000-0000-4000-8000-000000000001","repository_id":repo,"branch":"main","rollout":{"mode":"publish"}}).to_string()).unwrap();
    let preview = |report: &Value| {
        fs::write(root.join("report"), report.to_string()).unwrap();
        let result = cargo_bin_cmd!("upkeep")
            .current_dir(root)
            .args([
                "azure-preview",
                "--report",
                "report",
                "--patch",
                "patch",
                "--target",
                "target",
            ])
            .assert()
            .success();
        let value: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        let count = report["updates"].as_array().unwrap().len();
        assert!(
            value["pull_request"]["title"]
                .as_str()
                .unwrap()
                .ends_with(&format!("Update {count} packages in web"))
        );
        value["pull_request"]["description"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let report = grouped_report(root, 60);
    let body = preview(&report);
    assert_eq!(body, preview(&report));
    assert!(body.encode_utf16().count() <= 4000);
    for path in [
        "frontend/package.json",
        "frontend/package-lock.json",
        "backend/pyproject.toml",
        "backend/uv.lock",
    ] {
        assert_eq!(body.matches(path).count(), 1);
    }
    for i in 0..60 {
        assert!(body.contains(&format!("`dependency-{i:03}` `1.0.0` → `1.0.1`")));
    }
    let links = body.matches("[Release notes](<").count();
    assert!(links > 0 && links < 60);
    assert!(body.contains(&format!("Omitted {} release links", 60 - links)));
    assert!(body.contains(report["patch_sha256"].as_str().unwrap()));

    let mut dense = grouped_report(root, 30);
    for (i, update) in dense["updates"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        update["release_notes"] = json!(format!(
            "https://github.com/acme/dependency-{i:03}/releases/tag/v1.0.1"
        ));
    }
    let body = preview(&dense);
    assert_eq!(body.matches("[Notes](<").count(), 30);
    assert!(body.encode_utf16().count() <= 4000);
    assert_eq!(body.matches("`patch`").count(), 2);
    dense["updates"][0]["category"] = json!("minor");
    let mixed = preview(&dense);
    assert!(mixed.contains("(`minor`)") && mixed.contains("(`patch`)"));

    let mut sparse = grouped_report(root, 30);
    for update in &mut sparse["updates"].as_array_mut().unwrap()[..28] {
        update["release_notes"] = Value::Null;
    }
    let body = preview(&sparse);
    assert!(body.contains("no release notes link for 28 of 30 updates"));
    assert_eq!(body.matches("[Release notes](<").count(), 2);
    assert!(!body.contains("Omitted") && !body.contains("failed validation"));

    sparse["updates"][28]["release_notes"] = json!("https://example.test/changes?secret=hidden");
    sparse["updates"][29]["release_notes"] =
        json!(format!("https://example.test/{}", "x".repeat(3000)));
    let body = preview(&sparse);
    assert!(body.contains("no release notes link for 28 of 30 updates"));
    assert!(body.contains("Supplied links failed validation for 1 of 30 updates"));
    assert!(body.contains("Omitted 1 release link to fit this description"));
    assert!(!body.contains("secret") && !body.contains("example.test"));
    assert!(body.encode_utf16().count() <= 4000);

    let mut secured = grouped_report(root, 30);
    secured["security"] = json!({"scanner_image":"scanner","planning_report_sha256":"1".repeat(64),
        "before_sha256":"2".repeat(64),"after_sha256":"3".repeat(64),
        "checks":[{"package":"dependency-000","lockfile":"frontend/package-lock.json","baseline":"1.0.0",
            "target":"1.0.1","cleared":["TEST-FIX"],"remaining":["TEST-OTHER"]}],"unresolved_findings":[]});
    let body = preview(&secured);
    assert!(body.encode_utf16().count() <= 4000);
    assert!(body.contains("TEST&#45;FIX") && body.contains("TEST&#45;OTHER"));
    assert!(body.contains(&"3".repeat(64)));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    fs::write(root.join("report"), grouped_report(root, 200).to_string()).unwrap();
    let result = cargo_bin_cmd!("upkeep")
        .current_dir(root)
        .env("UPKEEP_AZURE_REPOSITORY_ID", repo)
        .env("UPKEEP_AZURE_TARGET_REF", "refs/heads/main")
        .env(
            "UPKEEP_AZURE_BOT_ID",
            "00000000-0000-4000-8000-000000000003",
        )
        .args([
            "azure-publish",
            "--report",
            "report",
            "--patch",
            "patch",
            "--target",
            "target",
            "--replay-port",
            &listener.local_addr().unwrap().port().to_string(),
        ])
        .assert()
        .code(5);
    assert!(String::from_utf8_lossy(&result.get_output().stderr).contains("exceeds 4000"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
