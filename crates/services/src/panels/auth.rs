use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use pgb_core::i18n::{I18n, tr};
use pgb_core::{Db, Secret};
use pgb_domain::crypto::decrypt_data;
use pgb_domain::models::Panels;
use pgb_domain::repo::{panels as panels_repo, secrets};
use pgb_panel::{
    AuthType, PanelAuth, PanelAuthenticator, PanelClient, PanelCookieStore, PanelResult, PanelType,
    PasswordProvider, RefreshLocks,
};
use serde_json::Value;

use super::cookies::format_cookie_validity;
use crate::Ctx;

#[derive(Clone, Debug)]
pub struct Panel {
    pub row: Panels,
    pub auth: PanelAuth,
}

impl Panel {
    pub fn new(row: Panels) -> Self {
        let auth = PanelAuth {
            code: row.code,
            base_url: row.base_url.clone(),
            username: row.username.clone(),
            password: Secret::new(row.password.clone()),
            cookie: Secret::new(row.cookie.clone()),
            auth_type: AuthType::from_db(Some(&row.auth_type)),
            panel_type: row.kind(),
        };
        Self { row, auth }
    }

    pub fn code(&self) -> i64 {
        self.row.code
    }

    pub fn name(&self) -> &str {
        &self.row.name
    }

    pub fn base_url(&self) -> &str {
        &self.row.base_url
    }

    pub fn cookie(&self) -> &str {
        self.auth.cookie.expose()
    }

    pub fn uses_api_key(&self) -> bool {
        self.auth.uses_api_key()
    }

    pub fn needs_cookie_refresh(&self) -> bool {
        self.auth.needs_cookie_refresh()
    }

    pub fn refresh_status(&self, lang: &str) -> String {
        if self.uses_api_key() {
            return I18n::global().t("panel_cookies.no_refresh", Some(lang), &[]);
        }
        format_cookie_validity(Some(self.cookie()), lang)
    }

    fn sync_cookie(&mut self) {
        self.row.cookie = self.auth.cookie.expose().to_string();
    }
}

pub async fn load_panel(ctx: &Ctx, code: i64) -> anyhow::Result<Option<Panel>> {
    Ok(panels_repo::get_panel_by_code(&ctx.app.db, code)
        .await?
        .map(Panel::new))
}

pub async fn load_all_panels(ctx: &Ctx) -> anyhow::Result<Vec<Panel>> {
    Ok(panels_repo::get_all_panels(&ctx.app.db)
        .await?
        .into_iter()
        .map(Panel::new)
        .collect())
}

struct DbCookieStore {
    db: Db,
}

#[async_trait]
impl PanelCookieStore for DbCookieStore {
    async fn load_cookie(&self, code: i64) -> anyhow::Result<Option<String>> {
        Ok(panels_repo::get_panel_by_code(&self.db, code)
            .await?
            .map(|panel| panel.cookie))
    }

    async fn save_cookie(&self, code: i64, cookie: &str) -> anyhow::Result<()> {
        panels_repo::update_panel(
            &self.db,
            code,
            vec![("cookie", Value::String(cookie.to_string()))],
        )
        .await?;
        Ok(())
    }
}

struct EncryptedPasswords;

impl PasswordProvider for EncryptedPasswords {
    fn panel_password(&self, panel: &PanelAuth) -> anyhow::Result<Secret> {
        let key = secrets::get_crypto_key()?;
        let plain = decrypt_data(panel.password.expose(), &key)?;
        Ok(Secret::new(plain))
    }
}

fn http_client() -> reqwest::Client {
    pgb_panel::shared_http_client().unwrap_or_else(|err| {
        tracing::error!("panel http client setup failed: {err}");
        reqwest::Client::new()
    })
}

pub fn authenticator(ctx: &Ctx) -> PanelAuthenticator {
    PanelAuthenticator::new(
        http_client(),
        Arc::new(DbCookieStore {
            db: ctx.app.db.clone(),
        }),
        Arc::new(EncryptedPasswords),
        RefreshLocks::global(),
    )
}

pub async fn refresh_panel_cookie(ctx: &Ctx, panel: &mut Panel) -> PanelResult<Secret> {
    let token = authenticator(ctx).refresh_cookie(&mut panel.auth).await;
    panel.sync_cookie();
    token
}

pub async fn with_auth_retry<T, F, Fut>(ctx: &Ctx, panel: &mut Panel, operation: F) -> PanelResult<T>
where
    F: FnMut(PanelClient) -> Fut,
    Fut: Future<Output = PanelResult<T>>,
{
    let result = authenticator(ctx)
        .with_auth_retry(&mut panel.auth, operation)
        .await;
    panel.sync_cookie();
    result
}

pub fn permission_labels(kind: PanelType, permissions: &[&str]) -> Vec<String> {
    permissions
        .iter()
        .map(|permission| {
            let name = permission.replace(':', "_");
            tr(&format!("panel_types.{}_{name}", kind.as_str()), &[])
        })
        .collect()
}

pub fn missing_permissions_text(kind: PanelType, missing: &[&str]) -> String {
    let labels: Vec<String> = permission_labels(kind, missing)
        .iter()
        .map(|label| format!("❌ {label}"))
        .collect();
    tr(
        "panel_types.missing_permissions",
        &[("permissions", &labels.join("\n"))],
    )
}

pub fn panel_auth_type_label(panel: &Panels, short: bool) -> &'static str {
    if !panel.kind().supports_password_login() {
        return if short { "API Token" } else { "🔑 API Token" };
    }
    let uses_api_key =
        pgb_panel::credential::panel_uses_api_key(AuthType::from_db(Some(&panel.auth_type)), &panel.cookie);
    match (uses_api_key, short) {
        (true, true) => "API Key",
        (true, false) => "🔑 API Key",
        (false, true) => "User/Pass",
        (false, false) => "👤 Username & Password",
    }
}
