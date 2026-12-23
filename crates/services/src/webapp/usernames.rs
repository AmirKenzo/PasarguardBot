use pgb_core::i18n::fa;
use pgb_domain::models::Panels;
use rand::Rng;

use crate::billing::panel_tools::panel_client;

pub fn username_lookup_failed_message() -> &'static str {
    fa("webapp_purchase.lookup_failed")
}

const USERNAME_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

#[derive(Debug, thiserror::Error)]
#[error("username lookup failed username={username} panel={panel_code}")]
pub struct UsernameLookupError {
    pub username: String,
    pub panel_code: i64,
}

pub fn generate_username() -> String {
    let mut rng = rand::rng();
    (0..9)
        .map(|_| USERNAME_ALPHABET[rng.random_range(0..USERNAME_ALPHABET.len())] as char)
        .collect()
}

pub async fn panel_user_exists(panel: &Panels, username: &str) -> Result<bool, UsernameLookupError> {
    match panel_client(panel).get_user_by_username(username).await {
        Ok(_) => Ok(true),
        Err(err) if err.status() == Some(404) => Ok(false),
        Err(err) => {
            tracing::error!(
                "Panel user lookup failed username={username} panel={}: {err}",
                panel.code
            );
            Err(UsernameLookupError {
                username: username.to_string(),
                panel_code: panel.code,
            })
        }
    }
}
