use pgb_domain::models::Panels;
use pgb_panel::PanelResult;
use pgb_panel::client::{GetNodesParams, SimpleListParams};

use super::auth::{Panel, with_auth_retry};
use crate::Ctx;

// Limited admins may only read the simple list, and older panels only have the full one.
pub async fn fetch_node_names(ctx: &Ctx, panel: &Panels) -> PanelResult<Vec<String>> {
    let mut panel = Panel::new(panel.clone());
    let simple = with_auth_retry(ctx, &mut panel, |client| async move {
        client.get_nodes_simple(&SimpleListParams::all()).await
    })
    .await;
    match simple {
        Ok(resp) => Ok(resp.nodes.into_iter().map(|node| node.name).collect()),
        Err(err) if matches!(err.status(), Some(403 | 404)) => {
            let resp = with_auth_retry(ctx, &mut panel, |client| async move {
                client.get_nodes(&GetNodesParams::default()).await
            })
            .await?;
            Ok(resp.nodes.into_iter().map(|node| node.name).collect())
        }
        Err(err) => Err(err),
    }
}
