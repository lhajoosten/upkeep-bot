//! Explicit runner-owned trust roots for opt-in HTTPS adapters.
use super::pr_context;
use std::path::Path;

pub(super) fn trusted_roots(path: &Path) -> Result<ureq::tls::RootCerts, &'static str> {
    use ureq::tls::{PemItem, parse_pem};
    const INVALID: &str = "invalid trusted CA bundle";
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
