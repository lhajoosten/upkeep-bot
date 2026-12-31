use super::Failure;
use ureq::http::HeaderMap;
use url::Url;

pub(super) fn invalid() -> Failure {
    Failure::new(5, "GitHub result was paginated; state is ambiguous")
}

pub(super) fn error(status: u16, h: &HeaderMap) -> Failure {
    let delay = h
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let reason = match (status, delay) {
        (_, Some(seconds)) => format!("defer for at least {seconds}s"),
        (429, _) => "rate limited; defer until reset".into(),
        (403, _) if h.get("x-ratelimit-remaining").is_some_and(|v| v == "0") => {
            "rate limited; defer until reset".into()
        }
        (403 | 404, _) => "verify installation permissions and visibility".into(),
        _ => "defer and inspect".into(),
    };
    Failure::new(
        5,
        format!("GitHub request returned HTTP {status}; {reason}"),
    )
}

// Follow only page numbers. Never send a credential to a URL supplied by the server.
pub(super) fn next(
    headers: &HeaderMap,
    endpoint: &str,
    filters: &[(&str, &str)],
    page: Option<u32>,
) -> Result<bool, Failure> {
    let mut seen = std::collections::BTreeSet::new();
    let mut more = false;
    for value in headers.get_all("link") {
        let current = page.ok_or_else(invalid)?;
        let raw = value.to_str().map_err(|_| invalid())?;
        for link in raw.split(',') {
            let (dest, rel) = link.trim().split_once(">; rel=").ok_or_else(invalid)?;
            let number = page_number(dest, endpoint, filters)?;
            if !seen.insert(rel) {
                return Err(invalid());
            }
            if let Some(last) = relation(rel, number, current)? {
                more = last;
            }
        }
    }
    let next = seen.contains("\"next\"");
    if seen.contains("\"last\"") && more != next {
        return Err(invalid());
    }
    Ok(next)
}

fn relation(rel: &str, number: u32, current: u32) -> Result<Option<bool>, Failure> {
    match rel {
        "\"next\"" if number == current + 1 => {}
        "\"first\"" if number == 1 => {}
        "\"prev\"" if number + 1 == current => {}
        "\"last\"" if number >= current => return Ok(Some(number > current)),
        _ => return Err(invalid()),
    }
    Ok(None)
}

fn page_number(dest: &str, endpoint: &str, filters: &[(&str, &str)]) -> Result<u32, Failure> {
    let raw = dest.strip_prefix('<').ok_or_else(invalid)?;
    let url = Url::parse(raw).map_err(|_| invalid())?;
    if raw.split('?').next() != Some(endpoint) || url.fragment().is_some() {
        return Err(invalid());
    }
    let mut expected = filters.to_vec();
    let mut page = None;
    for (name, value) in url.query_pairs() {
        if name == "page" && page.is_none() {
            page = Some(value.parse::<u32>().map_err(|_| invalid())?);
        } else {
            let index = expected
                .iter()
                .position(|p| *p == (name.as_ref(), value.as_ref()))
                .ok_or_else(invalid)?;
            expected.swap_remove(index);
        }
    }
    page.filter(|n| *n > 0 && *n < u32::MAX && expected.is_empty())
        .ok_or_else(invalid)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn guarded_pages_preserve_repository_and_filters() {
        let url = "https://api.github.com/repos/o/r/pulls";
        let check = |v: &str, page| {
            let mut h = HeaderMap::new();
            h.insert("link", v.parse().unwrap());
            next(&h, url, &[("head", "o:a"), ("state", "all")], page).ok()
        };
        let link =
            |n: u32, rel: &str| format!("<{url}?page={n}&state=all&head=o%3Aa>; rel=\"{rel}\"");
        let good = link(2, "next");
        assert_eq!(check(&good, Some(1)), Some(true));
        assert_eq!(
            check(&format!("{good}, {}", link(4, "last")), Some(1)),
            Some(true)
        );
        assert_eq!(
            check(
                &format!("{}, {}", link(1, "prev"), link(1, "first")),
                Some(2)
            ),
            Some(false)
        );
        assert_eq!(check(&good, None), None);
        for bad in [
            good.replace("github.com", "invalid"),
            good.replace("all", "open"),
            good.replace("&state=all", ""),
            good.replace("page=2", "page=2&page=2"),
            good.replace("page=2", "page=no"),
            good.replace(">;", "#x>;"),
            format!("{good},{good}"),
            link(1, "next"),
            link(1, "unknown"),
            link(3, "last"),
            link(2, "prev"),
            "invalid".into(),
        ] {
            assert_eq!(check(&bad, Some(1)), None);
        }
    }
    #[test]
    fn refusal_defers_without_exposing_headers() {
        let mut h = HeaderMap::new();
        for code in [403, 404, 429, 503] {
            assert!(error(code, &h).message.contains(&code.to_string()));
        }
        h.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert!(error(403, &h).message.contains("rate limited"));
        h.insert("retry-after", "45".parse().unwrap());
        assert!(error(429, &h).message.contains("45s"));
    }
}
