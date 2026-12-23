use std::future::Future;
use std::time::Duration;

use pgb_telegram::TgError;

pub async fn sleep_flood_wait(seconds: u32, buffer_seconds: f64) {
    tokio::time::sleep(Duration::from_secs_f64(f64::from(seconds) + buffer_seconds)).await;
}

pub async fn call_with_flood_wait<T, F, Fut>(
    mut call: F,
    max_retries: usize,
    buffer_seconds: f64,
) -> Result<T, TgError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, TgError>>,
{
    let mut last_error = None;
    for _ in 0..max_retries {
        match call().await {
            Err(TgError::FloodWait { seconds }) => {
                last_error = Some(TgError::FloodWait { seconds });
                sleep_flood_wait(seconds, buffer_seconds).await;
            }
            other => return other,
        }
    }
    Err(last_error.unwrap_or_else(|| {
        TgError::Invalid("call_with_flood_wait exhausted retries without executing".into())
    }))
}
