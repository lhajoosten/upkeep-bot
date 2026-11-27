//! Bounded GET requests to the public package registries.
use crate::MAX_METADATA_BYTES;
use pep508_rs::PackageName;
use std::time::Duration;
use thiserror::Error;

/// Failures exclude URLs, headers and response contents.
#[derive(Debug, Error)]
pub enum FetchError {
    /// Unsupported package identifier.
    #[error("invalid registry package name")]
    InvalidName,
    /// Registry was unreachable or rejected the request.
    #[error("registry request failed")]
    Request,
    /// The body exceeded a resource limit or could not be read.
    #[error("could not read bounded registry response")]
    Body,
}

fn npm_path(name: &str) -> Result<String, FetchError> {
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    };
    if name.len() <= 214 {
        if valid(name) {
            return Ok(name.to_owned());
        }
        if let Some((scope, base)) = name.strip_prefix('@').and_then(|s| s.split_once('/'))
            && valid(scope)
            && valid(base)
        {
            return Ok(format!("@{scope}%2F{base}"));
        }
    }
    Err(FetchError::InvalidName)
}

/// Fetch full npm metadata, including its publication-time map.
pub fn npm(name: &str) -> Result<Vec<u8>, FetchError> {
    get(
        &format!("https://registry.npmjs.org/{}", npm_path(name)?),
        Duration::from_secs(15),
    )
}

/// Fetch PyPI project metadata under the normalized project identity.
pub fn pypi(name: &str) -> Result<Vec<u8>, FetchError> {
    let name: PackageName = name.parse().map_err(|_| FetchError::InvalidName)?;
    get(
        &format!("https://pypi.org/pypi/{name}/json"),
        Duration::from_secs(15),
    )
}

fn get(url: &str, timeout: Duration) -> Result<Vec<u8>, FetchError> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .proxy(None)
        .max_redirects(0)
        .build()
        .new_agent();
    let mut response = agent
        .get(url)
        .header("Accept", "application/json")
        .call()
        .map_err(|_| FetchError::Request)?;
    if response.status().as_u16() != 200 {
        return Err(FetchError::Request);
    }
    response
        .body_mut()
        .with_config()
        .limit(MAX_METADATA_BYTES as u64)
        .read_to_vec()
        .map_err(|_| FetchError::Body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn checks_names_before_building_paths() {
        assert_eq!(npm_path("@team/lib").ok().as_deref(), Some("@team%2Flib"));
        for invalid in ["..", "@a/../x", "http://x", "a?b", "", "%2f", "@a/"] {
            assert!(npm_path(invalid).is_err());
        }
    }

    fn replay(
        status: &str,
        length: usize,
        body: &[u8],
        stall: bool,
    ) -> Result<Result<Vec<u8>, FetchError>, Box<dyn std::error::Error>> {
        let server = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = server.local_addr()?;
        let timeout = if stall {
            Duration::from_millis(150)
        } else {
            Duration::from_secs(3)
        };
        thread::scope(|scope| {
            let handle = scope.spawn(move || -> std::io::Result<()> {
                let (mut stream, _) = server.accept()?;
                let mut lines = BufReader::new(&stream).lines();
                assert_eq!(
                    lines.next().transpose()?.as_deref(),
                    Some("GET /package HTTP/1.1")
                );
                for line in lines {
                    if line?.is_empty() {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n"
                )?;
                stream.write_all(body)?;
                if stall {
                    thread::sleep(timeout * 3);
                    let _ = stream.write_all(b"x");
                }
                Ok(())
            });
            let result = get(&format!("http://{addr}/package"), timeout);
            handle.join().map_err(|_| "fixture server failed")??;
            Ok(result)
        })
    }

    #[test]
    fn replays_registry_responses_over_http() -> Result<(), Box<dyn std::error::Error>> {
        let npm = include_bytes!("../../../tests/fixtures/registry/npm/is-number.json");
        let pypi = include_bytes!("../../../tests/fixtures/registry/pypi/sampleproject.json");
        let bytes = replay("200 OK", npm.len(), npm, false)??;
        assert_eq!(crate::npm::parse_releases("is-number", &bytes)?.len(), 3);
        let bytes = replay("200 OK", pypi.len(), pypi, false)??;
        assert_eq!(
            crate::pypi::parse_releases("sampleproject", &bytes)?.len(),
            2
        );
        Ok(())
    }

    #[test]
    fn rejects_non_success_oversize_and_stalled_body() -> Result<(), Box<dyn std::error::Error>> {
        assert!(matches!(
            replay("404 Not Found", 0, b"", false)?,
            Err(FetchError::Request)
        ));
        assert!(matches!(
            replay("200 OK", MAX_METADATA_BYTES + 1, b"", false)?,
            Err(FetchError::Body)
        ));
        let start = std::time::Instant::now();
        assert!(replay("200 OK", 1, b"", true)?.is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
        Ok(())
    }
}
