use grammers_tl_types as tl;

use crate::framework::{EventCommon, HandlerResult, RawEvent, RawFilter};
use crate::plugins::PluginContext;
use crate::shared::business::access::{is_business_admin, register_connection};

pub fn setup(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_raw(
        RawFilter::new().types(|u| matches!(u, tl::enums::Update::BotBusinessConnect(_))),
        handle_business_connect,
    );
    Ok(())
}

async fn handle_business_connect(event: RawEvent) -> HandlerResult {
    let tl::enums::Update::BotBusinessConnect(update) = event.update() else {
        return Ok(());
    };
    let ctx = event.ctx();
    let tl::enums::BotBusinessConnection::Connection(connection) = &update.connection;
    let connection_id = connection.connection_id.as_str();
    let user_id = connection.user_id;
    tracing::info!("New business connection: connection_id={connection_id} user_id={user_id}");

    if !is_business_admin(ctx, Some(user_id)) {
        tracing::info!(
            "Access denied for business connection: user_id={user_id} (allowed={:?})",
            ctx.app.config.admin_ids
        );
        // The layer has no bot-side request to drop a business connection.
        tracing::warn!(
            "Error terminating business connection {connection_id}: disconnecting business connections is not supported by the API layer"
        );
        return Ok(());
    }

    register_connection(ctx, connection_id, user_id);
    tracing::info!("Authorized business connection registered for user_id={user_id}");
    Ok(())
}
