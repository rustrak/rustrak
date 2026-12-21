//! A GraphQL request's variables, and the fields of its response named
//! after them, filtered as Relay does when the data scrubber is on.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

const FILTERED: &str = "[Filtered]";

/// Says whether `event` changed.
pub(super) fn scrub(event: &mut Value) -> bool {
    let Some(request) = event.get_mut("request") else {
        return false;
    };
    let is_graphql = request
        .get("api_target")
        .and_then(Value::as_str)
        .is_some_and(|target| target.eq_ignore_ascii_case("graphql"));
    if !is_graphql || !request.get("data").is_some_and(Value::is_object) {
        return false;
    }
    let mut keys = BTreeSet::new();
    let mut changed = false;
    if let Some(variables) = request
        .pointer_mut("/data/variables")
        .and_then(Value::as_object_mut)
    {
        for (key, value) in variables.iter_mut() {
            keys.insert(key.clone());
            *value = Value::String(FILTERED.into());
            changed = true;
        }
    }
    let Some(response) = event
        .pointer_mut("/contexts/response/data")
        .and_then(Value::as_object_mut)
    else {
        return changed;
    };
    let Some(Value::Object(data)) = response.get_mut("data") else {
        return changed;
    };
    if keys.is_empty() {
        // The query had its values written in, not passed as variables.
        response.remove("data");
    } else {
        filter(&keys, data);
    }
    true
}

fn filter(keys: &BTreeSet<String>, data: &mut Map<String, Value>) {
    for (key, value) in data.iter_mut() {
        match value {
            Value::Object(inner) => filter(keys, inner),
            _ if keys.contains(key) => *value = Value::String(FILTERED.into()),
            _ => {}
        }
    }
}
