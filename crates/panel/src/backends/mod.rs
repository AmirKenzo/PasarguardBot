use std::fmt::Debug;
use std::ops::Deref;
use std::sync::Arc;

use async_trait::async_trait;
use pasarguard_api::client::{GetUsersParams, PageParams, PanelClient as PasarGuardClient, UsageParams};
use pasarguard_api::models::{
    AnyPayload, ConfigFormat, SystemStats, UserCreate, UserModify, UserResponse, UserSubscriptionUpdateList,
    UserUsageStatsList, UsersResponse,
};
use pasarguard_api::{Credential, HttpStatusError, PanelError, PanelResult, reqwest};
use pgb_core::panel_type::PanelType;
use serde_json::json;

mod nx;
mod pasarguard;
mod secrets;
mod xui;

#[derive(Clone, Debug)]
pub struct PanelContact {
    pub user: UserResponse,
    pub telegram_id: Option<String>,
}

#[async_trait]
pub trait PanelBackend: Debug + Send + Sync {
    async fn add_user(&self, user: &UserCreate) -> PanelResult<UserResponse>;
    async fn get_user_by_id(&self, user_id: i64) -> PanelResult<UserResponse>;
    async fn get_user_by_username(&self, username: &str) -> PanelResult<UserResponse>;
    async fn get_users(&self, params: &GetUsersParams) -> PanelResult<UsersResponse>;
    async fn modify_user_by_id(&self, user_id: i64, change: &UserModify) -> PanelResult<UserResponse>;
    async fn remove_user_by_id(&self, user_id: i64) -> PanelResult<()>;
    async fn reset_user_data_usage_by_id(&self, user_id: i64) -> PanelResult<UserResponse>;
    async fn revoke_user_subscription_by_id(&self, user_id: i64) -> PanelResult<UserResponse>;
    async fn revoke_user_subscription_by_username(&self, username: &str) -> PanelResult<UserResponse>;
    async fn get_user_subscription_by_id(
        &self,
        user_id: i64,
        format: ConfigFormat,
    ) -> PanelResult<AnyPayload>;
    async fn get_user_sub_update_list_by_username(
        &self,
        username: &str,
        params: &PageParams,
    ) -> PanelResult<UserSubscriptionUpdateList>;
    async fn get_user_usage_by_id(
        &self,
        user_id: i64,
        params: &UsageParams,
    ) -> PanelResult<UserUsageStatsList>;
    async fn get_system_stats(&self, admin_username: Option<&str>) -> PanelResult<SystemStats>;
    async fn list_groups(&self) -> PanelResult<Vec<(i64, String)>>;
    async fn list_nodes(&self) -> PanelResult<Vec<(i64, String)>>;

    async fn add_user_for(&self, _telegram_id: i64, user: &UserCreate) -> PanelResult<UserResponse> {
        self.add_user(user).await
    }

    async fn set_owner(&self, user_id: i64, telegram_id: i64) -> PanelResult<UserResponse> {
        let change = UserModify {
            note: Some(telegram_id.to_string()),
            ..UserModify::default()
        };
        self.modify_user_by_id(user_id, &change).await
    }

    async fn missing_permissions(&self) -> PanelResult<Vec<&'static str>> {
        Ok(Vec::new())
    }

    async fn list_contacts(&self) -> PanelResult<Vec<PanelContact>> {
        Err(unsupported())
    }

    async fn get_contact(&self, _user_id: i64) -> PanelResult<PanelContact> {
        Err(unsupported())
    }

    fn pasarguard(&self) -> PanelResult<&PasarGuardClient> {
        Err(unsupported())
    }
}

#[derive(Clone, Debug)]
pub struct PanelClient(Arc<dyn PanelBackend>);

impl PanelClient {
    pub fn new(kind: PanelType, http: reqwest::Client, base_url: &str, credential: Credential) -> Self {
        Self(match kind {
            PanelType::PasarGuard => Arc::new(PasarGuardClient::with_http(http, base_url, credential)),
            PanelType::Nx => Arc::new(nx::NxPanel::new(http, base_url, credential)),
            PanelType::Xui => Arc::new(xui::XuiPanel::new(base_url, credential)),
        })
    }
}

impl Deref for PanelClient {
    type Target = dyn PanelBackend;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

fn unsupported() -> PanelError {
    status_error(
        501,
        String::new(),
        String::new(),
        "this panel type does not support it",
    )
}

fn one_decimal(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn status_error(status: u16, method: String, url: String, detail: &str) -> PanelError {
    PanelError::Status(HttpStatusError {
        status,
        method,
        url,
        body: json!({ "detail": detail }).to_string(),
        location: None,
    })
}
