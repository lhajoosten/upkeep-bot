//! Read Azure repository state through the fixed service origin or a loopback replay.
use super::{Failure, Target};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::Duration;

pub(super) struct Remote {
    agent: ureq::Agent,
    repository: String,
    bearer: Option<String>,
}

#[derive(Deserialize)]
struct Page<T> {
    value: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ref {
    name: String,
    object_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    pull_request_id: u64,
    source_ref_name: String,
    target_ref_name: String,
    status: String,
}

#[derive(Serialize)]
pub(super) struct Observation {
    base_head: String,
    source_head: Option<String>,
    active_pull_request: Option<u64>,
}

impl Remote {
    pub(super) fn new(target: &Target, port: Option<u16>) -> Result<Self, Failure> {
        let (origin, bearer) = match port {
            Some(port) => (format!("http://127.0.0.1:{port}"), None),
            None => (
                "https://dev.azure.com".to_owned(),
                Some(
                    std::env::var("UPKEEP_AZURE_TOKEN")
                        .ok()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 16384
                                && s.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .ok_or_else(|| Failure::new(5, "provide a scoped Azure bearer token"))?,
                ),
            ),
        };
        Ok(Self {
            agent: ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(15)))
                .http_status_as_error(false)
                .build()
                .new_agent(),
            repository: format!(
                "{origin}/{}/{}/_apis/git/repositories/{}",
                target.organization, target.project_id, target.repository_id
            ),
            bearer,
        })
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, Failure> {
        let mut req = self
            .agent
            .get(format!("{}/{}", self.repository, path))
            .query("api-version", "7.1")
            .header("Accept", "application/json");
        for (key, value) in query {
            req = req.query(*key, *value);
        }
        if let Some(token) = &self.bearer {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = req
            .call()
            .map_err(|_| Failure::new(5, "Azure request failed"))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(Failure::new(
                5,
                format!("Azure read returned HTTP {status}"),
            ));
        }
        if response.headers().contains_key("x-ms-continuationtoken") {
            return Err(Failure::new(
                5,
                "Azure result was paginated; ownership is ambiguous",
            ));
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|_| Failure::new(5, "could not read bounded Azure response"))?;
        serde_json::from_slice(&bytes).map_err(|_| Failure::new(5, "invalid Azure response"))
    }

    fn head(&self, name: &str) -> Result<Option<String>, Failure> {
        let filter = name
            .strip_prefix("refs/")
            .ok_or_else(|| Failure::new(5, "invalid ref"))?;
        let page: Page<Ref> = self.get("refs", &[("filter", filter)])?;
        let mut matched = page
            .value
            .into_iter()
            .filter(|reference| reference.name == name);
        let first = matched.next().map(|reference| reference.object_id);
        if matched.next().is_some()
            || first
                .as_ref()
                .is_some_and(|id| id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Failure::new(5, "invalid Azure ref result"));
        }
        Ok(first)
    }

    pub(super) fn observe(
        &self,
        base: &str,
        source: &str,
        expected: &str,
    ) -> Result<Observation, Failure> {
        let base_head = self
            .head(base)?
            .ok_or_else(|| Failure::new(5, "Azure target branch does not exist"))?;
        if !base_head.eq_ignore_ascii_case(expected) {
            return Err(Failure::new(
                5,
                "Azure base advanced; regenerate the plan and patch",
            ));
        }
        let source_head = self.head(source)?;
        let page: Page<Pull> = self.get(
            "pullrequests",
            &[
                ("searchCriteria.sourceRefName", source),
                ("searchCriteria.targetRefName", base),
                ("searchCriteria.status", "active"),
            ],
        )?;
        let active_pull_request = match &page.value[..] {
            [] => None,
            [pr] if pr.source_ref_name == source
                && pr.target_ref_name == base
                && pr.status == "active"
                && pr.pull_request_id > 0
                && source_head.is_some() =>
            {
                Some(pr.pull_request_id)
            }
            _ => return Err(Failure::new(5, "conflicting Azure pull request state")),
        };
        Ok(Observation {
            base_head,
            source_head,
            active_pull_request,
        })
    }
}
