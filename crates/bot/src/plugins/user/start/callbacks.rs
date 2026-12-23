use pgb_core::i18n::tr;
use pgb_domain::format::dates::time_date;
use pgb_domain::repo::{channels as channels_repo, user as user_repo};
use pgb_services::billing::user_state::get_step;
use pgb_services::channel_gate::get_not_joined_channels;

use super::helpers;
use crate::framework::{CallbackEvent, CallbackFilter, EventCommon, HandlerResult};
use crate::keyboards::home::bhome_buttons;
use crate::middlewares::channel_join::{CHECK_JOIN_CALLBACK, build_channel_join_buttons};
use crate::plugins::PluginContext;
use crate::shared::utils::maintenance::bot_is_offline;

const BAN_STATUS: &str = "ban";

async fn check_join_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    if matches!(get_step(&ctx, user_id).await, Some(step) if step == BAN_STATUS) {
        return Ok(());
    }

    let not_joined = get_not_joined_channels(&ctx, user_id, true).await?;

    if not_joined.is_empty() {
        user_repo::clear_reactivatable_status(&ctx.app.db, user_id).await?;
        event.delete().await?;
        event.answer_text(tr("channel_gate.done", &[])).send().await?;
        let welcome_text = helpers::fetch_welcome_text(&ctx).await;
        event
            .respond(welcome_text)
            .buttons(bhome_buttons(&ctx, user_id).await?)
            .send()
            .await?;
        return Ok(());
    }

    let channels_count = channels_repo::get_all_channels(&ctx.app.db).await?.len();
    let now = time_date(None)?;
    let joined_count = channels_count.saturating_sub(not_joined.len());
    event
        .edit(tr("channel_gate.message", &[("date", &now.mf)]))
        .buttons(build_channel_join_buttons(&not_joined))
        .html()
        .send()
        .await?;
    event
        .answer_text(tr(
            "channel_gate.remaining",
            &[("joined", &joined_count), ("left", &not_joined.len())],
        ))
        .send()
        .await?;
    Ok(())
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_callback(
        CallbackFilter::new().data(CHECK_JOIN_CALLBACK),
        bot_is_offline(check_join_callback),
    )?;
    Ok(())
}
