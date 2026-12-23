pub mod init_data;
pub mod panel;
pub mod session;
pub mod store;
pub mod webapp;
pub mod webhook;

use std::time::{SystemTime, UNIX_EPOCH};

use subtle::ConstantTimeEq;

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn compare_digest_str(a: &str, b: &str) -> anyhow::Result<bool> {
    if !a.is_ascii() || !b.is_ascii() {
        anyhow::bail!("comparing strings with non-ASCII characters is not supported");
    }
    Ok(compare_digest(a.as_bytes(), b.as_bytes()))
}

pub fn compare_digest(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}
