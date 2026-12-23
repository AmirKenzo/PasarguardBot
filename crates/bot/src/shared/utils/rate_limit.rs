use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, OnceLock};

use crate::framework::{AnyEvent, BoxFut, EventCommon, HandlerResult};
use crate::middlewares::antiflood::now_seconds;

fn last_callback_times() -> &'static Mutex<HashMap<i64, f64>> {
    static TIMES: OnceLock<Mutex<HashMap<i64, f64>>> = OnceLock::new();
    TIMES.get_or_init(Default::default)
}

pub const DEFAULT_DEBOUNCE_SECONDS: f64 = 0.01;
const DEBOUNCE_PRUNE_AT: usize = 5_000;
const DEBOUNCE_KEEP_SECONDS: f64 = 60.0;

pub fn debounce_callback<E, F, Fut>(
    seconds: f64,
    handler: F,
) -> impl Fn(E) -> BoxFut<HandlerResult> + Send + Sync + 'static
where
    E: EventCommon,
    F: Fn(E) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = HandlerResult> + Send + 'static,
{
    move |event: E| {
        let handler = handler.clone();
        Box::pin(async move {
            let user_id = event.sender_id();
            let now = now_seconds();
            let too_soon = {
                let mut times = last_callback_times().lock().unwrap_or_else(|e| e.into_inner());
                let last = times.get(&user_id).copied().unwrap_or(0.0);
                if now - last < seconds {
                    true
                } else {
                    if times.len() >= DEBOUNCE_PRUNE_AT {
                        times.retain(|_, at| now - *at < DEBOUNCE_KEEP_SECONDS);
                    }
                    times.insert(user_id, now);
                    false
                }
            };
            if too_soon {
                if let AnyEvent::Callback(e) = event.to_any() {
                    e.answer().cache_time(0).send().await?;
                }
                return Ok(());
            }
            handler(event).await
        })
    }
}
