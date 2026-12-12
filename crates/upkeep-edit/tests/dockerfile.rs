//! Exercise Dockerfile edits without Docker, networking or shell evaluation.
use upkeep_edit::{EditError, update_dockerfile};

const OLD: &str = "registry.test:5000/org/app:1.0@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "registry.test:5000/org/app:1.1@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn edits_one_stage_without_reformatting_or_running_other_instructions() -> Result<(), EditError> {
    let source = |pin| {
        format!(
            "# {OLD}\r\n  from --platform=$BUILDPLATFORM {pin} as builder\r\nRUN exit 1 \\\r\n && echo {OLD}\r\nFROM scratch"
        )
    };
    assert_eq!(update_dockerfile(&source(OLD), OLD, NEW)?, source(NEW));
    Ok(())
}

#[test]
fn edits_global_image_arg_only_for_a_unique_stage() -> Result<(), EditError> {
    let source = |pin| format!("ARG BASE={pin}\nFROM ${{BASE}} AS build\nFROM scratch\n");
    assert_eq!(update_dockerfile(&source(OLD), OLD, NEW)?, source(NEW));
    for input in [
        format!("ARG BASE={OLD}\nFROM scratch"),
        format!("FROM scratch\nARG BASE={OLD}\nFROM $BASE"),
        format!("{}FROM $BASE", source(OLD)),
        format!("{}ARG BASE=other", source(OLD)),
        format!("{}FROM ${{BASE:-scratch}} AS runtime", source(OLD)),
        format!("{}FROM registry/${{BASE}}", source(OLD)),
        format!("ARG BASE={OLD}\nARG NEXT=$BASE\nFROM $BASE\nFROM $NEXT"),
    ] {
        assert!(update_dockerfile(&input, OLD, NEW).is_err());
    }
    Ok(())
}

#[test]
fn rejects_stale_ambiguous_dynamic_and_unsafe_input() {
    for input in [
        format!("FROM {OLD}\nFROM {OLD}"),
        format!("FROM {OLD} # comment"),
        format!("FROM scratch\nRUN cat <<EOF\nFROM {OLD}\nEOF"),
        format!("FROM scratch\nRUN echo \\\nFROM {OLD}"),
        format!("FROM {NEW}"),
    ] {
        assert!(update_dockerfile(&input, OLD, NEW).is_err());
    }
    for bad in [
        NEW.replace("org", "attacker"),
        NEW.replace(":5000", ":5001"),
        NEW.replace("1.1", "$(whoami)"),
        NEW.replace("sha256", "sha512"),
        NEW[..NEW.len() - 1].to_owned(),
        format!("{NEW}\nRUN echo injected"),
        "app:latest".to_owned(),
        OLD.to_owned(),
    ] {
        assert!(update_dockerfile(&format!("FROM {OLD}"), OLD, &bad).is_err());
    }
}

#[test]
fn updates_the_override_for_a_local_debian_bundle() -> Result<(), EditError> {
    let source = |pin| {
        format!(
            r#"FROM debian:bookworm
ARG {pin}
COPY packages/ /packages/
RUN dpkg -i "/packages/libssl3_${{OPENSSL_VERSION}}_amd64.deb" "/packages/openssl_${{OPENSSL_VERSION}}_amd64.deb"
"#
        )
    };
    let from = "OPENSSL_VERSION=3.0.17-1~deb12u2";
    let to = "OPENSSL_VERSION=3.0.22-1~deb12u2";
    assert_eq!(update_dockerfile(&source(from), from, to)?, source(to));
    Ok(())
}

#[test]
fn edits_simple_installs_and_rejects_shell_fragments() -> Result<(), EditError> {
    for command in ["apt-get install -y", "apk add --no-cache"] {
        let source = |pin| format!("FROM base\nRUN {command} {pin} curl\n");
        assert_eq!(
            update_dockerfile(&source("zlib=1"), "zlib=1", "zlib=2")?,
            source("zlib=2")
        );
    }
    let from = "ZLIB_VERSION=1";
    let to = "ZLIB_VERSION=2";
    let source = |pin| format!("FROM base\nARG {pin}\nRUN apk add zlib=$ZLIB_VERSION");
    assert_eq!(update_dockerfile(&source(from), from, to)?, source(to));
    for bad in [
        "ZLIB_VERSION=2;id",
        "ZLIB_VERSION=$(id)",
        "OTHER_VERSION=2",
        "ZLIB_VERSION=2/../foo",
    ] {
        assert!(update_dockerfile(&source(from), from, bad).is_err());
    }
    for command in [
        "echo zlib=1",
        "apk add curl # zlib=1",
        "apk add curl && echo zlib=1",
        "apk add zlib=1 zlib=2",
    ] {
        assert!(
            update_dockerfile(&format!("FROM base\nRUN {command}"), "zlib=1", "zlib=2").is_err()
        );
    }
    for tail in [
        "RUN echo $ZLIB_VERSION",
        "FROM other\nRUN apk add zlib=$ZLIB_VERSION",
        "ENV ZLIB_VERSION=1\nRUN apk add zlib=$ZLIB_VERSION",
    ] {
        assert!(update_dockerfile(&format!("FROM base\nARG {from}\n{tail}"), from, to).is_err());
    }
    Ok(())
}

#[test]
fn rejects_partial_edits_when_another_install_is_ambiguous() {
    for command in [
        "apk add zlib=1 && echo done",
        "apt-get install 'zlib=1'",
        "apt-get -y install zlib=1",
        "apk add zlib=1; echo done",
    ] {
        let source = format!("FROM base\nRUN apk add zlib=1\nRUN {command}\n");
        assert!(update_dockerfile(&source, "zlib=1", "zlib=2").is_err());
    }
}
