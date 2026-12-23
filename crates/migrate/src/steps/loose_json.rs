use serde_json::{Map, Value};

pub fn object(raw: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(raw) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

pub fn is_on(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

pub fn to_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(flag) => Some(i64::from(*flag)),
        Value::Number(number) => number.as_i64().or_else(|| {
            let whole = number.as_f64()?.trunc();
            (whole.abs() < i64::MAX as f64).then_some(whole as i64)
        }),
        Value::String(text) => text.trim().parse().ok(),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_integers_of_any_type() {
        assert_eq!(to_int(&json!(7)), Some(7));
        assert_eq!(to_int(&json!(7.9)), Some(7));
        assert_eq!(to_int(&json!(" 7 ")), Some(7));
        assert_eq!(to_int(&json!(true)), Some(1));
        assert_eq!(to_int(&json!("7.5")), None);
        assert_eq!(to_int(&json!(u64::MAX)), None);
        assert_eq!(to_int(&json!(1e300)), None);
        assert_eq!(to_int(&json!(null)), None);
    }

    #[test]
    fn reads_switches_of_any_type() {
        for on in [json!(true), json!(1), json!("false"), json!([0])] {
            assert!(is_on(&on), "{on}");
        }
        for off in [
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!(null),
            json!({}),
        ] {
            assert!(!is_on(&off), "{off}");
        }
    }
}
