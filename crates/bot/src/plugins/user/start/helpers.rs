use grammers_tl_types as tl;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, current_language, tr};
use pgb_domain::format::dates::time_date;
use pgb_domain::models::{Channel, Settings};
use pgb_domain::repo::{referral as referral_repo, settings as settings_repo, user as user_repo};
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_services::Ctx;
use pgb_services::billing::referral_start::parse_referral_start_param;
use pgb_services::billing::sticky_discount::{
    apply_sticky_discount, format_sticky_applied_message, get_sticky_discount, parse_discount_start_param,
};
use pgb_telegram::{ParseMode, TextMessage};

use crate::framework::{EventCommon, MessageEvent, SendBuilder};
use crate::keyboards::Markup;
use crate::keyboards::home::bhome_buttons;
use crate::middlewares::channel_join::build_channel_join_buttons;
use crate::shared::start_params::{find_app_key_by_start_param, is_welcome_start_param};

const START_MESSAGE_KEY: &str = "start_message";
const START_REACTION_KEY: &str = "feature:start_reaction";
const START_REACTION_EMOJI_KEY: &str = "start_reaction_emoji";
const START_EFFECT_ID_KEY: &str = "start_effect_id";
const DEFAULT_START_REACTION_EMOJI: &str = "🔥";
const DEFAULT_START_EFFECT_ID: i64 = 5_046_509_860_389_126_442;

fn core_str(setting: Option<&Settings>, key: &str, default: &str) -> String {
    setting
        .and_then(|s| s.get_str(key))
        .unwrap_or_else(|| default.to_string())
}

fn core_i64(setting: Option<&Settings>, key: &str, default: i64) -> i64 {
    setting.and_then(|s| s.get_i64(key)).unwrap_or(default)
}

pub async fn is_start_reaction_enabled(ctx: &Ctx) -> bool {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return true;
    };
    let result: redis::RedisResult<Option<String>> = redis::cmd("GET")
        .arg(ctx.app.redis.key(START_REACTION_KEY))
        .query_async(&mut conn)
        .await;
    match result {
        Ok(Some(value)) => !matches!(value.as_str(), "0" | "false" | "False" | "off" | "OFF"),
        Ok(None) => true,
        Err(err) => {
            tracing::warn!("Redis get {START_REACTION_KEY}: {err}");
            true
        }
    }
}

pub async fn toggle_start_reaction(ctx: &Ctx) -> bool {
    let enabled = !is_start_reaction_enabled(ctx).await;
    let Some(mut conn) = ctx.app.redis.get().await else {
        return enabled;
    };
    let result: redis::RedisResult<()> = redis::cmd("SET")
        .arg(ctx.app.redis.key(START_REACTION_KEY))
        .arg(if enabled { "1" } else { "0" })
        .query_async(&mut conn)
        .await;
    if let Err(err) = result {
        tracing::warn!("Redis set {START_REACTION_KEY}: {err}");
    }
    enabled
}

pub async fn fetch_welcome_text(ctx: &Ctx) -> String {
    let default = default_bot_text(&ctx.app.i18n, START_MESSAGE_KEY, None).unwrap_or_default();
    get_bot_text(&ctx.app.db, START_MESSAGE_KEY, &default, None).await
}

pub fn resolve_app_download_param(param: Option<&str>) -> Option<String> {
    if is_welcome_start_param(param) {
        return None;
    }
    find_app_key_by_start_param(param)
}

pub async fn send_welcome_menu(
    ctx: &Ctx,
    event: &MessageEvent,
    welcome_text: &str,
    user_id: i64,
) -> anyhow::Result<()> {
    let setting = settings_repo::get_settings(&ctx.app.db).await;
    let setting = setting.as_deref();
    let reaction_on = is_start_reaction_enabled(ctx).await;
    let emoji = core_str(setting, START_REACTION_EMOJI_KEY, DEFAULT_START_REACTION_EMOJI);
    let emoji = emoji.trim().to_string();
    let effect_id = core_i64(setting, START_EFFECT_ID_KEY, DEFAULT_START_EFFECT_ID);

    if reaction_on && !emoji.is_empty() {
        let result = async {
            let peer = ctx.tg.resolve_peer(event.chat_id()).await?;
            ctx.tg
                .invoke(tl::functions::messages::SendReaction {
                    big: true,
                    add_to_recent: false,
                    peer,
                    msg_id: event.id(),
                    reaction: Some(vec![tl::enums::Reaction::Emoji(tl::types::ReactionEmoji {
                        emoticon: emoji,
                    })]),
                })
                .await
                .map_err(anyhow::Error::from)
        }
        .await;
        if let Err(err) = result {
            tracing::debug!("Could not send reaction to message {}: {err}", event.id());
        }
    }

    let markup = bhome_buttons(ctx, user_id).await?;
    if matches!(markup, Markup::Inline(_)) {
        let clear =
            tl::enums::ReplyMarkup::ReplyKeyboardHide(tl::types::ReplyKeyboardHide { selective: false });
        match SendBuilder::new(ctx.tg.clone(), user_id, "⏳")
            .buttons(clear)
            .send()
            .await
        {
            Ok(sent) => {
                if let Err(err) = sent.delete().await {
                    tracing::debug!("Could not delete keyboard clearing message for {user_id}: {err}");
                }
            }
            Err(err) => {
                tracing::debug!("Could not clear stale reply keyboard for {user_id}: {err}")
            }
        }
    }

    let markup_tl = markup.to_tl();
    let message = TextMessage::new(welcome_text, ParseMode::CustomMarkdown);
    let effect = (reaction_on && effect_id != 0).then_some(effect_id);
    if let Err(err) = ctx
        .tg
        .send_message_with_effect(user_id, &message, Some(markup_tl.clone()), effect)
        .await
    {
        let Some(effect_id) = effect else {
            return Err(err.into());
        };
        tracing::warn!("Welcome message with effect {effect_id} failed ({err}) — resending without it");
        ctx.tg
            .send_message_with_effect(user_id, &message, Some(markup_tl), None)
            .await?;
    }
    Ok(())
}

pub async fn handle_discount_start_param(ctx: &Ctx, user_id: i64, param: Option<&str>) -> bool {
    let Some(code) = parse_discount_start_param(param) else {
        return false;
    };

    let (ok, result) = apply_sticky_discount(ctx, user_id, &code).await;
    if ok && (result == "applied" || result == "already_applied") {
        if let Some(sticky) = get_sticky_discount(ctx, user_id).await {
            let mut message = format_sticky_applied_message(&sticky);
            if result == "already_applied" {
                message = tr("start.discount_already_active", &[("message", &message)]);
            }
            send_text(ctx, user_id, &message, ParseMode::CustomMarkdown).await;
        }
    } else if !ok {
        send_text(ctx, user_id, &format!("❌ {result}"), ParseMode::CustomMarkdown).await;
    }

    if ok {
        tracing::info!("Sticky discount {code} applied for user {user_id} via start={param:?}");
    } else {
        tracing::info!("Sticky discount {code} rejected for user {user_id}: {result}");
    }
    true
}

async fn send_text(ctx: &Ctx, user_id: i64, text: &str, mode: ParseMode) {
    let message = TextMessage::new(text, mode);
    if let Err(err) = ctx.tg.send_message(user_id, &message).await {
        tracing::error!("Failed to send message to {user_id}: {err}");
    }
}

pub async fn prompt_channel_join(
    ctx: &Ctx,
    event: &MessageEvent,
    lang: &str,
    not_joined: &[Channel],
) -> anyhow::Result<()> {
    let user_id = event.sender_id_opt().unwrap_or_default();
    let now = time_date(None)?;
    user_repo::add_user(&ctx.app.db, user_id, "start", Some(now.stamp), Some(lang)).await?;
    let text = tr("channel_gate.message", &[("date", &now.mf)]);
    event
        .reply(text)
        .buttons(build_channel_join_buttons(not_joined))
        .html()
        .send()
        .await?;
    Ok(())
}

pub async fn referral_bonus(ctx: &Ctx) -> Option<(String, String)> {
    let settings = referral_repo::get_referral_settings(&ctx.app.db).await?;
    let has_bonus = settings.referral_bonus_mode == "percent" || settings.referral_bonus_amount > 0;
    let describe = |lang| {
        describe_referral_side(
            &settings.referral_bonus_mode,
            settings.referral_bonus_amount,
            settings.referral_bonus_percent,
            settings.referral_bonus_max,
            lang,
        )
    };
    has_bonus.then(|| {
        let line = tr(
            "start.referral_bonus",
            &[("bonus", &describe(current_language()))],
        );
        (describe(DEFAULT_LANGUAGE), line)
    })
}

pub fn thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if value < 0 { format!("-{out}") } else { out }
}

fn describe_referral_side(mode: &str, amount: i64, percent: i64, max: i64, lang: &str) -> String {
    let i18n = I18n::global();
    if mode != "percent" {
        return i18n.t(
            "plan_buttons.price_toman",
            Some(lang),
            &[("price", &thousands(amount))],
        );
    }
    if max > 0 {
        return i18n.t(
            "start.percent_of_purchase_max",
            Some(lang),
            &[("percent", &percent), ("max", &thousands(max))],
        );
    }
    i18n.t("start.percent_of_purchase", Some(lang), &[("percent", &percent)])
}

pub fn referrer_from_param(ctx: &Ctx, param: Option<&str>) -> Option<i64> {
    parse_referral_start_param(ctx.app.config.bot_token.expose(), param?)
}
