//! Bounded, read-only discovery of GitHub job calls and Azure template repositories.
use super::{Dir, open_root, read_manifest};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_saphyr::Spanned;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use thiserror::Error;

const WORKFLOWS: &str = ".github/workflows";
const MAX_FILES: usize = 128;

/// Invalid or incomplete discovery must never supply a patch.
#[derive(Debug, Error)]
pub enum PinError {
    /// Directory, path or resource limit failure.
    #[error("cannot safely read workflow inputs within the scan boundary and limits")]
    Discovery,
    /// Invalid or ambiguous YAML.
    #[error("invalid, ambiguous or oversized workflow YAML")]
    Yaml,
}

/// Host of the dependency, independent of the consumer's hosting platform.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Host {
    /// Public GitHub repository.
    Github,
    /// Azure Repos repository in the consumer organization.
    AzureRepos,
}

/// The exact upstream file referenced by a job or template resource.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Source control service.
    pub host: Host,
    /// Owner/name or project/name.
    pub repository: String,
    /// Normalized upstream path.
    pub path: String,
}

/// Only literal immutable pins have a byte range suitable for a dry run.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Literal full commit.
    Pinned,
    /// Literal, verified same-repository reusable workflow call.
    Local,
    /// Branch, tag or implicit default.
    Floating,
    /// Unknown, indirect, computed or ambiguous reference.
    Unsupported,
}

/// One untrusted YAML reference. Never expose unsupported literal values.
#[derive(Debug, Serialize)]
pub struct Pin {
    /// One-based line number if the scalar was present.
    pub line: Option<u64>,
    /// Resolved source, absent for unsupported forms.
    pub source: Option<Source>,
    /// Repository-relative target of a verified local call.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_path: Option<String>,
    /// Whether this pin admits a dry run.
    pub status: Status,
    /// Full commit of a pinned source.
    pub commit: Option<String>,
    /// Zero-based byte offset of the commit in the original UTF-8 input.
    pub offset: Option<usize>,
}

/// Original bytes are retained only for verifying dry-run edit boundaries.
pub struct Workflow {
    /// References ordered by line.
    pub pins: Vec<Pin>,
    text: String,
}

impl Workflow {
    /// Borrow the exact YAML without re-reading a mutable checkout.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Debug for Workflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workflow")
            .field("pins", &self.pins)
            .finish_non_exhaustive()
    }
}

/// Scan top-level GitHub workflow files plus explicitly selected Azure YAML files.
pub fn discover(root: &Path, azure: &[String]) -> Result<BTreeMap<String, Workflow>, PinError> {
    if azure.len() > MAX_FILES {
        return Err(PinError::Discovery);
    }
    let (_, dir) = open_root(root).map_err(|_| PinError::Discovery)?;
    let mut paths = github_files(&dir)?;
    for path in azure {
        if !yaml_path(path) || paths.insert(path.clone(), true).is_some() {
            return Err(PinError::Discovery);
        }
    }
    if paths.len() > MAX_FILES {
        return Err(PinError::Discovery);
    }
    let mut result = BTreeMap::new();
    let mut total = 0;
    for (path, is_azure) in paths {
        let workflow = inspect(&dir, &path, is_azure)?;
        total += workflow.text.len();
        if total > 8 * 1024 * 1024 {
            return Err(PinError::Discovery);
        }
        result.insert(path, workflow);
    }
    Ok(result)
}

fn github_files(dir: &Dir) -> Result<BTreeMap<String, bool>, PinError> {
    if !has_workflows(dir)? {
        return Ok(BTreeMap::new());
    }
    let mut paths = BTreeMap::new();
    let entries = dir.read_dir(WORKFLOWS).map_err(|_| PinError::Discovery)?;
    for (i, entry) in entries.enumerate() {
        if i >= 1024 {
            return Err(PinError::Discovery);
        }
        let name = entry
            .map_err(|_| PinError::Discovery)?
            .file_name()
            .into_string()
            .map_err(|_| PinError::Discovery)?;
        if yaml(&name) {
            paths.insert(format!("{WORKFLOWS}/{name}"), false);
        }
    }
    Ok(paths)
}

fn inspect(dir: &Dir, path: &str, azure: bool) -> Result<Workflow, PinError> {
    if !yaml_path(path) {
        return Err(PinError::Discovery);
    }
    for parent in Path::new(path)
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
    {
        if !dir.symlink_metadata(parent).is_ok_and(|m| m.is_dir()) {
            return Err(PinError::Discovery);
        }
    }
    let text = read_manifest(dir, Path::new(path)).map_err(|_| PinError::Discovery)?;
    let mut pins = if azure {
        azure_pins(&text)?
    } else {
        github_pins(dir, &text)?
    };
    if pins.len() > 256 {
        return Err(PinError::Discovery);
    }
    pins.sort_by_key(|pin| pin.line);
    Ok(Workflow { pins, text })
}

/// Compare bounded, duplicate-key-checked GitHub reusable workflow interfaces.
/// Any interface change requires separate manual compatibility review.
pub fn same_github_call_interface(current: &str, target: &str) -> Result<bool, PinError> {
    fn interface(text: &str) -> Result<Value, PinError> {
        let document: Value = parse(text)?;
        match document.get("on") {
            Some(Value::String(event)) if event == "workflow_call" => Ok(Value::Null),
            Some(Value::Array(events))
                if events.iter().all(Value::is_string)
                    && events
                        .iter()
                        .any(|event| event.as_str() == Some("workflow_call")) =>
            {
                Ok(Value::Null)
            }
            Some(Value::Object(events)) => mapped_interface(events.get("workflow_call")),
            _ => Err(PinError::Yaml),
        }
    }
    fn mapped_interface(call: Option<&Value>) -> Result<Value, PinError> {
        match call {
            Some(Value::Object(interface)) if interface.is_empty() => Ok(Value::Null),
            Some(value @ (Value::Null | Value::Object(_))) => Ok(value.clone()),
            _ => Err(PinError::Yaml),
        }
    }
    Ok(interface(current)? == interface(target)?)
}

fn parse<'de, T: Deserialize<'de>>(text: &'de str) -> Result<T, PinError> {
    let options = serde_saphyr::options! {
        with_snippet: false,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
        reject_unsupported_tags: true,
        budget: serde_saphyr::budget! {
            max_documents: 1, max_depth: 32, max_aliases: 32,
            max_events: 50_000, max_total_scalar_bytes: 1024 * 1024,
        },
    };
    serde_saphyr::from_str_with_options(text, options).map_err(|_| PinError::Yaml)
}

fn yaml(s: &str) -> bool {
    s.ends_with(".yml") || s.ends_with(".yaml")
}
fn part(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.len() <= 255
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn yaml_path(path: &str) -> bool {
    path.len() <= 512 && yaml(path) && path.split('/').all(part)
}
fn repo(name: &str) -> bool {
    name.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

#[derive(Deserialize)]
struct GitHub {
    jobs: BTreeMap<String, Job>,
}
#[derive(Deserialize)]
struct Job {
    #[serde(default, deserialize_with = "explicit_call")]
    uses: Option<Spanned<String>>,
}

fn explicit_call<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<Spanned<String>>, D::Error> {
    Spanned::<String>::deserialize(de).map(Some)
}

fn github_pins(dir: &Dir, text: &str) -> Result<Vec<Pin>, PinError> {
    let workflow: GitHub = parse(text)?;
    Ok(workflow
        .jobs
        .into_values()
        .filter_map(|job| job.uses)
        .map(|call| {
            if let Some(local) = local_github_call(dir, text, &call) {
                return local;
            }
            let target = call.value.rsplit_once('@').and_then(|(path, reference)| {
                let (owner, file) = path.split_once("/.github/workflows/")?;
                if !repo(owner) || !part(file) || !yaml(file) {
                    return None;
                }
                Some((
                    Source {
                        host: Host::Github,
                        repository: owner.into(),
                        path: format!(".github/workflows/{file}"),
                    },
                    reference,
                ))
            });
            match target {
                Some((source, reference)) => pin(text, Some(source), Some(&call), reference),
                None => pin(text, None, Some(&call), ""),
            }
        })
        .collect())
}

fn local_github_call(dir: &Dir, text: &str, call: &Spanned<String>) -> Option<Pin> {
    let file = call.value.strip_prefix("./.github/workflows/")?;
    if !part(file) || !yaml(file) || offset(text, call, &call.value).is_none() {
        return None;
    }
    let path = format!("{WORKFLOWS}/{file}");
    if !dir
        .symlink_metadata(&path)
        .is_ok_and(|metadata| metadata.is_file())
    {
        return None;
    }
    Some(Pin {
        line: Some(call.referenced.line()),
        source: None,
        local_path: Some(path),
        status: Status::Local,
        commit: None,
        offset: None,
    })
}

#[derive(Deserialize)]
struct Pipeline {
    resources: Option<Resources>,
}
#[derive(Deserialize)]
struct Resources {
    #[serde(default)]
    repositories: Vec<Resource>,
}
#[derive(Deserialize)]
struct Resource {
    repository: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    name: Option<String>,
    // Retain presence, including explicit nulls, expressions and structured values.
    // The service connection might select a different Azure organization.
    #[serde(default, rename = "endpoint", deserialize_with = "endpoint_present")]
    has_endpoint: bool,
    #[serde(rename = "ref")]
    reference: Option<Spanned<String>>,
}

impl Resource {
    fn host(&self) -> Option<Host> {
        match self.kind.as_deref()? {
            "github" => Some(Host::Github),
            "git" if !self.has_endpoint => Some(Host::AzureRepos),
            _ => None,
        }
    }
}

fn endpoint_present<'de, D: serde::Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    serde::de::IgnoredAny::deserialize(de).map(|_| true)
}

fn dynamic(value: &str) -> bool {
    value.contains("${{") || value.contains("$[") || value.contains("$(")
}

fn insertion_context(key: &str) -> bool {
    matches!(
        key,
        "extends"
            | "jobs"
            | "stages"
            | "steps"
            | "variables"
            | "strategy"
            | "resources"
            | "repositories"
            | "runOnce"
            | "rolling"
            | "canary"
            | "deploy"
            | "preDeploy"
            | "postRouteTraffic"
            | "routeTraffic"
            | "on"
            | "success"
            | "failure"
    )
}

fn template_reference<'a>(context: &str, template: &'a Value) -> Option<(&'a str, &'a str)> {
    if !matches!(
        context,
        "extends" | "jobs" | "stages" | "steps" | "variables"
    ) {
        return None;
    }
    template.as_str()?.rsplit_once('@')
}

// Template use is not limited to jobs and steps. Inspect every collection,
// including variable templates and deployment strategies, without evaluating it.
// A dynamic key can insert arbitrary nested references at expansion time.
fn templates(root: &Value) -> Option<BTreeMap<String, BTreeSet<String>>> {
    let mut queue = vec![("", root)];
    let mut result = BTreeMap::<String, BTreeSet<String>>::new();
    while let Some((context, node)) = queue.pop() {
        match node {
            Value::Object(map) => {
                if map.keys().any(|key| dynamic(key)) {
                    return None;
                }
                if let Some(template) = map.get("template") {
                    let (path, alias) = template_reference(context, template)?;
                    result
                        .entry(alias.into())
                        .or_default()
                        .insert(path.strip_prefix('/').unwrap_or(path).into());
                }
                queue.extend(map.iter().map(|(key, value)| (key.as_str(), value)));
            }
            Value::Array(items) => queue.extend(items.iter().map(|item| (context, item))),
            Value::String(value) if dynamic(value) && insertion_context(context) => return None,
            _ => {}
        }
    }
    Some(result)
}

fn azure_pins(text: &str) -> Result<Vec<Pin>, PinError> {
    let Some(mut references) = templates(&parse(text)?) else {
        return Ok(vec![pin(text, None, None, "")]);
    };
    // Decode the original YAML again to obtain precise scalar positions. A
    // generic value tree cannot preserve these offsets for the dry-run edit.
    let pipeline: Pipeline = parse(text)?;
    let mut aliases = BTreeSet::new();
    let mut pins = Vec::new();
    for resource in pipeline.resources.into_iter().flat_map(|r| r.repositories) {
        if !aliases.insert(resource.repository.to_ascii_lowercase()) {
            return Err(PinError::Yaml);
        }
        let source = azure_source(&resource, references.remove(&resource.repository));
        let scalar = resource.reference.as_ref();
        pins.push(pin(
            text,
            source,
            scalar,
            scalar.map_or("", |s| s.value.as_str()),
        ));
    }
    if !references.is_empty() {
        pins.push(pin(text, None, None, ""));
    }
    Ok(pins)
}

fn azure_source(resource: &Resource, paths: Option<BTreeSet<String>>) -> Option<Source> {
    let host = resource.host()?;
    let repository = resource.name.as_deref()?;
    let paths = paths?;
    let path = paths.first()?;
    if paths.len() != 1 || !yaml_path(path) || !repo(repository) || !part(&resource.repository) {
        return None;
    }
    Some(Source {
        host,
        repository: repository.into(),
        path: path.clone(),
    })
}

fn pin(
    text: &str,
    source: Option<Source>,
    scalar: Option<&Spanned<String>>,
    reference: &str,
) -> Pin {
    let mut result = Pin {
        line: scalar.map(|s| s.referenced.line()),
        source,
        local_path: None,
        status: Status::Unsupported,
        commit: None,
        offset: None,
    };
    if result.source.is_none()
        || reference.contains(['$', '{', '}'])
        || reference == "0000000000000000000000000000000000000000"
    {
        return result;
    }
    if reference.len() != 40 || !reference.bytes().all(|c| c.is_ascii_hexdigit()) {
        result.status = Status::Floating;
        return result;
    }
    if let Some(offset) = scalar.and_then(|s| offset(text, s, reference)) {
        result.status = Status::Pinned;
        result.offset = Some(offset);
        result.commit = Some(reference.to_owned());
    }
    result
}

// Check the literal token at the parser's byte span. A matching SHA in a comment,
// script, escape sequence or an anchored value must never become an edit location.
fn scalar_start(text: &str, scalar: &Spanned<String>) -> Option<usize> {
    if scalar.defined != scalar.referenced {
        return None;
    }
    let start = usize::try_from(scalar.referenced.span().byte_offset()?).ok()?;
    let prefix = text.get(..start)?.rsplit('\n').next()?.trim();
    if !matches!(prefix, "uses:" | "ref:" | "- ref:") {
        return None;
    }
    Some(start)
}

fn offset(text: &str, scalar: &Spanned<String>, reference: &str) -> Option<usize> {
    let start = scalar_start(text, scalar)?;
    let raw = text.get(start..)?;
    let value = scalar.value.as_str();
    let quote = raw.starts_with(['"', '\'']);
    let body = raw.get(usize::from(quote)..)?;
    if !body.starts_with(value) {
        return None;
    }
    let end = body.get(value.len()..)?;
    if quote && !end.starts_with(raw.chars().next()?) {
        return None;
    }
    Some(start + usize::from(quote) + value.len() - reference.len())
}

fn has_workflows(dir: &Dir) -> Result<bool, PinError> {
    for path in [".github", WORKFLOWS] {
        match dir.symlink_metadata(path) {
            Ok(m) if m.is_dir() => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            _ => return Err(PinError::Discovery),
        }
    }
    Ok(true)
}
