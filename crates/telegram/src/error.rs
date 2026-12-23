use grammers_mtsender::InvocationError;

use crate::buttons::ButtonError;
use crate::format::FormatError;

#[derive(Debug, thiserror::Error)]
pub enum TgError {
    #[error("FloodWait: must wait {seconds} seconds")]
    FloodWait { seconds: u32 },
    #[error("USER_IS_BLOCKED")]
    UserIsBlocked,
    #[error("INPUT_USER_DEACTIVATED")]
    InputUserDeactivated,
    #[error("PEER_ID_INVALID")]
    PeerIdInvalid,
    #[error("RPC error {code}: {name}{}", value.map(|v| format!(" ({v})")).unwrap_or_default())]
    Rpc {
        code: i32,
        name: String,
        value: Option<u32>,
    },
    #[error("could not find the input entity for {0}")]
    EntityNotFound(i64),
    #[error("not authorized")]
    Unauthorized,
    #[error("format error: {0}")]
    Format(#[from] FormatError),
    #[error("buttons error: {0}")]
    Buttons(#[from] ButtonError),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("session error: {0}")]
    Session(String),
    #[error("network error: {0}")]
    Network(String),
}

impl TgError {
    pub fn rpc_name(&self) -> Option<&str> {
        match self {
            Self::FloodWait { .. } => Some("FLOOD_WAIT"),
            Self::UserIsBlocked => Some("USER_IS_BLOCKED"),
            Self::InputUserDeactivated => Some("INPUT_USER_DEACTIVATED"),
            Self::PeerIdInvalid => Some("PEER_ID_INVALID"),
            Self::Rpc { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::FloodWait { .. } => "FloodWaitError",
            Self::UserIsBlocked => "UserIsBlockedError",
            Self::InputUserDeactivated => "InputUserDeactivatedError",
            Self::PeerIdInvalid => "PeerIdInvalidError",
            Self::Rpc { .. } => "RPCError",
            Self::EntityNotFound(_) => "ValueError",
            Self::Unauthorized => "UnauthorizedError",
            Self::Format(_) | Self::Invalid(_) => "ValueError",
            Self::Buttons(_) => "ValueError",
            Self::Io(_) => "OSError",
            Self::Session(_) => "SessionError",
            Self::Network(_) => "ConnectionError",
        }
    }
}

impl From<InvocationError> for TgError {
    fn from(err: InvocationError) -> Self {
        match err {
            InvocationError::Rpc(rpc) => match (rpc.name.as_str(), rpc.value) {
                ("FLOOD_WAIT", Some(seconds)) => Self::FloodWait { seconds },
                ("USER_IS_BLOCKED", _) => Self::UserIsBlocked,
                ("INPUT_USER_DEACTIVATED", _) => Self::InputUserDeactivated,
                ("PEER_ID_INVALID", _) => Self::PeerIdInvalid,
                _ if rpc.code == 401 => Self::Unauthorized,
                (name, value) => Self::Rpc {
                    code: rpc.code,
                    name: name.to_string(),
                    value,
                },
            },
            InvocationError::Session(e) => Self::Session(e.to_string()),
            other => Self::Network(other.to_string()),
        }
    }
}
