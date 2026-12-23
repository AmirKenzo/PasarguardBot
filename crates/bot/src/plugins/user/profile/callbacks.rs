use pgb_domain::repo::user as user_repo;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::home::home_back_button;
use crate::plugins::user::profile::messages::profile_message_text;
use crate::plugins::user::profile::states;
use crate::state;

pub async fn back_to_profile(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    state::set_step(ctx, user_id, states::STEP_MAIN).await;
    let Some(info) = user_repo::read_user(&ctx.app.db, user_id).await.ok().flatten() else {
        return Ok(());
    };
    let message = profile_message_text(event.client(), ctx, user_id, &info).await;
    event
        .edit(message)
        .buttons(vec![vec![home_back_button()]])
        .await?;
    Ok(())
}
