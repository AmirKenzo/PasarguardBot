use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use pgb_services::Ctx;

use crate::auth::store::AuthStore;

#[derive(Clone)]
pub struct ApiState {
    inner: Arc<Inner>,
}

struct Inner {
    ctx: Ctx,
    auth: AuthStore,
    frontend_dist: PathBuf,
    locals: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl ApiState {
    pub fn new(ctx: Ctx) -> Self {
        let frontend_dist = ctx.app.config.project_root.join("frontend").join("dist");
        Self {
            inner: Arc::new(Inner {
                ctx,
                auth: AuthStore::default(),
                frontend_dist,
                locals: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn ctx(&self) -> &Ctx {
        &self.inner.ctx
    }

    pub fn auth(&self) -> &AuthStore {
        &self.inner.auth
    }

    pub fn frontend_dist(&self) -> &PathBuf {
        &self.inner.frontend_dist
    }

    pub fn local<T: Default + Send + Sync + 'static>(&self) -> Arc<T> {
        let mut locals = self.inner.locals.lock();
        let entry = locals
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Arc::new(T::default()));
        Arc::clone(entry)
            .downcast::<T>()
            .expect("local state is keyed by its own type")
    }

    pub fn is_admin(&self, user_id: i64) -> bool {
        self.inner.ctx.app.config.admin_ids.contains(&user_id)
    }
}

impl Deref for ApiState {
    type Target = Ctx;

    fn deref(&self) -> &Ctx {
        &self.inner.ctx
    }
}
