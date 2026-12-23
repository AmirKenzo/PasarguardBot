pub mod admin;
pub mod business;
pub mod context;
pub mod registry;
pub mod user;

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub use context::PluginContext;

use crate::framework::Bot;

pub type SetupFn = fn(&mut PluginContext<'_>) -> anyhow::Result<()>;

#[derive(Clone, Copy)]
pub struct ModuleSpec {
    pub name: &'static str,
    pub order: i32,
    pub required: bool,
    pub enabled: bool,
    pub description: &'static str,
    pub version: &'static str,
    pub setup: SetupFn,
}

impl ModuleSpec {
    pub const fn new(name: &'static str, setup: SetupFn) -> Self {
        Self {
            name,
            order: 1000,
            required: false,
            enabled: true,
            description: "",
            version: "",
            setup,
        }
    }

    pub const fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub const fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    pub const fn description(mut self, description: &'static str) -> Self {
        self.description = description;
        self
    }

    pub const fn version(mut self, version: &'static str) -> Self {
        self.version = version;
        self
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Required module {0} failed to load")]
pub struct RequiredModuleError(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleStatus {
    Loaded,
    Failed,
}

#[derive(Debug, Clone)]
pub struct LoadedModule {
    pub name: &'static str,
    pub status: ModuleStatus,
    pub handlers: usize,
    pub error: Option<String>,
}

fn disabled_names() -> HashSet<String> {
    std::env::var("DISABLED_TELEGRAM_MODULES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn discover_modules(specs: Vec<ModuleSpec>) -> Vec<ModuleSpec> {
    let disabled = disabled_names();
    let mut seen: HashMap<&'static str, ModuleSpec> = HashMap::new();
    for spec in specs {
        if seen.contains_key(spec.name) {
            tracing::warn!("[PLUGIN] Duplicate module {} skipped", spec.name);
            continue;
        }
        if disabled.contains(spec.name) || !spec.enabled {
            tracing::info!("[TELEGRAM] Module disabled: {}", spec.name);
            continue;
        }
        seen.insert(spec.name, spec);
    }
    let mut specs: Vec<ModuleSpec> = seen.into_values().collect();
    specs.sort_by(|a, b| (a.order, a.name).cmp(&(b.order, b.name)));
    specs
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

#[derive(Default)]
pub struct PluginManager {
    modules: Vec<LoadedModule>,
}

impl PluginManager {
    pub fn modules(&self) -> &[LoadedModule] {
        &self.modules
    }

    pub fn load(&mut self, bot: &Bot, spec: &ModuleSpec) -> Result<&LoadedModule, RequiredModuleError> {
        let mut plugin = PluginContext::new(spec.name, bot);
        let outcome = catch_unwind(AssertUnwindSafe(|| (spec.setup)(&mut plugin)))
            .unwrap_or_else(|payload| Err(anyhow::anyhow!("panic: {}", panic_message(payload.as_ref()))));
        let loaded = match outcome {
            Ok(()) => {
                tracing::info!("[PLUGIN] ✓ {}", spec.name);
                LoadedModule {
                    name: spec.name,
                    status: ModuleStatus::Loaded,
                    handlers: plugin.handler_count(),
                    error: None,
                }
            }
            Err(err) => {
                tracing::error!("[PLUGIN] ✗ {} failed to load: {err:?}", spec.name);
                if spec.required {
                    return Err(RequiredModuleError(spec.name.to_string()));
                }
                LoadedModule {
                    name: spec.name,
                    status: ModuleStatus::Failed,
                    handlers: plugin.handler_count(),
                    error: Some(format!("{err:#}")),
                }
            }
        };
        self.modules.retain(|m| m.name != spec.name);
        self.modules.push(loaded);
        Ok(self.modules.last().expect("module was just pushed"))
    }

    pub fn load_all(&mut self, bot: &Bot) -> Result<(), RequiredModuleError> {
        for spec in discover_modules(registry::modules()) {
            self.load(bot, &spec)?;
        }
        let loaded = self
            .modules
            .iter()
            .filter(|m| m.status == ModuleStatus::Loaded)
            .count();
        let failed = self.modules.len() - loaded;
        tracing::info!("[TELEGRAM] Modules ready | loaded={loaded} failed={failed}");
        Ok(())
    }
}
