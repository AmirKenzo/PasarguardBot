use pgb_domain::models::Panels;
use pgb_panel::PanelResult;

use super::auth::{Panel, with_auth_retry};
use crate::Ctx;

pub async fn fetch_node_names(ctx: &Ctx, panel: &Panels) -> PanelResult<Vec<String>> {
    let mut panel = Panel::new(panel.clone());
    let nodes = with_auth_retry(ctx, &mut panel, |client| async move { client.list_nodes().await }).await?;
    Ok(nodes.into_iter().map(|(_, name)| name).collect())
}
