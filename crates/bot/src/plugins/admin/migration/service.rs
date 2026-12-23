use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use pgb_services::migration::ResolvedMigration;

type ProgressBox = Pin<Box<dyn Future<Output = ()> + Send>>;

fn pending() -> &'static Mutex<HashMap<i64, ResolvedMigration>> {
    static PENDING: OnceLock<Mutex<HashMap<i64, ResolvedMigration>>> = OnceLock::new();
    PENDING.get_or_init(Default::default)
}

pub fn set_pending(admin_id: i64, resolved: ResolvedMigration) {
    if let Ok(mut map) = pending().lock() {
        map.insert(admin_id, resolved);
    }
}

pub fn get_pending(admin_id: i64) -> Option<ResolvedMigration> {
    pending().lock().ok().and_then(|map| map.get(&admin_id).cloned())
}

pub fn pop_pending(admin_id: i64) {
    if let Ok(mut map) = pending().lock() {
        map.remove(&admin_id);
    }
}

pub fn throttled<F, Fut>(every: usize, edit: F) -> impl Fn(String) -> ProgressBox + Send + Sync
where
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let calls = Arc::new(AtomicUsize::new(0));
    let edit = Arc::new(edit);
    move |status_line: String| -> ProgressBox {
        let count = calls.fetch_add(1, Ordering::SeqCst) + 1;
        let edit = edit.clone();
        Box::pin(async move {
            if count.is_multiple_of(every) {
                edit(status_line).await;
            }
        })
    }
}
