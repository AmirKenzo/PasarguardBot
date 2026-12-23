use pgb_domain::pyfmt::float_repr;
use serde_json::Value;

pub use pgb_domain::pyfmt::json_dumps_unicode as dumps_unicode;

pub fn dumps_pretty(value: &Value) -> String {
    let mut out = String::new();
    write(value, 0, &mut out);
    out
}

fn newline(depth: usize, out: &mut String) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write(value: &Value, depth: usize, out: &mut String) {
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(depth + 1, out);
                write(item, depth + 1, out);
            }
            newline(depth, out);
            out.push(']');
        }
        Value::Object(map) if !map.is_empty() => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(depth + 1, out);
                out.push_str(&dumps_unicode(&Value::String(key.clone())));
                out.push_str(": ");
                write(item, depth + 1, out);
            }
            newline(depth, out);
            out.push('}');
        }
        Value::Number(number) if number.is_f64() => {
            out.push_str(&float_repr(number.as_f64().unwrap_or_default()));
        }
        other => out.push_str(&dumps_unicode(other)),
    }
}

pub fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn file_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut in_run = false;
    for ch in pgb_domain::pyfmt::py_strip(name).chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            slug.push(ch);
            in_run = false;
        } else if !in_run {
            slug.push('-');
            in_run = true;
        }
    }
    slug.trim_matches('-').to_lowercase().chars().take(40).collect()
}
