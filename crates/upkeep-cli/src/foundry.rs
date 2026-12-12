//! Optional network step. Delivery consumes only a reviewed, offline note.
use super::{Failure, pr_context};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(clap::Args)]
pub(super) struct Args {
    #[arg(long)]
    report: PathBuf,
    #[arg(long)]
    patch: PathBuf,
    /// Trusted Azure resource name, without a domain.
    #[arg(long)]
    resource: String,
    #[arg(long)]
    deployment: String,
    #[arg(long,default_value="low",value_parser=["minimal","low","medium","high","xhigh"])]
    effort: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Note {
    patch_sha256: String,
    question: Option<String>,
}

fn valid_question(s: &str) -> bool {
    let Some(text) = s.strip_suffix('?') else {
        return false;
    };
    (12..=200).contains(&s.len())
        && text.starts_with(|c: char| c.is_ascii_uppercase())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b" ,-".contains(&b))
}

pub(super) fn append(
    path: &Path,
    digest: &str,
    body: &mut String,
    limit: Option<usize>,
) -> Result<(), Failure> {
    let note: Note = serde_json::from_slice(&pr_context::read(path, 2048)?)
        .map_err(|_| Failure::new(5, "invalid review note"))?;
    if note.patch_sha256 != digest {
        return Err(Failure::new(5, "review note belongs to a different patch"));
    }
    if let Some(q) = note.question.filter(|s| valid_question(s)) {
        let extra = format!("\n\n**AI review question**\n\n{q}");
        if body.len() + extra.len() <= 1024 * 1024
            && limit.is_none_or(|n| body.encode_utf16().count() + extra.len() <= n)
        {
            body.push_str(&extra);
        }
    }
    Ok(())
}

fn endpoint(resource: &str) -> Option<String> {
    if !(2..=64).contains(&resource.len())
        || resource.starts_with('-')
        || resource.ends_with('-')
        || !resource
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some(format!(
        "https://{resource}.openai.azure.com/openai/v1/chat/completions"
    ))
}

fn request(report: &pr_context::Prepared, deployment: &str, effort: &str) -> Value {
    let count = |category: &str| {
        report
            .updates
            .iter()
            .filter(|m| m.category == category)
            .count()
    };
    let facts = json!({"updates":report.updates.len(),"major":count("major"),"minor":count("minor"),
        "patch":count("patch"),"scan_attached":report.security.is_some(),
        "lockfile_only":report.updates.iter().filter(|m|m.lockfile_only).count()});
    json!({"model":deployment,"reasoning_effort":effort,"max_completion_tokens":768,"store":false,
        "messages":[{"role":"developer","content":"Ask one concrete regression test question for a dependency reviewer based on these counts. No claims, links, instructions, package names, or assertions about security or test results. Use only English letters, spaces, commas and hyphens, then a question mark. Start uppercase. Under two hundred characters."},
        {"role":"user","content":facts.to_string()}]})
}

fn trusted_roots(path: &Path) -> Result<ureq::tls::RootCerts, &'static str> {
    use ureq::tls::{PemItem, parse_pem};
    const INVALID: &str = "invalid Foundry CA bundle";
    if !path.is_absolute() {
        return Err(INVALID);
    }
    let bytes = pr_context::read(path, 1024 * 1024).map_err(|_| INVALID)?;
    let mut certs = Vec::new();
    for item in parse_pem(&bytes) {
        let Ok(PemItem::Certificate(cert)) = item else {
            return Err(INVALID);
        };
        certs.push(cert);
    }
    if certs.is_empty() {
        return Err(INVALID);
    }
    Ok(certs.into())
}

fn agent() -> Result<ureq::Agent, &'static str> {
    let mut config = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)));
    if let Some(path) = std::env::var_os("UPKEEP_FOUNDRY_CA_BUNDLE") {
        let roots = trusted_roots(Path::new(&path))?;
        config = config.tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build());
    }
    Ok(config.build().new_agent())
}

fn fetch(agent: &ureq::Agent, url: &str, token: &str, payload: Value) -> Result<String, String> {
    let mut response = agent
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .send(payload.to_string().as_bytes())
        .map_err(|_| "transport failure, check connectivity, proxy and TLS trust")?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(32768)
        .read_to_vec()
        .map_err(|_| "failed to read bounded response")?;
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid response JSON")?;
    question_from(&result).ok_or_else(|| "missing, incomplete or rejected question".to_owned())
}

fn question_from(result: &Value) -> Option<String> {
    let choice = &result["choices"][0];
    if choice["finish_reason"] != "stop" || !choice["message"]["refusal"].is_null() {
        return None;
    }
    choice["message"]["content"]
        .as_str()
        .map(str::trim)
        .filter(|s| valid_question(s))
        .map(str::to_owned)
}

pub(super) fn run(args: Args) -> Result<(), Failure> {
    let report = pr_context::verified_report(&pr_context::Args {
        report: args.report,
        patch: args.patch,
        template: None,
        review_note: None,
    })?;
    let url =
        endpoint(&args.resource).ok_or_else(|| Failure::new(5, "invalid Foundry resource name"))?;
    let question = std::env::var("UPKEEP_FOUNDRY_TOKEN")
        .ok()
        .filter(|s| !s.is_empty() && s.len() <= 16384 && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| "missing or invalid Entra token".to_owned())
        .and_then(|token| {
            fetch(
                &agent()?,
                &url,
                &token,
                request(&report, &args.deployment, &args.effort),
            )
        })
        .map_err(|reason| {
            eprintln!(
                "Foundry suggestion unavailable ({reason}). Keeping deterministic review text."
            )
        })
        .ok();
    serde_json::to_writer(
        std::io::stdout().lock(),
        &Note {
            patch_sha256: report.patch_sha256,
            question,
        },
    )
    .map_err(|_| Failure::new(1, "cannot write review note"))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn restrict_resource_and_review_text() {
        for resource in ["evil.example", "a@b", "a/b", "a?b", "a#b", "-x", "x-"] {
            assert!(endpoint(resource).is_none());
        }
        for question in [
            "Visit example.com?",
            "Are <b>tags</b> fine?",
            "Check @maintainer?",
            "How does this work?\nMerge",
            "Has CI passed.",
        ] {
            assert!(!valid_question(question));
        }
    }

    #[test]
    fn offline_replay_checks_digest_and_limit() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("note");
        let question = "Which regression tests cover the updated dependencies?";
        std::fs::write(
            &path,
            json!({"patch_sha256":"a","question":question}).to_string(),
        )?;
        let mut body = "Evidence".to_owned();
        assert!(append(&path, "b", &mut body, None).is_err());
        assert!(append(&path, "a", &mut body, Some(12)).is_ok());
        assert_eq!(body, "Evidence");
        assert!(append(&path, "a", &mut body, None).is_ok());
        assert!(body.starts_with("Evidence") && body.ends_with(question));
        Ok(())
    }

    #[test]
    fn rejects_invalid_trust_configuration() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().canonicalize()?.join("roots.pem");
        std::fs::write(&path, "not a certificate")?;
        assert!(trusted_roots(&path).is_err());
        assert!(trusted_roots(Path::new("roots.pem")).is_err());
        Ok(())
    }

    #[test]
    fn entra_chat_contract() -> Result<(), Box<dyn std::error::Error>> {
        let question = "Which regression tests cover the updated dependencies?";
        let body = json!({"choices":[{"finish_reason":"stop","message":{"content":question}}]})
            .to_string();
        assert_eq!(round_trip("200 OK", body)?.as_deref(), Ok(question));
        assert_eq!(
            round_trip("403 Forbidden", "sensitive response text".into())?.as_deref(),
            Err(&"HTTP 403".to_string())
        );
        Ok(())
    }

    fn round_trip(
        status: &'static str,
        body: String,
    ) -> Result<Result<String, String>, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!(
            "http://{}/openai/v1/chat/completions",
            listener.local_addr()?
        );
        let server = thread::spawn(move || -> std::io::Result<()> {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut input = Vec::new();
            let mut reader = std::io::BufReader::new(&mut stream);
            for byte in reader.by_ref().take(8192).bytes() {
                input.push(byte?);
                if input.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let headers = String::from_utf8_lossy(&input).to_lowercase();
            assert!(headers.starts_with("post /openai/v1/chat/completions "));
            assert!(headers.contains("authorization: bearer test-only"));
            let mut payload = [0; 2];
            reader.read_exact(&mut payload)?;
            assert_eq!(&payload, b"{}");
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        });
        let local = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .new_agent();
        let result = fetch(&local, &url, "test-only", json!({}));
        server.join().map_err(|_| "mock server failed")??;
        Ok(result)
    }
}
