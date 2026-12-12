//! Optional selection among already verified public URLs. Replays use the saved
//! plan. The model sees only candidate categories and returns numeric positions.
use super::{Decision, Entry, Failure, Releases};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use upkeep_registry::github::{self, Candidate};

#[derive(clap::Args)]
pub(super) struct LinkOptions {
    /// Ask Foundry to select among ambiguous, verified public npm release links.
    #[arg(long, requires_all = ["github_releases", "foundry_resource", "foundry_deployment"])]
    ai_release_links: bool,
    /// Trusted Azure OpenAI resource name, without a domain.
    #[arg(long, requires = "ai_release_links")]
    foundry_resource: Option<String>,
    /// Trusted Azure OpenAI deployment name.
    #[arg(long, requires = "ai_release_links")]
    foundry_deployment: Option<String>,
}

const MAX_GAPS: usize = 16;
type Key = (String, String);

pub(super) struct Batch<'a> {
    options: &'a LinkOptions,
    gaps: BTreeMap<Key, Vec<Candidate>>,
}

fn missing(entry: &Entry) -> Option<Key> {
    let Decision::UpdateCandidate {
        target,
        release_notes: None,
        policy,
        ..
    } = &entry.decision
    else {
        return None;
    };
    (entry.feed == Some("public")
        && entry.declaration.ecosystem == upkeep_core::Ecosystem::Npm
        && *policy != upkeep_config::Action::Skip)
        .then(|| (entry.declaration.name.clone(), target.clone()))
}

impl<'a> Batch<'a> {
    pub(super) fn new(options: &'a LinkOptions, github: &mut github::Releases) -> Self {
        if options.ai_release_links {
            github.enable_alternatives();
        }
        Self {
            options,
            gaps: BTreeMap::new(),
        }
    }

    pub(super) fn record(
        &mut self,
        entries: &[Entry],
        releases: Option<&Result<Releases, Failure>>,
    ) {
        if !self.options.ai_release_links || self.gaps.len() >= MAX_GAPS {
            return;
        }
        let Some(Ok(Releases::Npm(releases, _))) = releases else {
            return;
        };
        let choices: BTreeMap<_, _> = releases
            .iter()
            .filter(|r| r.link_candidates.len() > 1)
            .map(|r| (r.published_version.as_str(), &r.link_candidates))
            .collect();
        for key in entries.iter().filter_map(missing) {
            if let Some(candidates) = choices.get(key.1.as_str()) {
                self.gaps
                    .entry(key)
                    .or_insert_with(|| (*candidates).clone());
                if self.gaps.len() == MAX_GAPS {
                    break;
                }
            }
        }
    }

    pub(super) fn fill(
        self,
        entries: &mut [Entry],
        send: impl FnOnce(&str, Value) -> Result<String, String>,
    ) {
        if self.gaps.is_empty() {
            return;
        }
        let Some(resource) = &self.options.foundry_resource else {
            return;
        };
        let Some(deployment) = &self.options.foundry_deployment else {
            return;
        };
        let request = payload(deployment, self.gaps.values().collect());
        let result = send(resource, request).and_then(|text| self.selected(&text));
        let links = match result {
            Ok(links) => links,
            Err(reason) => {
                eprintln!(
                    "Foundry link selection unavailable ({reason}). Keeping deterministic links."
                );
                return;
            }
        };
        for entry in entries {
            if let Some(key) = missing(entry)
                && let Some(url) = links.get(&key)
                && let Decision::UpdateCandidate { release_notes, .. } = &mut entry.decision
            {
                *release_notes = Some(url.to_string());
            }
        }
    }

    fn selected(&self, text: &str) -> Result<BTreeMap<&Key, &str>, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Answer {
            choices: Vec<usize>,
        }
        let invalid = || "invalid link indexes".to_string();
        let answer: Answer = serde_json::from_str(text).map_err(|_| invalid())?;
        if answer.choices.len() != self.gaps.len() {
            return Err(invalid());
        }
        let mut selected = BTreeMap::new();
        for ((key, choices), index) in self.gaps.iter().zip(answer.choices) {
            if index != 0 {
                let link = choices.get(index - 1).ok_or_else(invalid)?;
                selected.insert(key, link.url());
            }
        }
        Ok(selected)
    }
}

fn payload(deployment: &str, groups: Vec<&Vec<Candidate>>) -> Value {
    json!({
        "model":deployment,"reasoning_effort":"low","max_completion_tokens":768,"store":false,
        "response_format":{"type":"json_object"},
        "messages":[
            {"role":"developer","content":"Select the most relevant release link in each group of exact-version candidates. Prefer package-qualified evidence, published release tags and precise line anchors. Return only JSON with a choices array containing one integer per group in input order. Use the one-based candidate position, or zero to abstain when uncertain. Never return text or URLs."},
            {"role":"user","content":json!(groups).to_string()}
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_confined_to_the_ordered_verified_candidates()
    -> Result<(), Box<dyn std::error::Error>> {
        let options = LinkOptions {
            ai_release_links: true,
            foundry_resource: Some("test".into()),
            foundry_deployment: Some("fixture".into()),
        };
        let commit = "a".repeat(40);
        let snapshot = json!({"schema_version":1,"sources":{
            "org/secret":{"commit":null,"entries":["1.2.3","v1.2.3"],"rejected":0},
            "org/secret/History.md":{"commit":commit,"entries":["1.2.3"],"lines":[7],"rejected":0}
        },"unavailable":[],"rate_limited":false});
        let mut index = github::Releases::parse(&serde_json::to_vec(&snapshot)?)?;
        let mut batch = Batch::new(&options, &mut index);
        let parsed = upkeep_registry::npm::parse_with_releases("hiddenpkg",br#"{"name":"hiddenpkg","versions":{"1.2.3":{"repository":"https://github.com/org/secret"}},"time":{}}"#, &index)?;
        let key = ("hiddenpkg".to_owned(), "1.2.3".to_owned());
        batch
            .gaps
            .insert(key.clone(), parsed[0].link_candidates.clone());
        let request = payload("fixture", batch.gaps.values().collect());
        for private in ["1.2.3", "org/secret", "hiddenpkg", "https://", &commit] {
            assert!(!request.to_string().contains(private));
        }
        let body =
            json!({"choices":[{"finish_reason":"stop","message":{"content":"{\"choices\":[3]}"}}]})
                .to_string();
        let reply = crate::foundry::tests::round_trip("200 OK", body, request)??;
        assert_eq!(
            batch.selected(&reply)?[&key],
            format!("https://github.com/org/secret/blob/{commit}/History.md#L7")
        );
        assert!(batch.selected(r#"{"choices":[0]}"#)?.is_empty());
        for invalid in [
            r#"{"choices":[4]}"#,
            r#"{"choices":[-1]}"#,
            r#"{"choices":[]}"#,
            r#"{"choices":[1,2]}"#,
            r#"{"choices":[1],"url":"https://example.org"}"#,
            r#"{"choices":["https://example.org"]}"#,
        ] {
            assert!(batch.selected(invalid).is_err());
        }
        Ok(())
    }
}
