pub use pasarguard_api::credential::{API_KEY_PREFIX, Credential};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AuthType {
    #[default]
    Password,
    ApiKey,
}

impl AuthType {
    pub const PASSWORD: &'static str = "password";
    pub const API_KEY: &'static str = "api_key";

    pub fn from_db(value: Option<&str>) -> Self {
        match value {
            Some(Self::API_KEY) => Self::ApiKey,
            _ => Self::Password,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Password => Self::PASSWORD,
            Self::ApiKey => Self::API_KEY,
        }
    }
}

pub fn panel_uses_api_key(auth_type: AuthType, cookie: &str) -> bool {
    auth_type == AuthType::ApiKey
        || cookie
            .trim_matches(pasarguard_api::encoding::py_is_space)
            .starts_with(API_KEY_PREFIX)
}

pub fn credential_for_panel(auth_type: AuthType, cookie: impl Into<String>) -> Credential {
    let cookie = cookie.into();
    if panel_uses_api_key(auth_type, &cookie) {
        Credential::ApiKey(pasarguard_api::Secret::new(cookie))
    } else {
        Credential::from_token(cookie)
    }
}
