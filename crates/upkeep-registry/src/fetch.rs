//! Bounded GET requests to the public package registries.
use crate::{MAX_METADATA_BYTES, MAX_NPM_METADATA_BYTES};
use pep508_rs::PackageName;
use std::time::Duration;
use thiserror::Error;

/// Failures exclude URLs, headers and response contents.
#[derive(Debug, Error)]
pub enum FetchError {
    /// Unsupported package identifier.
    #[error("invalid registry package name")]
    InvalidName,
    /// Registry has no such package.
    #[error("package missing from registry")]
    Missing,
    /// A response crossed the body-size budget.
    #[error("registry response exceeds its bounded metadata limit")]
    TooLarge,
    /// A deadline, throttle or server failure may clear on retry.
    #[error("temporary registry failure")]
    Temporary,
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

/// Public registry endpoint and its package-path conventions.
#[derive(Debug, Copy, Clone)]
pub enum Registry {
    /// npm full packument.
    Npm,
    /// PyPI project JSON.
    Pypi,
    /// Python Simple Repository API JSON.
    PythonSimple,
    /// crates.io package detail.
    Cargo,
}

impl Registry {
    fn endpoint(self, name: &str) -> Result<(&'static str, String), FetchError> {
        match self {
            Self::Npm => Ok((
                "https://registry.npmjs.org",
                format!("/{}", npm_path(name)?),
            )),
            Self::Pypi => {
                let name: PackageName = name.parse().map_err(|_| FetchError::InvalidName)?;
                Ok(("https://pypi.org", format!("/pypi/{name}/json")))
            }
            Self::PythonSimple => {
                let name: PackageName = name.parse().map_err(|_| FetchError::InvalidName)?;
                Ok(("https://pypi.org/simple", format!("/{name}/")))
            }
            Self::Cargo
                if !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) =>
            {
                Ok(("https://crates.io", format!("/api/v1/crates/{name}")))
            }
            Self::Cargo => Err(FetchError::InvalidName),
        }
    }

    /// Fetch metadata from the public origin or a loopback-only recording server.
    pub fn fetch(self, name: &str, replay_port: Option<u16>) -> Result<Vec<u8>, FetchError> {
        let (origin, path) = self.endpoint(name)?;
        let url = match replay_port {
            Some(port) => format!("http://127.0.0.1:{port}{path}"),
            None => format!("{origin}{path}"),
        };
        get_with_accept(
            &url,
            Duration::from_secs(15),
            None,
            matches!(self, Self::PythonSimple),
            if matches!(self, Self::Npm) {
                MAX_NPM_METADATA_BYTES
            } else {
                MAX_METADATA_BYTES
            },
        )
    }
}

/// Fetch from a trusted runner endpoint using the ecosystem's metadata path.
/// The endpoint must be HTTPS, except for loopback HTTP fixtures. Credentials
/// are sent only to this endpoint and redirects are disabled.
pub fn from_endpoint(
    registry: Registry,
    name: &str,
    endpoint: &str,
    authorization: Option<&str>,
) -> Result<Vec<u8>, FetchError> {
    let parsed = url::Url::parse(endpoint).map_err(|_| FetchError::Request)?;
    let loopback = parsed
        .host_str()
        .is_some_and(|h| h == "127.0.0.1" || h == "[::1]");
    if !(parsed.scheme() == "https" || parsed.scheme() == "http" && loopback)
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(FetchError::Request);
    }
    let (_, path) = registry.endpoint(name)?;
    let url = format!("{}{}", endpoint.trim_end_matches('/'), path);
    get_with_accept(
        &url,
        Duration::from_secs(15),
        authorization,
        matches!(registry, Registry::PythonSimple),
        MAX_METADATA_BYTES,
    )
}

/// Fetch full npm metadata, including its publication-time map.
pub fn npm(name: &str) -> Result<Vec<u8>, FetchError> {
    Registry::Npm.fetch(name, None)
}

/// Fetch PyPI project metadata under the normalized project identity.
pub fn pypi(name: &str) -> Result<Vec<u8>, FetchError> {
    Registry::Pypi.fetch(name, None)
}

fn transport_error(error: ureq::Error) -> FetchError {
    match error {
        ureq::Error::StatusCode(404) => FetchError::Missing,
        ureq::Error::BodyExceedsLimit(_) => FetchError::TooLarge,
        ureq::Error::Timeout(_)
        | ureq::Error::ConnectionFailed
        | ureq::Error::HostNotFound
        | ureq::Error::StatusCode(408 | 429 | 500..=599) => FetchError::Temporary,
        ureq::Error::Io(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::UnexpectedEof
            ) =>
        {
            FetchError::Temporary
        }
        _ => FetchError::Request,
    }
}

#[cfg(test)]
fn get(url: &str, timeout: Duration, authorization: Option<&str>) -> Result<Vec<u8>, FetchError> {
    get_with_accept(url, timeout, authorization, false, MAX_METADATA_BYTES)
}

fn get_with_accept(
    url: &str,
    timeout: Duration,
    authorization: Option<&str>,
    simple: bool,
    limit: usize,
) -> Result<Vec<u8>, FetchError> {
    let deadline = std::time::Instant::now() + timeout;
    let request = |remaining| {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(remaining))
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .new_agent();
        let mut request = agent
            .get(url)
            .header(
                "Accept",
                if simple {
                    "application/vnd.pypi.simple.v1+json"
                } else {
                    "application/json"
                },
            )
            .header(
                "User-Agent",
                "upkeep (https://github.com/lhajoosten/upkeep-bot)",
            );
        if let Some(value) = authorization {
            request = request.header("Authorization", value);
        }
        request.call().map_err(transport_error)
    };
    let mut response = request(timeout)?;
    // Retry one transient gateway failure within the original wall-clock budget.
    // Leave server-directed backoff to the caller's next scheduled run.
    if matches!(response.status().as_u16(), 502..=504)
        && !response.headers().contains_key("Retry-After")
    {
        drop(response);
        let wait = Duration::from_millis(100);
        if deadline.saturating_duration_since(std::time::Instant::now()) <= wait {
            return Err(FetchError::Temporary);
        }
        std::thread::sleep(wait);
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .ok_or(FetchError::Temporary)?;
        response = request(remaining)?;
    }
    read_metadata(response, simple, limit)
}

fn read_metadata(
    mut response: ureq::http::Response<ureq::Body>,
    simple: bool,
    limit: usize,
) -> Result<Vec<u8>, FetchError> {
    if response.status().as_u16() != 200 {
        return Err(transport_error(ureq::Error::StatusCode(
            response.status().as_u16(),
        )));
    }
    if simple
        && !response
            .headers()
            .get("Content-Type")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|v| {
                v.trim()
                    .eq_ignore_ascii_case("application/vnd.pypi.simple.v1+json")
            })
    {
        return Err(FetchError::Request);
    }
    if response
        .headers()
        .get("Content-Length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|length| length > limit as u64)
    {
        return Err(FetchError::TooLarge);
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| match transport_error(e.into()) {
            FetchError::Request => FetchError::Body,
            other => other,
        })?;
    if bytes.len() > limit {
        return Err(FetchError::TooLarge);
    }
    Ok(bytes)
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
    fn public_npm_has_a_larger_but_bounded_metadata_budget()
    -> Result<(), Box<dyn std::error::Error>> {
        // The real Vite packument is approximately 39 MB, above the old 24 MiB cap.
        let bytes = vec![b' '; 40 * 1024 * 1024];
        let response =
            ureq::http::Response::builder().body(ureq::Body::builder().data(bytes.clone()))?;
        assert_eq!(
            read_metadata(response, false, MAX_NPM_METADATA_BYTES)?.len(),
            bytes.len()
        );
        let response = ureq::http::Response::builder().body(ureq::Body::builder().data(bytes))?;
        assert!(matches!(
            read_metadata(response, false, MAX_METADATA_BYTES),
            Err(FetchError::TooLarge)
        ));
        let response = ureq::http::Response::builder()
            .header("Content-Length", MAX_NPM_METADATA_BYTES + 1)
            .body(ureq::Body::builder().data(b"{}"))?;
        assert!(matches!(
            read_metadata(response, false, MAX_NPM_METADATA_BYTES),
            Err(FetchError::TooLarge)
        ));
        Ok(())
    }

    #[test]
    fn enforces_the_decoded_body_limit_even_without_content_length()
    -> Result<(), Box<dyn std::error::Error>> {
        let response =
            ureq::http::Response::builder().body(ureq::Body::builder().data(b"12345678"))?;
        assert_eq!(read_metadata(response, false, 8)?, b"12345678");
        let response =
            ureq::http::Response::builder().body(ureq::Body::builder().data(b"123456789"))?;
        assert!(matches!(
            read_metadata(response, false, 8),
            Err(FetchError::TooLarge)
        ));
        Ok(())
    }

    #[test]
    fn simple_metadata_accepts_media_type_parameters() -> Result<(), Box<dyn std::error::Error>> {
        let response = ureq::http::Response::builder()
            .header(
                "Content-Type",
                "Application/Vnd.Pypi.Simple.V1+Json; charset=utf-8",
            )
            .body(ureq::Body::builder().data(b"{}"))?;
        assert_eq!(read_metadata(response, true, MAX_METADATA_BYTES)?, b"{}");
        Ok(())
    }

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
            let result = get(&format!("http://{addr}/package"), timeout, None);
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
    fn retries_gateway_failure_once() -> Result<(), Box<dyn std::error::Error>> {
        let server = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = server.local_addr()?;
        let handle = thread::spawn(move || -> std::io::Result<()> {
            for status in ["503 Unavailable", "200 OK"] {
                let (mut stream, _) = server.accept()?;
                for line in BufReader::new(&stream).lines() {
                    if line?.is_empty() {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]"
                )?;
            }
            Ok(())
        });
        let data = get(
            &format!("http://{addr}/package"),
            Duration::from_secs(3),
            None,
        )?;
        handle.join().map_err(|_| "fixture server failed")??;
        assert_eq!(data, b"[]");
        Ok(())
    }

    #[test]
    fn simple_fetch_rejects_redirects_and_wrong_content_type()
    -> Result<(), Box<dyn std::error::Error>> {
        for response in [
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\n\r\n{}",
        ] {
            let server = TcpListener::bind(("127.0.0.1", 0))?;
            let addr = server.local_addr()?;
            let handle = thread::spawn(move || -> std::io::Result<()> {
                let (mut stream, _) = server.accept()?;
                let lines: Vec<_> = BufReader::new(&stream)
                    .lines()
                    .take_while(|line| line.as_ref().is_ok_and(|s| !s.is_empty()))
                    .collect::<Result<_, _>>()?;
                assert!(lines.iter().any(|line| {
                    line.eq_ignore_ascii_case("accept: application/vnd.pypi.simple.v1+json")
                }));
                assert!(
                    lines
                        .iter()
                        .any(|line| line.eq_ignore_ascii_case("authorization: Bearer fixture"))
                );
                stream.write_all(response.as_bytes())
            });
            assert!(
                get_with_accept(
                    &format!("http://{addr}/simple"),
                    Duration::from_secs(3),
                    Some("Bearer fixture"),
                    true,
                    MAX_METADATA_BYTES
                )
                .is_err()
            );
            handle.join().map_err(|_| "fixture server failed")??;
        }
        Ok(())
    }

    #[test]
    fn rejects_non_success_oversize_and_stalled_body() -> Result<(), Box<dyn std::error::Error>> {
        assert!(matches!(
            replay("404 Not Found", 0, b"", false)?,
            Err(FetchError::Missing)
        ));
        assert!(matches!(
            replay("200 OK", MAX_METADATA_BYTES + 1, b"", false)?,
            Err(FetchError::TooLarge)
        ));
        let start = std::time::Instant::now();
        assert!(matches!(
            replay("200 OK", 1, b"", true)?,
            Err(FetchError::Temporary)
        ));
        assert!(start.elapsed() < Duration::from_secs(3));
        Ok(())
    }
}
