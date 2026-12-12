use bigdecimal::BigDecimal;
use serde_json::Value;
use std::cmp::Ordering;
use tonic::Status;

pub(super) const OPS: &[&str] = &[
    "eq",
    "ne",
    "gt",
    "gte",
    "lt",
    "lte",
    "in",
    "notIn",
    "contains",
    "exists",
    "missing",
    "changed",
    "changedFrom",
    "changedTo",
];

pub fn validate(name: &str, args: &Value) -> Result<(), Status> {
    let invalid = || Status::invalid_argument("Invalid event arguments");
    if !super::NAMES.contains(&name) {
        return Err(Status::invalid_argument("Unknown event"));
    }
    for (key, value) in args.as_object().ok_or_else(invalid)? {
        if key == "where" {
            if !valid(value, 0, &mut 128) {
                return Err(Status::invalid_argument("Invalid event filter"));
            }
            continue;
        }
        let text = value
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        match key.as_str() {
            "storeId" if uuid::Uuid::parse_str(text).is_ok() => (),
            "collection" if name.starts_with("record.") => (),
            "key" if name.starts_with("object.") => (),
            _ => return Err(invalid()),
        }
    }
    Ok(())
}

fn valid(expr: &Value, depth: usize, budget: &mut usize) -> bool {
    let Some(map) = expr.as_object() else {
        return false;
    };
    if depth > 12 || *budget == 0 {
        return false;
    }
    *budget -= 1;
    if map.len() == 1 {
        if let Some(child) = map.get("not") {
            return valid(child, depth + 1, budget);
        }
        return map
            .get("all")
            .or_else(|| map.get("any"))
            .and_then(Value::as_array)
            .is_some_and(|items| {
                !items.is_empty() && items.iter().all(|v| valid(v, depth + 1, budget))
            });
    }
    let Some(op) = expr["op"].as_str() else {
        return false;
    };
    if !expr["field"].as_str().is_some_and(|s| !s.is_empty()) || !OPS.contains(&op) {
        return false;
    }
    if matches!(op, "exists" | "missing" | "changed") {
        return map.len() == 2;
    }
    let Some(value) = map.get("value") else {
        return false;
    };
    map.len() == 3
        && match op {
            "in" | "notIn" => value.as_array().is_some_and(|a| a.len() <= 256),
            "gt" | "gte" | "lt" | "lte" => value.is_string() || value.is_number(),
            _ => true,
        }
}

fn order(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            let decimal = |n: &serde_json::Number| n.as_str().parse::<BigDecimal>().ok();
            Some(decimal(a)?.cmp(&decimal(b)?))
        }
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        _ => None,
    }
}

fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => order(a, b) == Some(Ordering::Equal),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|x| equal(v, x)))
        }
        _ => a == b,
    }
}

fn test(event: &Value, expr: &Value) -> bool {
    if let Some(items) = expr["all"].as_array() {
        return items.iter().all(|item| test(event, item));
    }
    if let Some(items) = expr["any"].as_array() {
        return items.iter().any(|item| test(event, item));
    }
    if let Some(item) = expr.get("not") {
        return !test(event, item);
    }
    let (Some(field), Some(op)) = (expr["field"].as_str(), expr["op"].as_str()) else {
        return false;
    };
    let before = event["before"].get(field);
    let after = event["after"].get(field);
    let expected = &expr["value"];
    if matches!(op, "changed" | "changedFrom" | "changedTo") {
        let changed = match (before, after) {
            (Some(a), Some(b)) => !equal(a, b),
            _ => before.is_some() != after.is_some(),
        };
        return changed
            && match op {
                "changedFrom" => before.is_some_and(|a| equal(a, expected)),
                "changedTo" => after.is_some_and(|a| equal(a, expected)),
                _ => true,
            };
    }
    let actual = if event["after"].is_null() {
        before
    } else {
        after
    };
    let Some(actual) = actual else {
        return op == "missing";
    };
    match op {
        "exists" => true,
        "eq" => equal(actual, expected),
        "ne" => !equal(actual, expected),
        "gt" => order(actual, expected).is_some_and(Ordering::is_gt),
        "gte" => order(actual, expected).is_some_and(Ordering::is_ge),
        "lt" => order(actual, expected).is_some_and(Ordering::is_lt),
        "lte" => order(actual, expected).is_some_and(Ordering::is_le),
        "in" | "notIn" => expected
            .as_array()
            .is_some_and(|items| items.iter().any(|v| equal(actual, v)) == (op == "in")),
        "contains" => match actual {
            Value::Array(items) => items.iter().any(|v| equal(v, expected)),
            Value::String(s) => expected.as_str().is_some_and(|v| s.contains(v)),
            _ => false,
        },
        _ => false,
    }
}

pub fn matches(event: &Value, name: &str, args: &Value) -> bool {
    event["name"] == name
        && ["storeId", "collection", "key"]
            .iter()
            .all(|k| args.get(*k).is_none_or(|v| &event[*k] == v))
        && args.get("where").is_none_or(|expr| test(event, expr))
}
