use super::{Failure, Iteration, Status, StatusObservation};
pub(super) fn latest_iteration(
    iterations: &[Iteration],
    head: &str,
) -> Result<Option<u64>, Failure> {
    if iterations.len() > 1000 {
        return Err(Failure::new(5, "Azure iteration limit exceeded"));
    }
    let Some(latest) = iterations.iter().max_by_key(|i| i.id) else {
        return Ok(None);
    };
    if latest.id == 0
        || iterations.iter().filter(|i| i.id == latest.id).count() != 1
        || !latest
            .source_ref_commit
            .as_ref()
            .is_some_and(|c| c.commit_id.eq_ignore_ascii_case(head))
    {
        return Ok(None);
    }
    Ok(Some(latest.id))
}

fn status_state(state: Option<&str>) -> &'static str {
    match state {
        Some("pending") => "pending",
        Some("succeeded") => "succeeded",
        Some("failed") => "failed",
        Some("error") => "error",
        Some("notApplicable") => "not_applicable",
        _ => "unknown",
    }
}

pub(super) fn observations(
    statuses: Vec<Status>,
    latest: u64,
) -> Result<Vec<StatusObservation>, Failure> {
    if statuses.len() > 1000 {
        return Err(Failure::new(5, "Azure iteration status limit exceeded"));
    }
    let mut observations = Vec::with_capacity(statuses.len());
    for status in statuses {
        if status.id == 0
            || status.iteration_id != Some(latest)
            || status.context.name.trim().is_empty()
            || status.context.name.len() > 1024
            || status.context.genre.len() > 1024
        {
            return Err(Failure::new(5, "invalid Azure iteration status"));
        }
        let state = status_state(status.state.as_deref()).to_owned();
        observations.push(StatusObservation {
            id: status.id,
            context: status.context,
            state,
        });
    }
    observations.sort_by_key(|s| s.id);
    if observations.windows(2).any(|pair| pair[0].id == pair[1].id) {
        return Err(Failure::new(5, "duplicate Azure iteration status"));
    }
    Ok(observations)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn contradictory_or_unidentified_status_is_not_evidence() {
        let status = |name: &str| {
            serde_json::from_value::<Status>(serde_json::json!({"id":1,"iterationId":2,"state":"failed","context":{"name":name,"genre":"checks"}})).unwrap()
        };
        assert!(observations(vec![status(" ")], 2).is_err());
        assert!(observations(vec![status("scan"), status("other")], 2).is_err());
        assert!(observations(vec![status("scan")], 2).is_ok());
    }
}
