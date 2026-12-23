use crate::keyboards::registry::is_menu_button;
use crate::keyboards::registry::static_text;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, tr};
use pgb_services::LogText;
use std::sync::Arc;

use pgb_domain::db::SqlValue;
use pgb_domain::format::PyNum;
use pgb_domain::format::conversions::{convert_storage, convert_storage_in};
use pgb_domain::format::dates::time_date;
use pgb_domain::models::{Panels, Settings};
use pgb_domain::repo::settings;
use pgb_domain::repo::user::{read_user, update_user};
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_services::Ctx;
use pgb_services::billing::media::create_qr_code;
use pgb_services::billing::panel_tools::{
    format_subscription_links_for_message, get_selected_single_config_links_text,
};
use pgb_services::billing::user_state::{get_step, set_step};
use pgb_services::panels::free_trial::{
    self, TrialAccount, TrialError, admin_unlimited_trial, is_iranian_number, phone_required, trial_panels,
};
use pgb_services::payments::support::log_type;
use pgb_services::webapp::panel_settings::{panel_test_duration_days, panel_test_volume_gb};
use pgb_telegram::FileSource;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::common::{
    is_keyboard_config_step, styled_callback_button, styled_copy_button, styled_webview_button,
};
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::markup::{InlineButton, ReplyButton, ReplyKeyboard};
use crate::middlewares::channel_join::{ensure_channel_membership, extract_start_param};
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::shared::utils::media::{Respond, respond_with_photo_and_text};

pub const MODULE_NAME: &str = "user.trial";
pub const MODULE_DESCRIPTION: &str = "User free trial flow";

const TRIAL_PICK_PREFIX: &str = "TrialPanel_";

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(free_trial_filter),
        bot_is_offline(free_trial_handler),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(trial_phone_verify_filter),
        bot_is_offline(trial_phone_verify_handler),
    )?;
    plugin.on_callback(
        CallbackFilter::new().pattern(r"^TrialPanel_\d+$"),
        bot_is_offline(trial_panel_pick_callback),
    )?;
    Ok(())
}

fn test_mode_on(setting: Option<&Settings>) -> bool {
    setting.is_some_and(|setting| setting.flag("test_mode"))
}

fn picker_rows(panels: &[Panels]) -> Vec<Vec<InlineButton>> {
    panels
        .iter()
        .map(|panel| {
            let volume = convert_storage(PyNum::Float(panel_test_volume_gb(panel)), None, None, false);
            let days = panel_test_duration_days(panel);
            vec![styled_callback_button(
                tr(
                    "trial.panel_button",
                    &[("panel", &panel.name), ("volume", &volume), ("days", &days)],
                ),
                format!("{TRIAL_PICK_PREFIX}{}", panel.code),
                None,
            )]
        })
        .collect()
}

async fn trial_panel_pick_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let data = event.data_str();
    let Some(code) = data
        .strip_prefix(TRIAL_PICK_PREFIX)
        .and_then(|raw| raw.parse::<i64>().ok())
    else {
        event
            .answer_alert(static_text("trial.invalid_choice"))
            .send()
            .await?;
        return stop_propagation();
    };

    let setting = settings::get_settings(&ctx.app.db).await;
    let unlimited = admin_unlimited_trial(&ctx, user_id, setting.as_deref());
    // Re-checked rather than trusted: the button may be minutes old, and the
    // trial could have been taken or switched off in between.
    if !unlimited && !test_mode_on(setting.as_deref()) {
        event.answer_alert(static_text("trial.off")).send().await?;
        return stop_propagation();
    }

    let user = read_user(&ctx.app.db, user_id).await?;
    if !unlimited && user.as_ref().and_then(|u| u.tested).unwrap_or(false) {
        event
            .answer_alert(static_text("trial.already_used"))
            .send()
            .await?;
        return stop_propagation();
    }

    let panels = trial_panels(&ctx, setting.as_deref()).await?;
    let Some(panel) = panels.iter().find(|panel| panel.code == code) else {
        event.answer_alert(static_text("trial.panel_gone")).send().await?;
        return stop_propagation();
    };

    let _ = event.delete().await;
    deliver_trial(&event, &ctx, user_id, panel.code).await;
    stop_propagation()
}

async fn free_trial_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let step = get_step(ctx, user_id).await;
    if step.as_deref() == Some("ban") || is_keyboard_config_step(step.as_deref()) {
        return false;
    }

    let msg = event.text();
    if msg.is_empty() {
        return false;
    }
    if extract_start_param(&event.to_any()).is_some_and(|param| param.to_lowercase() == "free") {
        return true;
    }
    is_menu_button(&ctx.app.db, "bt.menu_get_trial", msg).await
}

pub async fn free_trial_handler<E: Respond + EventCommon>(event: E) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let setting = settings::get_settings(&ctx.app.db).await;
    let unlimited = admin_unlimited_trial(&ctx, user_id, setting.as_deref());
    if !unlimited && !ensure_channel_membership(&event, false).await? {
        return stop_propagation();
    }
    if !unlimited && !test_mode_on(setting.as_deref()) {
        let markup = bhome_buttons(&ctx, user_id).await?;
        event
            .respond_with(static_text("trial.disabled_by_admin"))
            .buttons(markup)
            .await?;
        return stop_propagation();
    }
    let panels = trial_panels(&ctx, setting.as_deref()).await?;
    if panels.is_empty() {
        let markup = bhome_buttons(&ctx, user_id).await?;
        event
            .respond_with(static_text("trial.no_panel"))
            .buttons(markup)
            .await?;
        return stop_propagation();
    }

    let user = read_user(&ctx.app.db, user_id).await?;
    if !unlimited && phone_required(setting.as_deref(), user.as_ref()) {
        let request = ReplyKeyboard::resized(vec![vec![ReplyButton::request_phone(static_text(
            "trial.share_phone_button",
        ))]]);
        event
            .respond_with(static_text("trial.phone_prompt"))
            .buttons(request)
            .await?;
        set_step(&ctx, user_id, "test_phone_verify").await;
        return stop_propagation();
    }

    if !unlimited && user.as_ref().and_then(|u| u.tested).unwrap_or(false) {
        let markup = bhome_buttons(&ctx, user_id).await?;
        event
            .respond_with(static_text("trial.already_taken"))
            .buttons(markup)
            .await?;
        return stop_propagation();
    }

    if panels.len() > 1 {
        let rows = picker_rows(&panels);
        event
            .respond_with(static_text("trial.pick"))
            .buttons(&rows)
            .await?;
        return stop_propagation();
    }

    deliver_trial(&event, &ctx, user_id, panels[0].code).await;
    stop_propagation()
}

async fn trial_phone_verify_filter(event: MessageEvent) -> bool {
    if event.is_channel() || !event.is_private() {
        return false;
    }
    if event.contact().is_none() {
        return false;
    }
    get_step(event.ctx(), event.sender_id()).await.as_deref() == Some("test_phone_verify")
}

async fn trial_phone_verify_handler(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let Some(contact) = event.contact().cloned() else {
        return Ok(());
    };
    let sender = event.get_sender().await?;
    let (first_name, last_name, username) = match sender {
        Some(user) => (
            user.first_name.unwrap_or_default(),
            user.last_name.unwrap_or_default(),
            user.username.filter(|s| !s.is_empty()),
        ),
        None => (String::new(), String::new(), None),
    };
    let username_text = username
        .clone()
        .unwrap_or_else(|| fa("trial.no_username").to_string());
    let full_name = format!("{first_name} {last_name}").trim().to_string();
    let phone_number = contact.phone_number.clone();
    let phone_log = |key| {
        LogText::t(
            key,
            &[
                ("user_id", &user_id),
                ("name", &full_name),
                ("username", &username_text),
                ("phone", &phone_number),
            ],
        )
    };

    if contact.user_id != user_id {
        event.respond(static_text("trial.phone_not_yours")).await?;
        ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.trial_phone_rejected"))
            .await;
        return stop_propagation();
    }

    if is_iranian_number(Some(&phone_number)) {
        ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.trial_phone_verified"))
            .await;

        let saved = update_user(
            &ctx.app.db,
            user_id,
            vec![("number", SqlValue::from(phone_number.clone()))],
        )
        .await
        .unwrap_or(false);
        if saved {
            let text = static_text("trial.phone_saved");
            let markup = bhome_buttons(&ctx, user_id).await?;
            event.respond(text).buttons(markup).await?;
            set_step(&ctx, user_id, "start").await;
        } else {
            event.respond(static_text("trial.phone_failed")).await?;
            ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.trial_phone_failed"))
                .await;
        }
    } else {
        event.respond(static_text("trial.phone_not_iranian")).await?;
        ctx.enqueue_log_markdown(log_type::OTHER, phone_log("admin_logs.trial_phone_rejected"))
            .await;
    }
    stop_propagation()
}

fn trial_default_text(ctx: &Ctx) -> String {
    default_bot_text(&ctx.app.i18n, "test_config_delivery_message", None).unwrap_or_default()
}

async fn deliver_trial<E: Respond + EventCommon>(event: &E, ctx: &Ctx, user_id: i64, panel_code: i64) {
    let result = match free_trial::claim(ctx, user_id, panel_code).await {
        Ok(account) => send_trial(event, ctx, user_id, &account).await,
        Err(TrialError::Refused(message)) => {
            let _ = event.respond_with(message).await;
            return;
        }
        Err(TrialError::Failed(err)) => Err(err),
    };
    if let Err(err) = result {
        tracing::error!("trial delivery failed for {user_id}: {err}");
        let _ = event.respond_with(static_text("trial.failed")).await;
    }
}

async fn send_trial<E: Respond + EventCommon>(
    event: &E,
    ctx: &Ctx,
    user_id: i64,
    account: &TrialAccount,
) -> anyhow::Result<()> {
    let code_service = account.code;
    let username = &account.username;
    let added_user = &account.user;
    let creation_time = account.creation_time;
    let db = &ctx.app.db;
    let panel = &account.panel;
    let test_duration_days = account.duration_days;
    let (creation_text, creation_unit) = if creation_time < 1.0 {
        (
            format!("{:.0}", creation_time * 1000.0),
            static_text("trial.milliseconds"),
        )
    } else {
        (format!("{creation_time:.2}"), static_text("trial.seconds"))
    };

    let (links_text, primary_url) = format_subscription_links_for_message(
        panel,
        &account.subscription_url,
        static_text("trial.link_label"),
        static_text("trial.tunnel_label"),
    );
    let single_links = get_selected_single_config_links_text(panel, Some(added_user.id)).await;
    let single_section = if single_links.is_empty() {
        String::new()
    } else {
        tr("trial.single_links", &[("links", &single_links)])
    };
    let qr = create_qr_code(&primary_url)?;
    let volume_text = convert_storage(PyNum::Float(account.volume_gb), None, None, false);

    let template_default = trial_default_text(ctx);
    let template = get_bot_text(db, "test_config_delivery_message", &template_default, None)
        .await
        .replace("`{subscription_url}`", "{subscription_url}");
    let txt = template
        .replace("{creation_time}", &format!("{creation_text} {creation_unit}"))
        .replace("{service_code}", &code_service.to_string())
        .replace("{account_name}", username)
        .replace("{test_volume}", &volume_text)
        .replace("{test_duration}", &test_duration_days.to_string())
        .replace("{subscription_url}", &links_text)
        .replace("{config_links}", &single_links)
        .replace("{config_links_with_txt}", &single_section);

    let trial_buttons: Vec<Vec<InlineButton>> = vec![
        vec![styled_webview_button(
            static_text("trial.details_button"),
            primary_url.clone(),
            None,
        )],
        vec![styled_copy_button(
            static_text("trial.copy_button"),
            primary_url.clone(),
            None,
        )],
    ];
    let short_caption = tr(
        "trial.created",
        &[
            ("code", &code_service),
            ("name", &username),
            ("url", &primary_url),
        ],
    );
    respond_with_photo_and_text(
        event,
        FileSource::Bytes {
            name: Some(format!("{code_service}.png")),
            data: Arc::new(qr),
        },
        &txt,
        &short_caption,
        Some(&trial_buttons),
    )
    .await?;

    log_trial(ctx, user_id, account, &links_text).await
}

async fn log_trial(ctx: &Ctx, user_id: i64, account: &TrialAccount, links_text: &str) -> anyhow::Result<()> {
    let TrialAccount {
        code,
        username,
        panel,
        duration_days,
        ..
    } = account;
    let (full_name, user_username) = match ctx.tg.get_user(user_id).await {
        Ok(info) => {
            let full = format!(
                "{} {}",
                info.first_name.unwrap_or_else(|| fa("trial.no_name").into()),
                info.last_name.unwrap_or_default()
            );
            (
                full.trim().to_string(),
                info.username
                    .unwrap_or_else(|| fa("trial.no_username_log").into()),
            )
        }
        Err(_) => (
            fa("trial.no_name").to_string(),
            fa("trial.no_username_log").to_string(),
        ),
    };
    let now = time_date(None)?;
    let volume_in = |lang| convert_storage_in(PyNum::Float(account.volume_gb), None, None, false, lang);
    let render = |lang| {
        I18n::global().t(
            "admin_logs.trial_taken",
            Some(lang),
            &[
                ("name", &full_name),
                ("user_id", &user_id),
                ("username", &user_username),
                ("volume", &volume_in(lang)),
                ("days", duration_days),
                ("date", &now.mf),
                ("jalali_date", &now.jf),
                ("code", code),
                ("config", username),
                ("panel_code", &panel.code),
                ("panel", &panel.name),
                ("links", &links_text),
            ],
        )
    };
    let log = LogText::new(render(DEFAULT_LANGUAGE), render("en"));
    ctx.enqueue_log_markdown(log_type::OTHER, log).await;
    Ok(())
}
