//! Public, offline workflow discovery and dry-run contracts.
#![allow(clippy::unwrap_used)]
use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const WORKFLOW: &str = ".github/workflows/release.yml";
const AZURE: &str = "azure-pipelines.yml";
const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    fs::write(root.join(WORKFLOW),format!("# λ secret {OLD}\r\njobs:\r\n  publish:\r\n    uses: 'org/tool/.github/workflows/build.yml@{OLD}' # v1.2.3 pinned\r\n  local:\r\n    steps:\r\n      - uses: actions/checkout@{OLD}\r\n      - run: |\r\n          uses: org/tool/.github/workflows/build.yml@{OLD}\r\n")).unwrap();
    fs::write(root.join(AZURE),format!("resources:\n  repositories:\n    - repository: shared\n      type: git\n      name: Project/tool\n      ref: \"{OLD}\" # keep\njobs:\n  - template: /templates/build.yml@shared\n")).unwrap();
    git(&root, &["init", "-q", "--template="]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "fixture"]);
    dir
}

fn cli(dir: &Path) -> assert_cmd::Command {
    let mut cmd = cargo_bin_cmd!("upkeep");
    cmd.current_dir(dir.join("repo"))
        .args(["workflow-pins", "--azure", AZURE]);
    cmd
}
fn inventory(dir: &Path) -> Value {
    let output = cli(dir).assert().success();
    assert!(!String::from_utf8_lossy(&output.get_output().stdout).contains("secret"));
    serde_json::from_slice(&output.get_output().stdout).unwrap()
}

fn input_digest(text: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn evidence(dir: &Path, file: &str) -> Value {
    let report = inventory(dir);
    let release = if file == WORKFLOW {
        json!({"kind":"github","draft":false,"prerelease":false,"immutable":true,"tag_name":"v1.2.4","resolved_commit":NEW,
            "html_url":"https://github.com/org/tool/releases/tag/v1.2.4"})
    } else {
        json!({"kind":"azure_manifest","organization":"company","reviewed":true,"commit":NEW,"version":"1.2.4","manifest_sha256":"d".repeat(64)})
    };
    let mut record = json!({"schema_version":1,"repository":"org/consumer","base_revision":report["base_revision"],
        "file":file,"input_sha256":report["files"][file]["input_sha256"],"source":report["files"][file]["pins"][0]["source"],
        "current_commit":OLD,"current_version":"1.2.3","target_commit":NEW,"target_version":"1.2.4","target_file_sha256":"c".repeat(64),
        "release":release});
    let url = if file == AZURE {
        "https://dev.azure.com/company/Project/_git/tool"
    } else {
        "https://github.com/org/tool"
    };
    record["release"]["tree"] = json!("e".repeat(40));
    record["repository_approval"] = json!({"repository_url":url,
            "approved":true,"commit":NEW,"tree":"e".repeat(40)});
    record
}

fn preview(dir: &Path, record: &Value) -> assert_cmd::assert::Assert {
    let file = dir.join("evidence.json");
    fs::write(&file, record.to_string()).unwrap();
    cli(dir)
        .args(["--repository", "org/consumer", "--evidence"])
        .arg(file)
        .assert()
}

const SECOND_WORKFLOW: &str = ".github/workflows/second.yml";
const CALL_INTERFACE: &str =
    "on:\n  workflow_call:\n    inputs:\n      mode:\n        type: string\n";

fn group_fixture() -> (tempfile::TempDir, Value) {
    let fixture = fixture();
    let dir = fixture.path();
    let root = dir.join("repo");
    let mut original = fs::read_to_string(root.join(WORKFLOW)).unwrap();
    original.push_str(&format!(
        "  another:\r\n    uses: org/tool/.github/workflows/build.yml@{OLD} # v1.2.3\r\n"
    ));
    fs::write(root.join(WORKFLOW), original).unwrap();
    fs::write(
        root.join(SECOND_WORKFLOW),
        format!(
            "jobs:\n  release:\n    uses: org/tool/.github/workflows/other.yml@{OLD} # v1.2.3\n"
        ),
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "group fixture"]);
    let report = inventory(dir);
    let make_member = |file: &str, count: usize| {
        let mut record = evidence(dir, WORKFLOW);
        record["file"] = json!(file);
        record["source"] = report["files"][file]["pins"][0]["source"].clone();
        record["input_sha256"] = report["files"][file]["input_sha256"].clone();
        record["target_file_sha256"] = json!(input_digest(CALL_INTERFACE));
        json!({"evidence":record,"call_count":count,"current_workflow":CALL_INTERFACE,"target_workflow":CALL_INTERFACE})
    };
    let record = json!({"schema_version":2,"members":[make_member(WORKFLOW,2),make_member(SECOND_WORKFLOW,1)]});
    (fixture, record)
}

#[test]
fn grouped_workflow_call_accepts_scalar_list_and_empty_mapping_events() {
    let (fixture, mut record) = group_fixture();
    let dir = fixture.path();
    let target = "on: [workflow_call, workflow_dispatch]\n";
    for member in record["members"].as_array_mut().unwrap() {
        member["current_workflow"] = json!("on: workflow_call\n");
        member["target_workflow"] = json!(target);
        member["evidence"]["target_file_sha256"] = json!(input_digest(target));
    }
    preview(dir, &record).success();
    record["members"][0]["current_workflow"] = json!("on: {workflow_call: {}}\n");
    preview(dir, &record).success();
    record["members"][0]["current_workflow"] = json!("on: [workflow_dispatch]\n");
    preview(dir, &record).code(4);
}

#[test]
fn group_preview_requires_every_call_and_an_unchanged_interface() {
    let (fixture, record) = group_fixture();
    let dir = fixture.path();
    let result = preview(dir, &record).success();
    let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    let group = &report["preview"];
    assert_eq!(group["members"].as_array().unwrap().len(), 3);
    assert_eq!(group["files"].as_object().unwrap().len(), 2);
    for member in group["members"].as_array().unwrap() {
        assert_eq!(
            member["edit"]["before"]
                .as_str()
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap()
                .trim_end_matches('\''),
            OLD
        );
        assert!(member["edit"]["after"].as_str().unwrap().contains(NEW));
    }
    let mut unmapped = record.clone();
    unmapped["members"].as_array_mut().unwrap().pop();
    preview(dir, &unmapped).code(4);
    let mut wrong_count = record.clone();
    wrong_count["members"][0]["call_count"] = json!(1);
    preview(dir, &wrong_count).code(4);
    let mut breaking = record.clone();
    let interface = CALL_INTERFACE.replace("string", "boolean");
    breaking["members"][1]["target_workflow"] = json!(interface);
    breaking["members"][1]["evidence"]["target_file_sha256"] = json!(input_digest(&interface));
    preview(dir, &breaking).code(4);
    let mut different_tree = record.clone();
    different_tree["members"][1]["evidence"]["release"]["tree"] = json!("f".repeat(40));
    different_tree["members"][1]["evidence"]["repository_approval"]["tree"] = json!("f".repeat(40));
    preview(dir, &different_tree).code(4);
}

#[test]
fn dry_run_edits_only_one_verified_scalar_and_its_release_annotation() {
    let dir = fixture();
    let path = dir.path();
    let root = path.join("repo");
    let report = inventory(path);
    assert_eq!(report, inventory(path));
    assert_eq!(report["base_revision"], git(&root, &["rev-parse", "HEAD"]));
    assert_eq!(report["files"][WORKFLOW]["pins"][0]["line"], 4);
    for file in [WORKFLOW, AZURE] {
        assert_eq!(report["files"][file]["pins"].as_array().unwrap().len(), 1);
        let before = fs::read_to_string(root.join(file)).unwrap();
        let receipt = evidence(path, file);
        let output = preview(path, &receipt).success();
        let result: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
        let edit = &result["preview"]["edit"];
        let offset = edit["offset"].as_u64().unwrap() as usize;
        let old = edit["before"].as_str().unwrap();
        let new = edit["after"].as_str().unwrap();
        let mut applied = before.clone();
        assert_eq!(&applied[offset..offset + old.len()], old);
        applied.replace_range(offset..offset + old.len(), new);
        let expected = if file == WORKFLOW {
            before.replace(&format!("@{OLD}' # v1.2.3"), &format!("@{NEW}' # v1.2.4"))
        } else {
            before.replace(OLD, NEW)
        };
        assert_eq!(applied, expected);
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), before);
    }
    assert!(git(&root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn stale_or_unverified_evidence_never_supplies_a_partial_edit() {
    let dir = fixture();
    let path = dir.path();
    let record = evidence(path, WORKFLOW);
    for (pointer, value) in [
        ("/base_revision", json!(OLD)),
        ("/repository", json!("org/other")),
        ("/input_sha256", json!("f".repeat(64))),
        ("/target_version", json!("1.2.4-rc.1")),
        ("/target_version", json!("1.0.0")),
        ("/target_commit", json!(OLD)),
        ("/release/resolved_commit", json!(OLD)),
        ("/release/draft", json!(true)),
        ("/release/immutable", json!(false)),
        (
            "/release/html_url",
            json!("https://secret@github.com/org/tool/releases/tag/v1.2.4"),
        ),
        ("/current_version", json!("1.2.2")),
        ("/source/path", json!(".github/workflows/renamed.yml")),
    ] {
        let mut bad = record.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        let result = preview(path, &bad).code(4);
        assert!(result.get_output().stdout.is_empty());
        assert!(!String::from_utf8_lossy(&result.get_output().stderr).contains("secret"));
    }
    let mut azure = evidence(path, AZURE);
    azure["release"]["reviewed"] = json!(false);
    preview(path, &azure).code(4);
    let workflow = path.join("repo").join(WORKFLOW);
    let text = fs::read_to_string(&workflow).unwrap();
    fs::write(&workflow, format!("# unrelated\n{text}")).unwrap();
    preview(path, &record).code(4);
    fs::write(
        &workflow,
        format!("{text}  extra:\n    uses: org/tool/.github/workflows/build.yml@{OLD}\n"),
    )
    .unwrap();
    preview(path, &evidence(path, WORKFLOW)).code(4);
}

#[test]
fn floating_expression_and_duplicate_yaml_keys_fail_closed() {
    let dir = fixture();
    let path = dir.path();
    let file = path.join("repo").join(WORKFLOW);
    fs::write(&file,"jobs:\n  a:\n    uses: org/tool/.github/workflows/a.yml@main\n  b:\n    uses: org/tool/.github/workflows/a.yml@${{ secret }}\n").unwrap();
    let out = cli(path).assert().code(4);
    let report: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(report["files"][WORKFLOW]["pins"][0]["status"], "floating");
    assert_eq!(
        report["files"][WORKFLOW]["pins"][1]["status"],
        "unsupported"
    );
    assert!(report["preview"].is_null());
    assert!(!report.to_string().contains("secret"));
    fs::write(file, "jobs:\n  a:\n    uses: first\n    uses: second\n").unwrap();
    assert!(cli(path).assert().code(4).get_output().stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn symlinked_or_oversized_workflows_and_path_escapes_are_refused() {
    let dir = fixture();
    let path = dir.path();
    let root = path.join("repo");
    cli(path)
        .args(["--azure", "../outside.yml"])
        .assert()
        .code(4);
    fs::write(root.join(WORKFLOW), " ".repeat(1_048_577)).unwrap();
    cli(path).assert().code(4);
    fs::remove_file(root.join(WORKFLOW)).unwrap();
    std::os::unix::fs::symlink(root.join(AZURE), root.join(WORKFLOW)).unwrap();
    cli(path).assert().code(4);
}

#[test]
fn indirect_and_null_references_never_authorize_an_edit() {
    let dir = fixture();
    let path = dir.path();
    let file = path.join("repo").join(WORKFLOW);
    for declaration in [
        format!("&alias org/tool/.github/workflows/example.yml@{OLD}\nextra: *alias"),
        format!("org/tool/.github/workflows/example.yml@{}", "0".repeat(40)),
        "null".into(),
    ] {
        fs::write(&file, format!("jobs:\n  a:\n    uses: {declaration}\n")).unwrap();
        cli(path).assert().code(4);
    }
}

#[test]
fn conditional_or_uninspected_azure_templates_block_single_path_evidence() {
    let dir = fixture();
    let path = dir.path();
    let file = path.join("repo").join(AZURE);
    let initial = fs::read_to_string(&file).unwrap();
    let mut receipt = evidence(path, AZURE);
    for extra in [
        "  - ${{ if eq(parameters.deploy, true) }}:\n      - template: deploy.yml@shared\n",
        "  - ${{ each job in parameters.jobs }}:\n      - template: deploy.yml@shared\n",
        "  - ${{ parameters.jobs }}\n",
        "stages: ${{ parameters.stages }}\n",
        "extends: ${{ parameters.base }}\n",
        "  - deployment: prod\n    strategy:\n      runOnce:\n        deploy:\n          steps: ${{ parameters.actions }}\n",
        "  - template: ${{ parameters.job }}\n",
        "  - template: deploy.yml@${{ parameters.alias }}\n",
        "  - template: local.yml\n",
        "  - deployment: prod\n    strategy:\n      runOnce:\n        deploy:\n          steps:\n            - template: deploy.yml@shared\n",
        "variables:\n  - template: settings.yml@shared\n",
        "variables:\n  - template: settings.yml@unknown\n",
        "stages:\n  - stage: release\n    jobs:\n      - steps:\n          - template: release.yml@shared\n",
        "parameters:\n  - name: payload\n    type: object\n    default:\n      template: other.yml@shared\n",
    ] {
        let text = format!("{initial}{extra}");
        fs::write(&file, &text).unwrap();
        // Keep the receipt current. Staleness must not mask a discovery failure.
        let digest = input_digest(&text);
        receipt["input_sha256"] = json!(digest);
        let result = preview(path, &receipt).code(4);
        let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert_eq!(report["complete"], false, "{extra}");
        assert!(report["preview"].is_null());
        assert!(
            report["files"][AZURE]["pins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|pin| pin["status"] == "unsupported")
        );
    }
}

#[test]
fn workflow_and_template_pins_require_whole_repository_approval() {
    // The upstream file digest can stay unchanged while a sibling script changes.
    // Exercise GitHub workflow calls and Azure resources on both supported hosts.
    for (caller, github) in [(WORKFLOW, true), (AZURE, false), (AZURE, true)] {
        let dir = fixture();
        let path = dir.path();
        let file = path.join("repo").join(caller);
        let initial = fs::read_to_string(&file).unwrap();
        let text = if caller == WORKFLOW {
            initial
        } else if github {
            initial.replace(
                "type: git\n",
                "type: github\n      endpoint: github-service-connection\n",
            )
        } else {
            format!(
                "{initial}  - job: publish\n    steps:\n      - checkout: shared\n      - bash: bash shared/run-entrypoint.sh\n"
            )
        };
        fs::write(&file, &text).unwrap();
        let report = inventory(path);
        assert_eq!(
            report["files"][caller]["requires_repository_approval"],
            true
        );
        let mut record = evidence(path, caller);
        if caller == AZURE && github {
            record["release"] = json!({"kind":"github","draft":false,"prerelease":false,"immutable":true,
                "tag_name":"v1.2.4","resolved_commit":NEW,"tree":"e".repeat(40),
                "html_url":"https://github.com/Project/tool/releases/tag/v1.2.4"});
            record["repository_approval"]["repository_url"] =
                json!("https://github.com/Project/tool");
        }
        let mut file_only = record.clone();
        file_only
            .as_object_mut()
            .unwrap()
            .remove("repository_approval");
        file_only["release"].as_object_mut().unwrap().remove("tree");
        assert!(
            preview(path, &file_only)
                .code(4)
                .get_output()
                .stdout
                .is_empty()
        );
        for (pointer, value) in [
            ("/repository_approval", Value::Null),
            ("/repository_approval/approved", json!(false)),
            (
                "/repository_approval/repository_url",
                json!("https://github.com/other/tool"),
            ),
            ("/repository_approval/commit", json!(OLD)),
            ("/repository_approval/tree", json!("f".repeat(40))),
            ("/release/tree", Value::Null),
            ("/release/tree", json!("f".repeat(40))),
        ] {
            let mut bad = record.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            let result = preview(path, &bad).code(4);
            assert!(result.get_output().stdout.is_empty());
        }
        let result = preview(path, &record).success();
        let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert_eq!(report["preview"]["approved_tree"], "e".repeat(40));
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
}

#[test]
fn azure_git_endpoints_block_approvals_for_an_identically_named_repository() {
    let dir = fixture();
    let path = dir.path();
    let file = path.join("repo").join(AZURE);
    let initial = fs::read_to_string(&file).unwrap();
    let mut record = evidence(path, AZURE);
    for endpoint in [
        "secret-connection",
        "${{ parameters.connection }}",
        "$(connection)",
        "$[variables.connection]",
        "",
        "''",
        "null",
        "false",
        "{ name: secret-connection }",
        "[secret-connection]",
    ] {
        let text = initial.replace(
            "type: git\n",
            &format!("type: git\n      endpoint: {endpoint}\n"),
        );
        fs::write(&file, &text).unwrap();
        let digest = input_digest(&text);
        record["input_sha256"] = json!(digest);
        let result = preview(path, &record).code(4);
        let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert_eq!(report["complete"], false);
        assert!(report["preview"].is_null());
        let pin = &report["files"][AZURE]["pins"][0];
        assert_eq!(pin["status"], "unsupported");
        assert!(pin["source"].is_null());
        assert!(!report.to_string().contains("secret-connection"));
    }
}

#[path = "workflow_pins/delivery.rs"]
mod delivery;

#[test]
fn literal_same_repository_workflow_calls_complete_inventory_without_external_pins() {
    let dir = fixture();
    let root = dir.path().join("repo");
    let local = ".github/workflows/local.yml";
    fs::write(
        root.join(local),
        "jobs:\n  example:\n    runs-on: ubuntu-latest\n    steps: []\n",
    )
    .unwrap();
    fs::write(
        root.join(WORKFLOW),
        format!("jobs:\n  local:\n    uses: './{local}'\n"),
    )
    .unwrap();
    let report = inventory(dir.path());
    let pin = &report["files"][WORKFLOW]["pins"][0];
    assert_eq!(pin["status"], "local");
    assert_eq!(pin["local_path"], local);
    assert!(pin["commit"].is_null());
    assert!(pin["source"].is_null());
    assert!(pin["offset"].is_null());
    fs::remove_file(root.join(local)).unwrap();
    let output = cli(dir.path()).assert().code(4);
    let report: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    assert_eq!(
        report["files"][WORKFLOW]["pins"][0]["status"],
        "unsupported"
    );
}
