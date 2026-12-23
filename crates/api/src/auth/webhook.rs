use super::compare_digest;

pub const REDACTED_HEADERS: [&str; 4] = ["x-webhook-secret", "authorization", "cookie", "x-api-key"];

pub fn is_valid_secret(received: Option<&str>, expected: Option<&str>) -> bool {
    match (received, expected) {
        (Some(received), Some(expected)) if !received.is_empty() && !expected.is_empty() => {
            compare_digest(received.as_bytes(), expected.as_bytes())
        }
        _ => false,
    }
}
