//! Public CLI checks for the Source capability boundary.
#![allow(clippy::unwrap_used)]
use assert_cmd::Command;

#[test]
fn source_pin_input_is_rejected_before_discovery_or_execution() {
    let result = Command::new(assert_cmd::cargo::cargo_bin!("upkeep"))
        .args(["workflow-pins", "--source", "secret-canary.ts"])
        .assert()
        .code(4);
    let output = result.get_output();
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("Source TypeScript workflow pins are unsupported"));
    assert!(!error.contains("secret-canary"));
}

#[test]
fn source_commands_require_an_explicit_operator_target() {
    for command in ["source-preview", "source-publish"] {
        let result = Command::new(assert_cmd::cargo::cargo_bin!("upkeep"))
            .arg(command)
            .env("UPKEEP_SOURCE_TOKEN", "secret-canary")
            .assert()
            .code(2);
        let output = result.get_output();
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("--target"));
        assert!(!error.contains("secret-canary"));
    }
}

mod patch {
    use assert_cmd::cargo::cargo_bin_cmd;
    use serde_json::{Value, json};
    use std::{fs, path::Path, process::Command};

    fn git(root: &Path, args: &[&str]) -> Vec<u8> {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    fn digest(bytes: &[u8]) -> String {
        ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn fixture(root: &Path, evidence: &Path) -> Value {
        git(root, &["init", "-q", "--template="]);
        git(root, &["config", "core.autocrlf", "false"]);
        let manifest = |version| format!("{{\"dependencies\":{{\"widget\":\"{version}\"}}}}\n");
        let lock = |version| {
            format!(
                "{{\"lockfileVersion\":3,\"packages\":{{\"\":{{\"dependencies\":{{\"widget\":\"{version}\"}}}},\"node_modules/widget\":{{\"version\":\"{version}\"}}}}}}\n"
            )
        };
        let files = [
            ("package.json", manifest("1.0.0"), manifest("1.0.1")),
            ("package-lock.json", lock("1.0.0"), lock("1.0.1")),
        ];
        for (path, before, _) in &files {
            fs::write(root.join(path), before).unwrap();
        }
        git(root, &["add", "--", "package.json", "package-lock.json"]);
        git(
            root,
            &["-c", "core.hooksPath=/dev/null", "commit", "-qm", "base"],
        );
        let base = String::from_utf8(git(root, &["rev-parse", "HEAD"]))
            .unwrap()
            .trim()
            .to_owned();
        let mut recorded = serde_json::Map::new();
        for (path, before, after) in &files {
            fs::write(root.join(path), after).unwrap();
            recorded.insert((*path).into(), json!({
                "before": digest(before.as_bytes()), "after": digest(after.as_bytes()), "content": after
            }));
        }
        let patch = git(root, &["diff", "--no-ext-diff", "--no-textconv"]);
        for (path, before, _) in &files {
            fs::write(root.join(path), before).unwrap();
        }
        fs::write(evidence.join("patch"), &patch).unwrap();
        let report = json!({
            "schema_version": 1, "base_revision": base, "patch_sha256": digest(&patch),
            "resolver_image": "offline-fixture", "update_group": "frontend", "files": recorded,
            "updates": [{
                "declaration": {"ecosystem":"npm","manifest":"package.json","name":"widget","group":"dependencies","requirement":"1.0.0","constraint":"1.0.0"},
                "baseline":"1.0.0","target":"1.0.1","category":"patch","release_notes":null,
                "lockfile":"package-lock.json","lockfile_only":false
            }]
        });
        fs::write(evidence.join("report"), report.to_string()).unwrap();
        json!({"owner":"lhajoosten","repository":"consumer","repository_id":"repo_123",
            "installation_id":"install_456","branch":"main","base_revision":base})
    }

    fn assert_error(mut cli: assert_cmd::Command, message: &str) {
        let result = cli.assert().code(5);
        let output = result.get_output();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.stdout.is_empty(), "{message}");
        assert!(error.contains(message), "{error}");
        assert!(!error.contains("secret-canary"));
    }

    #[test]
    fn app_identity_is_bound_to_the_preview_and_independently_authorized() {
        let checkout = tempfile::tempdir().unwrap();
        let evidence = tempfile::tempdir().unwrap();
        let path = evidence.path().join("target");
        let mut target = fixture(checkout.path(), evidence.path());
        let run = |command: &str, target: &Value| {
            fs::write(&path, target.to_string()).unwrap();
            let mut cli = cargo_bin_cmd!("upkeep");
            cli.current_dir(checkout.path())
                .arg(command)
                .arg("--report")
                .arg(evidence.path().join("report"))
                .arg("--patch")
                .arg(evidence.path().join("patch"))
                .arg("--target")
                .arg(&path)
                .env("UPKEEP_SOURCE_OWNER", "lhajoosten")
                .env("UPKEEP_SOURCE_REPOSITORY", "consumer")
                .env("UPKEEP_SOURCE_REPOSITORY_ID", "repo_123")
                .env("UPKEEP_SOURCE_INSTALLATION_ID", "install_456")
                .env_remove("UPKEEP_SOURCE_APP_SECRET")
                .env_remove("UPKEEP_SOURCE_APP_SLUG");
            cli
        };
        let preview = |target: &Value| -> Value {
            serde_json::from_slice(
                &run("source-preview", target)
                    .assert()
                    .success()
                    .get_output()
                    .stdout,
            )
            .unwrap()
        };
        let original = preview(&target);
        target["app_slug"] = json!("upkeep-bot");
        assert_eq!(original, preview(&target));
        for invalid in [
            "",
            "Human",
            "bot[app]",
            "-bot",
            "bot-",
            "a/b",
            "b\not",
            &"x".repeat(129),
        ] {
            target["app_slug"] = json!(invalid);
            assert_error(run("source-preview", &target), "invalid external");
        }
        target["app_slug"] = json!("canary-1");
        let custom = preview(&target);
        assert_eq!(custom["target"]["app_slug"], "canary-1");
        for key in ["approval_sha256", "scope"] {
            assert_ne!(original[key], custom[key]);
        }
        target["rollout"] = json!({"mode":"publish"});
        let publish = |digest: &Value| {
            let mut cli = run("source-publish", &target);
            cli.env("UPKEEP_SOURCE_APPROVED_DRAFT", digest.as_str().unwrap());
            cli
        };
        assert_error(
            publish(&original["approval_sha256"]),
            "without independent draft approval",
        );
        let approved = &custom["approval_sha256"];
        assert_error(publish(approved), "runner must allowlist");
        for slug in ["other-app", "", "canary-1"] {
            let mut cli = publish(approved);
            cli.env("UPKEEP_SOURCE_APP_SLUG", slug);
            assert_error(
                cli,
                if slug == "canary-1" {
                    "protected app secret"
                } else {
                    "runner must allowlist"
                },
            );
        }
    }

    #[test]
    fn report_only_is_stable_and_unsupported_publish_refuses_verified_patch() {
        let checkout = tempfile::tempdir().unwrap();
        let evidence = tempfile::tempdir().unwrap();
        let target_path = evidence.path().join("target");
        let mut target = fixture(checkout.path(), evidence.path());
        let refs = git(checkout.path(), &["show-ref", "--head"]);
        let run = |command: &str, extra: &[&str]| {
            let mut cli = cargo_bin_cmd!("upkeep");
            cli.current_dir(checkout.path())
                .arg(command)
                .args(extra)
                .arg("--report")
                .arg(evidence.path().join("report"))
                .arg("--patch")
                .arg(evidence.path().join("patch"))
                .arg("--target")
                .arg(&target_path)
                .env_remove("UPKEEP_SOURCE_APPROVED_DRAFT")
                .env("UPKEEP_SOURCE_PILOT_PUBLISH", "true")
                .env_remove("UPKEEP_SOURCE_REPOSITORY_ID")
                .env_remove("UPKEEP_SOURCE_INSTALLATION_ID")
                .env("UPKEEP_SOURCE_APP_SECRET", "tsk_secret-canary");
            cli
        };
        fs::write(&target_path, target.to_string()).unwrap();
        let path = evidence.path().join("report");
        let saved = fs::read(&path).unwrap();
        let mut changed: Value = serde_json::from_slice(&saved).unwrap();
        for invalid in ["", "  ", "bad\nidentity"] {
            changed["resolver_image"] = json!(invalid);
            fs::write(&path, changed.to_string()).unwrap();
            assert_error(run("source-preview", &[]), "invalid resolver identity");
        }
        fs::write(&path, saved).unwrap();
        let preview = run("source-preview", &[]).assert().success();
        let bytes = &preview.get_output().stdout;
        let observed: Value = serde_json::from_slice(bytes).unwrap();
        assert_eq!(observed["publication"], "deferred");
        assert_eq!(observed["reason"], "report_only");
        assert_eq!(
            observed["files"],
            json!(["package-lock.json", "package.json"])
        );
        assert_eq!(observed["pull_request"]["draft"], true);
        assert!(
            observed["pull_request"]["head"]
                .as_str()
                .unwrap()
                .starts_with("upkeep/")
        );
        assert_eq!(
            &run("source-preview", &[])
                .assert()
                .success()
                .get_output()
                .stdout,
            bytes
        );
        assert_error(
            run("source-preview", &["--inspect"]),
            "runner must allowlist",
        );
        run("source-preview", &["--disposable-pilot"])
            .assert()
            .code(2);
        assert_error(
            run("source-preview", &["--inspect", "--disposable-pilot"]),
            "runner must allowlist",
        );
        assert_error(
            run("source-publish", &["--inspect", "--disposable-pilot"]),
            "inspection is available only through source-preview",
        );
        let result = run("source-publish", &[]).assert().success();
        let deferred: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
        assert_eq!(deferred["reason"], "report_only");
        assert!(deferred["receipt"].is_null());
        for key in [
            "expected_base",
            "patch_sha256",
            "scope",
            "approval_sha256",
            "proposal_sha256",
            "pull_request",
        ] {
            assert!(!observed[key].is_null(), "{key}");
            assert_eq!(observed[key], deferred[key], "{key}");
        }
        assert!(!deferred.to_string().contains("secret-canary"));
        let prior_path = evidence.path().join("previous.json");
        let mut prior = observed.clone();
        prior["publication"] = json!("published");
        let detail = &observed["pull_request"];
        let text = digest(&serde_json::to_vec(&json!([detail["title"], detail["body"]])).unwrap());
        let targets = digest(br#"[["npm","package.json","dependencies","widget","1.0.1"]]"#);
        prior["receipt"] = json!({"pull_request":42,"outcome":"existing","review":{"id":42,"source":detail["head"],"head":"b".repeat(40),"scope":observed["scope"],"text":text,"targets":targets}});
        let replay = |record: &Value| {
            fs::write(&prior_path, record.to_string()).unwrap();
            run(
                "source-preview",
                &["--prior-publication", prior_path.to_str().unwrap()],
            )
        };
        let mut switched = target.clone();
        switched["app_slug"] = json!("canary-1");
        fs::write(&target_path, switched.to_string()).unwrap();
        assert_error(replay(&prior), "conflicting prior");
        fs::write(&target_path, target.to_string()).unwrap();
        let replayed = replay(&prior).assert().success();
        let result: Value = serde_json::from_slice(&replayed.get_output().stdout).unwrap();
        assert_ne!(result["approval_sha256"], observed["approval_sha256"]);
        assert_error(replay(&json!({})), "invalid prior");
        for (field, value, reason) in [
            ("/provider", json!("github"), "conflicting prior"),
            ("/publication", json!("deferred"), "conflicting prior"),
            ("/receipt/pull_request", json!(99), "conflicting prior"),
            ("/expected_base", json!("d".repeat(40)), "base changed"),
            (
                "/receipt/review/text",
                json!("e".repeat(64)),
                "prior review text changed",
            ),
            (
                "/patch_sha256",
                json!("a".repeat(64)),
                "refresh unsupported",
            ),
            (
                "/receipt/review/targets",
                json!("f".repeat(64)),
                "refresh unsupported",
            ),
        ] {
            let mut other = prior.clone();
            *other.pointer_mut(field).unwrap() = value;
            assert_error(replay(&other), reason);
        }
        target["rollout"] = json!({"mode":"publish","groups":["frontend"],"ecosystems":["npm"]});
        fs::write(&target_path, target.to_string()).unwrap();
        assert_error(run("source-publish", &[]), "Source publication unsupported");
        let mut approved = run("source-publish", &[]);
        approved.env(
            "UPKEEP_SOURCE_APPROVED_DRAFT",
            observed["approval_sha256"].as_str().unwrap(),
        );
        assert_error(approved, "runner must allowlist");
        let mut wrong = run("source-publish", &[]);
        wrong.env("UPKEEP_SOURCE_APPROVED_DRAFT", "a".repeat(64));
        assert_error(wrong, "without independent draft approval");
        target["base_revision"] = json!("c".repeat(40));
        fs::write(&target_path, target.to_string()).unwrap();
        assert_error(run("source-preview", &[]), "differs from expected base");
        target["base_revision"] = observed["expected_base"].clone();
        fs::write(&target_path, target.to_string()).unwrap();
        fs::write(evidence.path().join("patch"), "tampered").unwrap();
        assert_error(
            run("source-preview", &[]),
            "evidence and patch do not match",
        );
        assert_eq!(git(checkout.path(), &["show-ref", "--head"]), refs);
        assert!(git(checkout.path(), &["status", "--porcelain"]).is_empty());
    }
}
