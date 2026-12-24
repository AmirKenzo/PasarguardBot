use pgb_core::i18n::{current_language, is_text, tr};
use pgb_domain::format::dates::time_date;
use pgb_domain::models::consts::user_status::AUTO_CLEAR;
use pgb_domain::repo::user as user_repo;
use pgb_services::Ctx;
use pgb_services::LogText;
use pgb_services::billing::sticky_discount::parse_discount_start_param;
use pgb_services::billing::user_state::{clear_user, get_step, set_step};
use pgb_services::channel_gate::get_not_joined_channels;
use pgb_services::payments::support::log_type;

use super::helpers;
use crate::framework::{
    EventCommon, HandlerResult, MessageEvent, MessageFilter, SendBuilder, stop_propagation,
};
use crate::keyboards::home::bhome_buttons;
use crate::middlewares::channel_join::{
    build_channel_join_buttons, is_reserved_start_param, parse_start_param,
};
use crate::plugins::PluginContext;
use crate::plugins::user::gift_codes::{parse_gift_start_param, redeem_for_user};
use crate::plugins::user::user_lang;
use crate::shared::start_params::is_documented_start_param;
use crate::shared::utils::help_download::{DownloadEvent, download_app_file};
use crate::shared::utils::maintenance::bot_is_offline;

const BAN_STATUS: &str = "ban";
const START_STEP: &str = "start";
const HOME_STEP: &str = "home";

fn now_text() -> String {
    pgb_core::time::local_now()
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

async fn start_command_filter(event: MessageEvent) -> bool {
    if event.is_channel() {
        return false;
    }
    let ctx = event.ctx().clone();
    if matches!(
        user_repo::get_user_status(&ctx.app.db, event.sender_id()).await,
        Ok(Some(status)) if status == BAN_STATUS
    ) {
        return false;
    }
    let text = event.text().to_string();
    let param = parse_start_param(&text);
    if !text.to_lowercase().starts_with("/start") && param.is_none() {
        return false;
    }
    !is_reserved_start_param(param.as_deref())
}

async fn start_command_handler(event: MessageEvent) -> HandlerResult {
    let ctx: Ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let db = ctx.app.db.clone();
    let param = parse_start_param(event.text());

    let user = user_repo::read_user(&db, user_id).await?;
    let left_before = user
        .as_ref()
        .and_then(|user| user.status.as_deref())
        .is_some_and(|status| AUTO_CLEAR.contains(&status));
    if left_before && let Some(cleared) = user_repo::clear_reactivatable_status(&db, user_id).await? {
        tracing::info!("User {user_id} returned — cleared DB status {cleared}");
    }
    let lang = current_language();
    let existing_user = user.is_some();

    tracing::info!("handling /start with param={param:?}");

    let referrer_id = helpers::referrer_from_param(&ctx, param.as_deref());
    if let Some(referrer_id) = referrer_id.filter(|id| *id != user_id) {
        if user_repo::read_user(&db, referrer_id).await?.is_none() {
            tracing::info!("Referral start parameter references unknown user: {referrer_id}");
        } else {
            if existing_user {
                let wlc = helpers::fetch_welcome_text(&ctx).await;
                SendBuilder::new(
                    ctx.tg.clone(),
                    user_id,
                    format!("{}\n\n{wlc}", tr("start.already_member", &[])),
                )
                .buttons(bhome_buttons(&ctx, user_id).await?)
                .send()
                .await?;
                let log = LogText::t(
                    "admin_logs.referral_existing_user",
                    &[
                        ("user_id", &user_id),
                        ("referrer_id", &referrer_id),
                        ("time", &now_text()),
                    ],
                );
                ctx.enqueue_log_markdown(log_type::REFERRAL, log).await;
                return stop_propagation();
            }

            let now = time_date(None)?;
            user_repo::add_user(&db, user_id, START_STEP, Some(now.stamp), Some(lang)).await?;

            let (success, _message) = user_repo::update_ref(&db, user_id, referrer_id).await?;
            if success {
                let bonus = helpers::referral_bonus(&ctx).await;
                let (bonus_text, bonus_line) = bonus.unwrap_or_default();
                let not_joined = get_not_joined_channels(&ctx, user_id, false).await?;

                if !not_joined.is_empty() {
                    let text = format!(
                        "{}\n\n{bonus_line}{}",
                        tr("start.invited", &[]),
                        tr("channel_gate.message", &[("date", &now.mf)])
                    );
                    SendBuilder::new(ctx.tg.clone(), user_id, text)
                        .buttons(build_channel_join_buttons(&not_joined))
                        .html()
                        .send()
                        .await?;
                } else {
                    let wlc = helpers::fetch_welcome_text(&ctx).await;
                    SendBuilder::new(
                        ctx.tg.clone(),
                        user_id,
                        format!("{}\n\n{bonus_line}{wlc}", tr("start.invited", &[])),
                    )
                    .buttons(bhome_buttons(&ctx, user_id).await?)
                    .send()
                    .await?;
                }

                let referrer_lang = user_lang(&ctx, referrer_id).await;
                let news = ctx.app.i18n.t(
                    "start.new_referral",
                    Some(referrer_lang),
                    &[("user_id", &user_id)],
                );
                SendBuilder::new(ctx.tg.clone(), referrer_id, news).send().await?;

                let gift = if bonus_text.is_empty() { "—" } else { &bonus_text };
                let log = LogText::t(
                    "admin_logs.referral_joined",
                    &[
                        ("user_id", &user_id),
                        ("referrer_id", &referrer_id),
                        ("gift", &gift),
                        ("time", &now_text()),
                    ],
                );
                ctx.enqueue_log_markdown(log_type::REFERRAL, log).await;
                return stop_propagation();
            }
        }
    } else if param
        .as_deref()
        .is_some_and(|p| p.to_lowercase().starts_with("ref_"))
    {
        tracing::info!("Invalid referral start parameter received: {param:?}");
    }

    let not_joined = get_not_joined_channels(&ctx, user_id, false).await?;
    if !not_joined.is_empty() {
        helpers::prompt_channel_join(&ctx, &event, lang, &not_joined).await?;
        return stop_propagation();
    }

    if !existing_user {
        let now = time_date(None)?;
        user_repo::add_user(&db, user_id, START_STEP, Some(now.stamp), Some(lang)).await?;
    }

    clear_user(&ctx, user_id).await;
    set_step(&ctx, user_id, START_STEP).await;
    let welcome_text = helpers::fetch_welcome_text(&ctx).await;

    if let Some(app_key) = helpers::resolve_app_download_param(param.as_deref()) {
        let download = DownloadEvent {
            chat_id: event.chat_id(),
            sender_id: user_id,
            message_id: event.id(),
            callback_query_id: None,
        };
        download_app_file(&ctx, &download, &app_key).await?;
    } else {
        let gift_code = parse_gift_start_param(param.as_deref());
        if parse_discount_start_param(param.as_deref()).is_some() {
            helpers::handle_discount_start_param(&ctx, user_id, param.as_deref()).await;
        } else if gift_code.is_none()
            && param.as_deref().is_some_and(|p| !p.is_empty())
            && !is_documented_start_param(param.as_deref())
        {
            tracing::info!("Unknown start param {param:?} — showing welcome menu");
        }
        helpers::send_welcome_menu(&ctx, &event, &welcome_text, user_id).await?;
        if let Some(code) = gift_code {
            let text = redeem_for_user(&ctx, user_id, &code).await;
            SendBuilder::new(ctx.tg.clone(), user_id, text).send().await?;
        }
    }

    stop_propagation()
}

async fn home_back_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let ctx = event.ctx().clone();
    if matches!(get_step(&ctx, event.sender_id()).await, Some(step) if step == BAN_STATUS) {
        return false;
    }
    is_text("home.back_button", event.text().trim())
}

async fn home_back_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    set_step(&ctx, user_id, HOME_STEP).await;
    SendBuilder::new(ctx.tg.clone(), user_id, tr("start.home", &[]))
        .buttons(bhome_buttons(&ctx, user_id).await?)
        .send()
        .await?;
    stop_propagation()
}

pub fn register(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(start_command_filter),
        bot_is_offline(start_command_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(home_back_filter),
        bot_is_offline(home_back_handler),
    )?;
    Ok(())
}
