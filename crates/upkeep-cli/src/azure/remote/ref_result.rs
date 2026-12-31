use super::Failure;
use serde_json::Value;

// ADO can report rejection for an individual ref even on HTTP 200.
pub(super) fn verify(reply: &Value, name: &str, old: &str, new: &str) -> Result<(), Failure> {
    let invalid = || {
        Failure::new(
            5,
            "unconfirmed Azure ref update result; inspect before retry",
        )
    };
    let rows = reply
        .get("value")
        .unwrap_or(reply)
        .as_array()
        .ok_or_else(invalid)?;
    let [row] = rows.as_slice() else {
        return Err(invalid());
    };
    if reply.get("count").is_some_and(|v| v != 1)
        || row["name"] != name
        || row["success"] != true
        || row.get("updateStatus").is_some_and(|v| v != "succeeded")
    {
        return Err(invalid());
    }
    if !matches_oid(&row["newObjectId"], new)
        || row.get("oldObjectId").is_some_and(|v| !matches_oid(v, old))
    {
        return Err(invalid());
    }
    Ok(())
}

fn matches_oid(value: &Value, expected: &str) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn http_success_requires_one_confirmed_transition() {
        let check = |v: &Value| verify(v, "ref", "abc", "def").is_ok();
        let good = json!({"name":"ref","oldObjectId":"ABC","newObjectId":"def","success":true,"updateStatus":"succeeded"});
        assert!(check(&json!([good])));
        assert!(check(&json!({"count":1,"value":[good]})));
        for bad in [
            json!({}),
            json!([]),
            json!([good, good]),
            json!({"count":0,"value":[good]}),
        ] {
            assert!(!check(&bad));
        }
        for (field, bad) in [
            ("name", json!("base")),
            ("success", json!(false)),
            ("updateStatus", json!("staleOldObjectId")),
            ("oldObjectId", json!("bad")),
            ("newObjectId", Value::Null),
        ] {
            let mut row = good.clone();
            row[field] = bad;
            assert!(!check(&json!([row])));
        }
    }
}
