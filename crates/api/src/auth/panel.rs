use pgb_core::i18n::fa;
use std::future::Future;

use super::webapp::{AuthError, authenticate_user};
use crate::error::{ApiError, ApiResult};
use crate::extract::Caller;
use crate::models::panel::common::PanelRequest;
use crate::response::Failure;
use crate::state::ApiState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelActor {
    pub user_id: i64,
    pub ip: String,
}

impl PanelActor {
    pub fn username(&self) -> String {
        self.user_id.to_string()
    }
}

#[derive(Debug)]
pub enum PanelAuthError {
    Rejected { message: String },
    Internal(anyhow::Error),
}

pub async fn authenticate_admin(
    state: &ApiState,
    caller: &Caller,
    init_data: Option<&str>,
    session_token: Option<&str>,
) -> Result<PanelActor, PanelAuthError> {
    let user_id = match authenticate_user(state, &caller.auth, init_data, session_token).await {
        Ok(user_id) => user_id,
        Err(AuthError::Internal(err)) => return Err(PanelAuthError::Internal(err)),
        Err(err) => {
            let message = err
                .message()
                .filter(|m| !m.is_empty())
                .unwrap_or(fa("api_auth.login_required"));
            return Err(PanelAuthError::Rejected {
                message: message.to_string(),
            });
        }
    };
    let Some(user_id) = user_id else {
        return Err(PanelAuthError::Rejected {
            message: fa("api_auth.login_required").to_string(),
        });
    };
    if !state.is_admin(user_id) {
        tracing::warn!("panel: non-admin {user_id} tried to reach the panel API");
        return Err(PanelAuthError::Rejected {
            message: fa("api_auth.not_admin").to_string(),
        });
    }
    Ok(PanelActor {
        user_id,
        ip: caller.client_ip(""),
    })
}

fn model_name<T>() -> &'static str {
    let full = std::any::type_name::<T>();
    full.rsplit("::").next().unwrap_or(full)
}

pub async fn run<T, F, Fut>(
    state: &ApiState,
    caller: &Caller,
    credentials: &PanelRequest,
    handler: F,
) -> ApiResult<T>
where
    T: Failure,
    F: FnOnce(PanelActor) -> Fut,
    Fut: Future<Output = anyhow::Result<T>>,
{
    let actor = match authenticate_admin(
        state,
        caller,
        credentials.init_data.as_deref(),
        credentials.session_token.as_deref(),
    )
    .await
    {
        Ok(actor) => actor,
        Err(PanelAuthError::Rejected { message, .. }) => return Ok(T::failure(message)),
        Err(PanelAuthError::Internal(err)) => return Err(ApiError::Internal(err)),
    };
    let user_id = actor.user_id;
    match handler(actor).await {
        Ok(reply) => Ok(reply),
        Err(err) => {
            tracing::error!("panel: {} failed for admin {user_id}: {err:#}", model_name::<T>());
            Ok(T::failure(fa("api_common.operation_failed")))
        }
    }
}
