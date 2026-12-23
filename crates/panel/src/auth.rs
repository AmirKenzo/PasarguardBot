use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use pasarguard_api::reqwest;
use pgb_core::Secret;

use crate::client::{GetGroupsParams, PanelClient, SimpleListParams};
use crate::credential::{AuthType, Credential, credential_for_panel, panel_uses_api_key};
use crate::encoding::py_strip;
use crate::error::{PanelError, PanelResult};
use crate::jwt;

#[derive(Clone, Debug)]
pub struct PanelAuth {
    pub code: i64,
    pub base_url: String,
    pub username: String,
    pub password: Secret,
    pub cookie: Secret,
    pub auth_type: AuthType,
}

impl PanelAuth {
    pub fn uses_api_key(&self) -> bool {
        panel_uses_api_key(self.auth_type, self.cookie.expose())
    }

    pub fn needs_cookie_refresh(&self) -> bool {
        !self.uses_api_key() && jwt::needs_refresh(Some(self.cookie.expose()))
    }

    pub fn credential(&self) -> Credential {
        credential_for_panel(self.auth_type, self.cookie.expose())
    }
}

#[async_trait]
pub trait PanelCookieStore: Send + Sync {
    async fn load_cookie(&self, code: i64) -> anyhow::Result<Option<String>>;
    async fn save_cookie(&self, code: i64, cookie: &str) -> anyhow::Result<()>;
}

pub trait PasswordProvider: Send + Sync {
    fn panel_password(&self, panel: &PanelAuth) -> anyhow::Result<Secret>;
}

#[derive(Debug, Default)]
pub struct RefreshLocks {
    locks: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
}

impl RefreshLocks {
    pub fn global() -> Arc<Self> {
        static GLOBAL: OnceLock<Arc<RefreshLocks>> = OnceLock::new();
        GLOBAL.get_or_init(Default::default).clone()
    }

    pub fn lock_for(&self, code: i64) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.entry(code).or_default().clone()
    }
}

#[derive(Clone)]
pub struct PanelAuthenticator {
    http: reqwest::Client,
    store: Arc<dyn PanelCookieStore>,
    passwords: Arc<dyn PasswordProvider>,
    locks: Arc<RefreshLocks>,
}

impl PanelAuthenticator {
    pub fn new(
        http: reqwest::Client,
        store: Arc<dyn PanelCookieStore>,
        passwords: Arc<dyn PasswordProvider>,
        locks: Arc<RefreshLocks>,
    ) -> Self {
        Self {
            http,
            store,
            passwords,
            locks,
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn client(&self, panel: &PanelAuth) -> PanelClient {
        PanelClient::with_http(self.http.clone(), &panel.base_url, panel.credential())
    }

    pub async fn refresh_cookie(&self, panel: &mut PanelAuth) -> PanelResult<Secret> {
        if panel.uses_api_key() {
            return Ok(panel.cookie.clone());
        }
        let lock = self.locks.lock_for(panel.code);
        let _guard = lock.lock().await;

        let fresh = self
            .store
            .load_cookie(panel.code)
            .await
            .map_err(|err| PanelError::Auth(err.into()))?;
        if let Some(fresh) = fresh
            && !fresh.is_empty()
            && fresh != panel.cookie.expose()
        {
            panel.cookie = Secret::new(fresh);
            return Ok(panel.cookie.clone());
        }

        let password = self
            .passwords
            .panel_password(panel)
            .map_err(|err| PanelError::Auth(err.into()))?;
        let anonymous = PanelClient::with_http(self.http.clone(), &panel.base_url, Credential::Anonymous);
        let token = anonymous.get_token(&panel.username, password.expose()).await?;
        panel.cookie = Secret::new(token.access_token);
        if let Err(err) = self.store.save_cookie(panel.code, panel.cookie.expose()).await {
            // A failed save does not fail the refresh; the new token is still used.
            tracing::error!(panel = panel.code, error = %err, "panel cookie update failed");
        }
        Ok(panel.cookie.clone())
    }

    pub async fn with_auth_retry<T, F, Fut>(&self, panel: &mut PanelAuth, mut operation: F) -> PanelResult<T>
    where
        F: FnMut(PanelClient) -> Fut,
        Fut: Future<Output = PanelResult<T>>,
    {
        match operation(self.client(panel)).await {
            Err(err) if err.is_unauthorized() && !panel.uses_api_key() => {
                let token = self.refresh_cookie(panel).await?;
                let client = PanelClient::with_http(
                    self.http.clone(),
                    &panel.base_url,
                    Credential::from_token(token.expose()),
                );
                operation(client).await
            }
            other => other,
        }
    }

    pub async fn fetch_groups(&self, panel: &mut PanelAuth) -> PanelResult<Vec<(i64, String)>> {
        self.with_auth_retry(panel, |client| async move { list_groups(&client).await })
            .await
    }
}

/// Limited admins may only read the simple list; older panels only have the full one.
pub async fn list_groups(client: &PanelClient) -> PanelResult<Vec<(i64, String)>> {
    match client.get_groups_simple(&SimpleListParams::all()).await {
        Ok(resp) => Ok(resp
            .groups
            .into_iter()
            .map(|group| (group.id, group.name))
            .collect()),
        Err(err) if matches!(err.status(), Some(403 | 404 | 405 | 422)) => Ok(client
            .get_all_groups(&GetGroupsParams::default())
            .await?
            .groups
            .into_iter()
            .map(|group| (group.id, group.name))
            .collect()),
        Err(err) => Err(err),
    }
}

pub async fn verify_panel_api_key(
    http: reqwest::Client,
    base_url: &str,
    api_key: &str,
) -> PanelResult<PanelClient> {
    let key = py_strip(api_key);
    let client = PanelClient::with_http(
        http,
        base_url,
        Credential::ApiKey(pasarguard_api::Secret::new(key)),
    );
    list_groups(&client).await?;
    Ok(client)
}

pub async fn verify_panel_password(
    http: reqwest::Client,
    base_url: &str,
    username: &str,
    password: &str,
) -> PanelResult<(PanelClient, Secret)> {
    let anonymous = PanelClient::with_http(http, base_url, Credential::Anonymous);
    let token = anonymous
        .get_token(py_strip(username), py_strip(password))
        .await?;
    let client = anonymous.with_credential(Credential::from_token(token.access_token.clone()));
    list_groups(&client).await?;
    Ok((client, Secret::new(token.access_token)))
}
