use pgb_core::i18n::{current_language, language_code, tr, with_language};
use pgb_domain::format::dates::time_date;
use pgb_domain::language::can_choose;
use pgb_domain::repo::{settings as settings_repo, user as user_repo};
use pgb_services::billing::user_state::set_step;

use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter, stop_propagation,
};
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::markup::InlineButton;
use crate::plugins::PluginContext;
use crate::plugins::user::offline_callback;
use crate::plugins::user::start::fetch_welcome_text;
use crate::shared::guards::language_gate::{
    LANGUAGE_BACK, LANGUAGE_MENU, LANGUAGE_PREFIX, language_rows, take_pending_message,
};
use crate::shared::utils::maintenance::bot_is_offline;
use crate::shared::utils::rate_limit::{DEFAULT_DEBOUNCE_SECONDS, debounce_callback};

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new()
            .incoming()
            .func(|event: MessageEvent| async move {
                event.is_private() && event.text().trim().eq_ignore_ascii_case("/language")
            }),
        bot_is_offline(language_command),
    )?;
    plugin.on_callback(
        CallbackFilter::new()
            .func_sync(|event: &CallbackEvent| event.data().starts_with(LANGUAGE_PREFIX.as_bytes())),
        debounce_callback(DEFAULT_DEBOUNCE_SECONDS, offline_callback(language_callback)),
    )?;
    Ok(())
}

async fn language_command(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    if can_choose(&ctx.app, event.sender_id(), settings.as_deref()) {
        event
            .respond(tr("language.settings_prompt", &[]))
            .buttons(language_rows())
            .await?;
    } else {
        event.respond(tr("language.unavailable", &[])).await?;
    }
    stop_propagation()
}

async fn language_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx().clone();
    let user_id = event.sender_id();
    let settings = settings_repo::get_settings(&ctx.app.db).await;
    let settings = settings.as_deref();
    let allowed = can_choose(&ctx.app, user_id, settings);
    let data = event.data_str();

    if data == LANGUAGE_MENU {
        if allowed {
            let mut rows = language_rows();
            rows.push(vec![InlineButton::inline(
                tr("language.back", &[]),
                LANGUAGE_BACK,
            )]);
            event
                .edit(tr("language.settings_prompt", &[]))
                .buttons(rows)
                .await?;
        } else {
            event.answer_alert(tr("language.unavailable", &[])).await?;
        }
        return stop_propagation();
    }

    let picked = data
        .strip_prefix(LANGUAGE_PREFIX)
        .and_then(language_code)
        .filter(|_| allowed);
    // Switched off while the question was on the screen: go on in the current language.
    let lang = picked.unwrap_or_else(current_language);
    let pending = take_pending_message(&ctx, user_id).await;
    let known = user_repo::read_user(&ctx.app.db, user_id).await?.is_some();
    if picked.is_none() {
        event.answer_alert(tr("language.unavailable", &[])).await?;
    } else if known {
        user_repo::set_user_language(&ctx.app.db, user_id, lang).await?;
        let changed = ctx.app.i18n.t("language.changed", Some(lang), &[]);
        event.answer_text(changed).await?;
    }
    let _ = event.delete().await;

    if !known {
        let interrupted = match pending {
            Some(id) => MessageEvent::fetch(event.bot(), event.chat_id(), id)
                .await
                .unwrap_or_else(|err| {
                    tracing::warn!("could not read the first message of {user_id}: {err}");
                    None
                }),
            None => None,
        };
        if let Some(message) = interrupted {
            with_language(lang, event.bot().router().replay(message)).await;
            return stop_propagation();
        }
        let now = time_date(None)?;
        user_repo::add_user(&ctx.app.db, user_id, "start", Some(now.stamp), Some(lang)).await?;
    }

    set_step(&ctx, user_id, "home").await;
    with_language(lang, async {
        let markup = bhome_buttons(&ctx, user_id).await?;
        event
            .respond(fetch_welcome_text(&ctx).await)
            .buttons(markup)
            .await?;
        anyhow::Ok(())
    })
    .await?;
    stop_propagation()
}
