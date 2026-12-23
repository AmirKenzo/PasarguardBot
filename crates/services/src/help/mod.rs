mod github;
mod sync;
mod targets;

pub use github::{
    ReleaseFile, fetch_latest_release_assets, fetch_latest_release_github,
    fetch_latest_release_github_targets,
};
pub use sync::{CapturedStatus, download_and_upload, run_admin_app_files_sync};
pub use targets::{
    DownloadTarget, categories_to_targets, get_download_targets, matches_file_pattern, new_target_id,
    normalize_target, target_by_id, targets_to_value,
};
