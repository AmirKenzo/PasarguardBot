pub const SOURCE_STEP: &str = "migration_source";
pub const AWAIT_FILE_STEP: &str = "migration_await_file";
pub const CONFIRM_STEP: &str = "migration_confirm_step";
pub const SOURCE_DATA_KEY: &str = "migration_source_slug";

pub const SOURCE_PREFIX: &str = "migration_source:";
pub const MENU_CALLBACK: &str = "migration_menu";
pub const CONFIRM_CALLBACK: &str = "migration_confirm";
pub const CANCEL_CALLBACK: &str = "migration_cancel";

pub const MAX_FILE_SIZE: i64 = 60 * 1024 * 1024;
pub const IMPORT_PROGRESS_EVERY: usize = 15;
pub const RESOLVE_PROGRESS_EVERY: usize = 3;
