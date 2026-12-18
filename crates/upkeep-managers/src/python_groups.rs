//! Validate PEP 735 groups and their include graph without duplicating declarations.
use pep508_rs::ExtraName;
use std::collections::{BTreeMap, BTreeSet};

use super::MAX_RECORDS;

pub(super) struct Group {
    pub name: String,
    pub requirements: Vec<String>,
    includes: Vec<ExtraName>,
}

pub(super) struct Groups {
    pub declared: BTreeMap<ExtraName, Group>,
    pub members: BTreeMap<ExtraName, BTreeSet<ExtraName>>,
}

fn parse_group(name: &str, value: &toml::Value) -> Result<Group, &'static str> {
    let mut group = Group {
        name: name.into(),
        requirements: Vec::new(),
        includes: Vec::new(),
    };
    for value in value
        .as_array()
        .ok_or("dependency group must be an array")?
    {
        if let Some(requirement) = value.as_str() {
            group.requirements.push(requirement.into());
            continue;
        }
        let include = value
            .as_table()
            .filter(|table| table.len() == 1)
            .and_then(|table| table.get("include-group"))
            .and_then(toml::Value::as_str)
            .and_then(|name| name.parse().ok())
            .ok_or("unsupported dependency group include")?;
        group.includes.push(include);
    }
    Ok(group)
}

pub(super) fn parse(document: &toml::Table) -> Result<Groups, &'static str> {
    let mut declared = BTreeMap::new();
    if let Some(value) = document.get("dependency-groups") {
        for (name, value) in value
            .as_table()
            .ok_or("dependency-groups must be a table")?
        {
            let normalized = name
                .parse::<ExtraName>()
                .map_err(|_| "invalid dependency group name")?;
            if declared
                .insert(normalized, parse_group(name, value)?)
                .is_some()
            {
                return Err("duplicate normalized dependency group name");
            }
        }
    }
    let mut members = BTreeMap::new();
    let mut remaining = MAX_RECORDS;
    for name in declared.keys() {
        let mut active = BTreeSet::new();
        let mut expanded = BTreeSet::new();
        expand(name, &declared, &mut active, &mut expanded, &mut remaining)?;
        members.insert(name.clone(), expanded);
    }
    Ok(Groups { declared, members })
}

fn expand(
    name: &ExtraName,
    groups: &BTreeMap<ExtraName, Group>,
    active: &mut BTreeSet<ExtraName>,
    expanded: &mut BTreeSet<ExtraName>,
    remaining: &mut usize,
) -> Result<(), &'static str> {
    if active.contains(name) {
        return Err("cyclic dependency group includes");
    }
    if expanded.contains(name) {
        return Ok(());
    }
    let group = groups
        .get(name)
        .ok_or("dependency group includes an unknown group")?;
    if active.len() >= 32 {
        return Err("dependency group inclusion depth exceeds 32");
    }
    *remaining = remaining
        .checked_sub(1 + group.requirements.len() + group.includes.len())
        .ok_or("dependency group expansion exceeds report limits")?;
    active.insert(name.clone());
    for included in &group.includes {
        expand(included, groups, active, expanded, remaining)?;
    }
    active.remove(name);
    expanded.insert(name.clone());
    Ok(())
}
