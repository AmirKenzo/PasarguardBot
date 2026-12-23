use pgb_core::i18n::tr;
use pgb_domain::models::Panels;
use pgb_panel::PanelError;

use super::auth::{Panel, with_auth_retry};
use crate::Ctx;

#[derive(Debug, Clone)]
pub struct PanelRole {
    pub id: i64,
    pub name: String,
    pub is_owner: bool,
}

pub async fn fetch_panel_roles(
    ctx: &Ctx,
    panel: &Panels,
) -> anyhow::Result<(Vec<PanelRole>, Option<String>)> {
    let mut panel = Panel::new(panel.clone());
    let result = with_auth_retry(ctx, &mut panel, |client| async move {
        client.pasarguard()?.get_roles_simple().await
    })
    .await;
    let roles: Vec<PanelRole> = match result {
        Ok(response) => response
            .roles
            .into_iter()
            .map(|role| PanelRole {
                id: role.id,
                name: role.name,
                is_owner: role.is_owner,
            })
            .collect(),
        Err(PanelError::Status(status)) => {
            tracing::error!(
                "Failed to fetch panel roles panel={} status={}",
                panel.code(),
                status.status
            );
            let reason = if status.status == 403 {
                "panel_roles.not_owner"
            } else {
                "panel_roles.not_loaded"
            };
            return Ok((Vec::new(), Some(tr(reason, &[]))));
        }
        Err(err) => return Err(err.into()),
    };
    if roles.is_empty() {
        return Ok((Vec::new(), Some(tr("panel_roles.none_defined", &[]))));
    }
    Ok((roles, None))
}
