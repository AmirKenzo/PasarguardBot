use crate::keyboards::registry::static_text;
use pgb_core::Db;
use pgb_core::i18n::fa;
use pgb_core::i18n::tr;
use pgb_domain::format::conversions::convert_storage;
use pgb_domain::format::{PyNum, format_ip_limit};
use pgb_domain::models::panels::Panels;
use pgb_domain::models::plans::Plan;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{
    panels as panels_repo, plans as plans_repo, settings as settings_repo, user as user_repo,
};
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_services::Ctx;
use pgb_services::billing::direct_pay::KIND_VPN;
use pgb_services::billing::direct_pay_flow;
use pgb_services::billing::sticky_discount::{discounted_price, get_sticky_discount};
use pgb_services::billing::user_state::{
    delete_data_many, get_data, get_data_many, get_step, set_data, set_data_many, set_step,
};
use pgb_services::billing::vpn_purchase::{
    UnconfirmedService, VpnPurchase, create_vpn_purchase_for_user, custom_plan, is_custom_plan_id,
};
use pgb_services::panels::custom_buy::panel_custom_buy_enabled;
use pgb_services::webapp::locations::{LocationsBlock, resolve_plan_locations};
use pgb_services::webapp::panel_settings::panel_display_mode;
use serde_json::Value;

use crate::framework::{CallbackEvent, EventCommon, HandlerResult, IntoMarkup, MessageEvent};
use crate::keyboards::buy::{
    build_buy_confirm_button_rows, build_buy_service_selection_rows, build_buy_username_prompt_rows,
    buy_back_button, buy_custom_button,
};
use crate::keyboards::home::bhome_buttons;
use crate::keyboards::{InlineButton, InlineRows};
use crate::plugins::user::balance::{direct_pay_balance_rows, start_direct_pay_topup};
use crate::plugins::user::services::helpers::create_balance_button;
use crate::plugins::user::user_lang;
use crate::shared::guards::callback_guards::notify_session_expired;
use crate::shared::keyboards::duration_buttons::build_duration_inline_button;
use crate::shared::keyboards::panel_buttons::build_panel_display_button;
use crate::shared::keyboards::plan_buttons::build_plan_inline_button;
use crate::shared::utils::username::handle_buy_username_conflict;

use super::states;

pub const LOCATIONS_PLACEHOLDER: &str = "{locations}";
#[derive(Clone)]
pub enum Source {
    Callback(CallbackEvent),
    Message(MessageEvent),
}

impl From<CallbackEvent> for Source {
    fn from(event: CallbackEvent) -> Self {
        Self::Callback(event)
    }
}

impl From<MessageEvent> for Source {
    fn from(event: MessageEvent) -> Self {
        Self::Message(event)
    }
}

impl Source {
    pub fn ctx(&self) -> &Ctx {
        match self {
            Self::Callback(event) => event.ctx(),
            Self::Message(event) => event.ctx(),
        }
    }

    pub fn user_id(&self) -> i64 {
        match self {
            Self::Callback(event) => event.sender_id(),
            Self::Message(event) => event.sender_id(),
        }
    }

    pub fn is_callback(&self) -> bool {
        matches!(self, Self::Callback(_))
    }

    pub async fn answer(&self, text: &str, alert: bool) {
        if let Self::Callback(event) = self
            && let Err(err) = event.answer().message(text).alert(alert).send().await
        {
            tracing::debug!("answer failed: {err}");
        }
    }

    pub async fn respond(
        &self,
        text: &str,
        markup: impl IntoMarkup + Clone,
        link_preview: bool,
    ) -> HandlerResult {
        match self {
            Self::Callback(event) => {
                event
                    .respond(text)
                    .link_preview(link_preview)
                    .buttons(markup)
                    .send()
                    .await?;
            }
            Self::Message(event) => {
                event
                    .respond(text)
                    .link_preview(link_preview)
                    .buttons(markup)
                    .send()
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn show(&self, text: &str, markup: impl IntoMarkup + Clone, edit: bool) -> HandlerResult {
        if let (Self::Callback(event), true) = (self, edit) {
            event
                .edit(text)
                .link_preview(false)
                .buttons(markup.clone())
                .send()
                .await?;
            return Ok(());
        }
        self.respond(text, markup, false).await
    }
}

fn inline(text: &str, data: &str) -> InlineButton {
    InlineButton::inline(text, data)
}

pub fn default_text(ctx: &Ctx, key: &str) -> String {
    default_bot_text(&ctx.app.i18n, key, None).unwrap_or_default()
}

pub async fn bot_text(ctx: &Ctx, key: &str, lang: &str) -> String {
    let default = default_text(ctx, key);
    get_bot_text(&ctx.app.db, key, &default, Some(lang)).await
}

pub async fn format_bot_text(ctx: &Ctx, key: &str, lang: &str, placeholders: &[(&str, String)]) -> String {
    let mut template = bot_text(ctx, key, lang).await;
    for (name, value) in placeholders {
        template = template.replace(&format!("{{{name}}}"), value);
    }
    template
}

pub async fn check_user_balance(ctx: &Ctx, user_id: i64, required_amount: i64) -> (bool, String) {
    let Some(user) = user_repo::read_user(&ctx.app.db, user_id).await.ok().flatten() else {
        return (false, tr("reseller.user_not_found", &[]));
    };
    let balance = user.amount.unwrap_or(0);
    if balance < 0 {
        return (false, tr("services.negative_balance", &[]));
    }
    if balance < required_amount {
        return (false, String::new());
    }
    (true, tr("services.balance_enough", &[]))
}

pub async fn buy_intro_text(ctx: &Ctx, lang: &str) -> String {
    bot_text(ctx, "buy_service_intro", lang).await
}

pub async fn generate_volume_buttons(
    ctx: &Ctx,
    panel_code: i64,
    duration: Option<i64>,
    duration_group: Option<&[i64]>,
    back_data: &str,
) -> InlineRows {
    let db = &ctx.app.db;
    let plans: Vec<Plan> = match duration_group {
        Some(group) => plans_repo::get_all_plans(db, Some(panel_code), None)
            .await
            .into_iter()
            .filter(|plan| group.contains(&plan.duration))
            .collect(),
        None => plans_repo::get_all_plans(db, Some(panel_code), duration).await,
    };
    let panel = panels_repo::get_panel_by_code(db, panel_code)
        .await
        .ok()
        .flatten();

    let mut volume_buttons: InlineRows = Vec::new();
    if !plans.is_empty() {
        let mut sorted = plans;
        sorted.sort_by(|a, b| a.storage.total_cmp(&b.storage));
        for plan in &sorted {
            let button =
                build_plan_inline_button(plan, panel.as_ref(), format!("SelectPlan_{}", plan.id), "buy");
            volume_buttons.push(vec![button]);
        }
    }
    if panel.as_ref().is_some_and(panel_custom_buy_enabled) {
        volume_buttons.push(vec![
            buy_custom_button(ctx, format!("CustomBuy_{panel_code}")).await,
        ]);
    }
    if volume_buttons.is_empty() {
        return vec![vec![inline(static_text("services.no_panel_plan"), "no_plans")]];
    }
    volume_buttons.push(vec![buy_back_button(ctx, back_data).await]);
    volume_buttons
}

pub async fn resolve_buy_plan_from_session(ctx: &Ctx, user_id: i64) -> Option<Plan> {
    let session = get_data_many(
        ctx,
        user_id,
        &[
            "selected_plan_id",
            "gig",
            "custom_days",
            "custom_price",
            "custom_ip_limit",
        ],
    )
    .await;
    let plan_id = session.get("selected_plan_id").cloned().unwrap_or(Value::Null);
    if is_custom_plan_id(&plan_id) {
        let storage = session.get("gig").and_then(value_f64)?;
        let days = session.get("custom_days").and_then(value_i64)?;
        let price = session.get("custom_price").and_then(value_f64)?;
        let ip_limit = session.get("custom_ip_limit").and_then(value_i64).unwrap_or(0);
        return Some(custom_plan(storage, days, price as i64, ip_limit));
    }
    let plan_id = value_i64(&plan_id)?;
    plans_repo::get_plan(&ctx.app.db, plan_id).await
}

pub async fn clear_custom_buy_session(ctx: &Ctx, user_id: i64) {
    delete_data_many(ctx, user_id, &["custom_days", "custom_price", "custom_ip_limit"]).await;
}

pub async fn build_buy_panel_rows(ctx: &Ctx, panels: &[Panels]) -> InlineRows {
    let mut buttons = Vec::with_capacity(panels.len());
    for panel in panels {
        buttons.push(build_panel_display_button(&ctx.app.db, panel, format!("BuyVPN_{}", panel.code)).await);
    }
    build_buy_service_selection_rows(ctx, buttons, 2).await
}

pub async fn show_buy_service_selection(source: &Source, lang: &str) -> HandlerResult {
    let ctx = source.ctx();
    let user_id = source.user_id();
    let db = &ctx.app.db;
    let panels = panels_repo::get_available_panels(db).await.unwrap_or_default();
    let settings = settings_repo::get_settings(db).await;
    set_step(ctx, user_id, "selectLocation").await;
    let single_panel =
        settings.as_ref().is_some_and(|s| s.flag("single_panel_buy_mode")) && panels.len() == 1;

    if single_panel {
        return show_buy_vpn_plans(source, &panels[0], lang, "DataCancel").await;
    }
    let rows = build_buy_panel_rows(ctx, &panels).await;
    let intro = buy_intro_text(ctx, lang).await;
    source.show(&intro, rows, true).await
}

pub async fn show_buy_vpn_plans(
    source: &Source,
    panel: &Panels,
    lang: &str,
    back_data: &str,
) -> HandlerResult {
    let ctx = source.ctx();
    let user_id = source.user_id();
    let db = &ctx.app.db;
    let selected_code = panel.code;

    if !panels_repo::panel_shop_sale_enabled(panel) {
        return reply_refusal(source, static_text("shop.panel_not_for_sale")).await;
    }

    if panels_repo::is_panel_at_capacity(db, selected_code)
        .await
        .unwrap_or(false)
    {
        let current_services = panels_repo::count_panel_users(db, selected_code)
            .await
            .unwrap_or(0);
        let limit = panels_repo::panel_user_limit(panel)
            .map_or_else(|| "None".to_string(), |limit| limit.to_string());
        let msg = tr(
            "shop.panel_full",
            &[
                ("panel", &panel.name),
                ("count", &current_services),
                ("limit", &limit),
            ],
        );
        return reply_refusal(source, &msg).await;
    }

    let display_mode = panel_display_mode(panel);
    let custom_enabled = panel_custom_buy_enabled(panel);
    let (message, buttons) = if display_mode == "duration_first" {
        let durations = plans_repo::get_unique_durations(db, selected_code).await;
        if durations.is_empty() && !custom_enabled {
            return reply_refusal(source, static_text("services.no_renewal_plan")).await;
        }
        let mut buttons = duration_selection_rows(db, selected_code, &durations).await;
        if custom_enabled {
            buttons.push(vec![
                buy_custom_button(ctx, format!("CustomBuy_{selected_code}")).await,
            ]);
        }
        buttons.push(vec![buy_back_button(ctx, back_data).await]);
        let message = bot_text(ctx, "buy_select_duration_message", lang).await;
        (message, buttons)
    } else {
        let panel_volume_text = bot_text(ctx, "buy_select_panel_volume_message", lang).await;
        let message = panel_volume_text.replace("{panel_name}", &panel.name);
        let buttons = generate_volume_buttons(ctx, selected_code, None, None, back_data).await;
        if is_no_plans_markup(&buttons) {
            return reply_refusal(source, static_text("services.no_renewal_plan")).await;
        }
        (message, buttons)
    };

    clear_custom_buy_session(ctx, user_id).await;
    set_step(ctx, user_id, "selectData").await;
    set_data(ctx, user_id, "panel", Value::from(selected_code)).await;
    source.show(&message, buttons, true).await
}

async fn duration_selection_rows(db: &Db, panel_code: i64, durations: &[i64]) -> InlineRows {
    let mut sorted = durations.to_vec();
    sorted.sort();
    let mut rows: InlineRows = Vec::new();
    for chunk in sorted.chunks(2) {
        let mut row = Vec::with_capacity(chunk.len());
        for &duration in chunk {
            let data = format!("SelectDurationGroupForBuy:{panel_code}:{duration}");
            row.push(build_duration_inline_button(db, panel_code, duration, data, "buy").await);
        }
        rows.push(row);
    }
    rows
}

fn is_no_plans_markup(buttons: &InlineRows) -> bool {
    matches!(buttons.as_slice(), [row] if matches!(row.as_slice(), [button] if button.callback_data() == Some(b"no_plans".as_slice())))
}

async fn reply_refusal(source: &Source, text: &str) -> HandlerResult {
    if source.is_callback() {
        source.answer(text, true).await;
        return Ok(());
    }
    source.respond(text, Option::<InlineRows>::None, true).await
}

pub async fn buy_username_context(ctx: &Ctx, user_id: i64) -> (Option<Panels>, Value, Option<Plan>) {
    let panel_code = get_data(ctx, user_id, "panel").await;
    let panel = match value_i64(&panel_code) {
        Some(code) => panels_repo::get_panel_by_code(&ctx.app.db, code)
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let gig = get_data(ctx, user_id, "gig").await;
    let plan = resolve_buy_plan_from_session(ctx, user_id).await;
    (panel, gig, plan)
}

pub async fn buy_plan_locations(ctx: &Ctx, panel: &Panels, plan: &Plan) -> Option<LocationsBlock> {
    match resolve_plan_locations(ctx, panel, plan).await {
        Ok(block) => block,
        Err(err) => {
            tracing::warn!("failed to load plan locations: {err}");
            Some(LocationsBlock {
                text: tr("shop.nodes_failed", &[]),
                custom: false,
            })
        }
    }
}

pub fn fill_locations(template: &str, block: Option<&LocationsBlock>) -> String {
    match block {
        None => replace_locations_section(template, None),
        Some(block) if block.custom => replace_locations_section(template, Some(&block.text)),
        Some(block) => template.replace(
            LOCATIONS_PLACEHOLDER,
            if block.text.is_empty() { " " } else { &block.text },
        ),
    }
}

fn replace_locations_section(template: &str, replacement: Option<&str>) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut owned: Vec<String> = Vec::new();
    for line in template.split('\n') {
        if line.contains(LOCATIONS_PLACEHOLDER) {
            if let Some(last) = kept.last()
                && last.contains(fa("shop.locations_marker"))
                && !last.contains('{')
            {
                kept.pop();
            }
            if let Some(text) = replacement {
                owned.push(text.to_string());
            }
            kept.push("\u{0}");
            continue;
        }
        kept.push(line);
    }
    let mut owned_iter = owned.into_iter();
    kept.into_iter()
        .map(|line| {
            if line == "\u{0}" {
                owned_iter.next().unwrap_or_default()
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn plan_storage_text(plan: &Plan, gig: f64) -> String {
    convert_storage(
        PyNum::Float(gig),
        Some(&plan.plan_type),
        Some(&plan.data_limit_reset_strategy),
        false,
    )
}

pub async fn buy_confirm_text(
    ctx: &Ctx,
    username: &str,
    panel: &Panels,
    gig: f64,
    plan: &Plan,
    lang: &str,
) -> String {
    let locations = buy_plan_locations(ctx, panel, plan).await;
    let ip_limit_text = format_ip_limit(Some(plan.ip_limit));
    let volume_text = plan_storage_text(plan, gig);
    let template = bot_text(ctx, "config_purchase_confirm", lang).await;
    fill_locations(&template, locations.as_ref())
        .replace("{volume}", &volume_text)
        .replace("{duration}", &plan.duration.to_string())
        .replace("{config_name}", username)
        .replace("{config_type}", &panel.name)
        .replace("{user_limit}", &ip_limit_text)
        .replace("{price}", &fmt_int_commas(plan.price as i64))
}

pub async fn show_buy_username_prompt(source: &Source) -> HandlerResult {
    let ctx = source.ctx();
    let lang = user_lang(ctx, source.user_id()).await;
    let username_message = bot_text(ctx, "enter_username_message", lang).await;
    let markup = build_buy_username_prompt_rows(ctx).await;
    source.show(&username_message, markup, true).await
}

pub async fn load_purchase_context(ctx: &Ctx, user_id: i64) -> (Value, Value, Option<Plan>) {
    let gig = get_data(ctx, user_id, "gig").await;
    let panel_code = get_data(ctx, user_id, "panel").await;
    let plan = resolve_buy_plan_from_session(ctx, user_id).await;
    (gig, panel_code, plan)
}

pub async fn confirm_buy_username(source: &Source, username: &str, edit: bool) -> HandlerResult {
    let ctx = source.ctx();
    let user_id = source.user_id();
    let (panel, gig, plan) = buy_username_context(ctx, user_id).await;
    let lang = user_lang(ctx, user_id).await;
    let (Some(panel), Some(plan)) = (panel, plan) else {
        return source
            .respond(
                static_text("services.details_missing"),
                Option::<InlineRows>::None,
                true,
            )
            .await;
    };
    let gig_value = value_f64(&gig).unwrap_or(0.0);
    let mut confirm_text = buy_confirm_text(ctx, username, &panel, gig_value, &plan, lang).await;

    let sticky = get_sticky_discount(ctx, user_id).await;
    let new_price = match &sticky {
        Some(sticky) => discounted_price(plan.price, sticky.discount_percentage),
        None => plan.price as i64,
    };
    let shortfall = direct_pay_flow::invoice_shortfall_notice(ctx, user_id, new_price, false).await;
    let buttons: InlineRows = if let Some(sticky) = &sticky {
        confirm_text = tr(
            "shop.discount_line",
            &[
                ("text", &confirm_text),
                ("code", &sticky.code),
                ("percent", &sticky.discount_percentage),
                ("price", &fmt_int_commas(new_price)),
            ],
        );
        let mut rows = vec![vec![inline(static_text("shop.active_discount"), "none")]];
        rows.extend(
            build_buy_confirm_button_rows(
                ctx,
                "Confirm_buy",
                "DataCancel",
                states::DISCOUNT_DATA,
                false,
                shortfall.is_some(),
            )
            .await,
        );
        set_data_many(
            ctx,
            user_id,
            &[
                ("codetakhfif", Value::from(sticky.code.clone())),
                ("codetakhfif_newprice", Value::from(new_price)),
            ],
            None,
        )
        .await;
        set_step(ctx, user_id, "Takhfif_confirm_purchase").await;
        rows
    } else {
        let rows = build_buy_confirm_button_rows(
            ctx,
            &format!("confirm_purchase_{}_{:?}", panel.code, gig_value),
            "DataCancel",
            states::DISCOUNT_DATA,
            true,
            shortfall.is_some(),
        )
        .await;
        set_step(ctx, user_id, "crconf").await;
        rows
    };
    if let Some(notice) = shortfall {
        confirm_text = format!("{confirm_text}\n\n{notice}");
    }
    set_data(ctx, user_id, "username", Value::from(username)).await;
    if edit {
        return source.show(&confirm_text, buttons, true).await;
    }
    source.respond(&confirm_text, buttons, false).await
}

pub async fn complete_vpn_purchase(
    source: &Source,
    amount: i64,
    discount_code: Option<&str>,
) -> HandlerResult {
    let ctx = source.ctx();
    let user_id = source.user_id();
    let (gig, panel_code, plan) = load_purchase_context(ctx, user_id).await;
    if gig.is_null() || panel_code.is_null() || plan.is_none() {
        let markup = bhome_buttons(ctx, user_id).await?;
        return source
            .show(static_text("services.details_missing"), markup, true)
            .await;
    }

    let username = get_data(ctx, user_id, "username").await;
    let (sufficient, mut message) = check_user_balance(ctx, user_id, amount).await;
    if !sufficient {
        let direct_pay = direct_pay_flow::is_direct_pay_enabled(ctx).await;
        if message.is_empty() {
            let product_label = fa("shop.vpn_product");
            let volume_text = plan
                .as_ref()
                .map(|plan| plan_storage_text(plan, value_f64(&gig).unwrap_or(0.0)))
                .unwrap_or_default();
            if direct_pay {
                if let Some(code) = discount_code {
                    set_data(ctx, user_id, "discount_code", Value::from(code)).await;
                }
                direct_pay_flow::mark_direct_pay_ready(
                    ctx,
                    user_id,
                    KIND_VPN,
                    amount,
                    product_label,
                    &volume_text,
                )
                .await;
                if let Source::Callback(event) = source
                    && start_direct_pay_topup(event).await?
                {
                    return Ok(());
                }
            }
            message = direct_pay_flow::build_insufficient_balance_message(
                ctx,
                user_id,
                amount,
                product_label,
                &volume_text,
                None,
                false,
            )
            .await;
        }
        if let Source::Callback(event) = source {
            let _ = event.delete().await;
        }
        let home = bhome_buttons(ctx, user_id).await?;
        source.respond("💸", home, true).await?;
        let balance_button = if direct_pay {
            direct_pay_balance_rows(ctx).await
        } else {
            create_balance_button(ctx).await
        };
        return source.respond(&message, balance_button, true).await;
    }

    let purchase_session = get_data_many(
        ctx,
        user_id,
        &[
            "selected_plan_id",
            "custom_days",
            "custom_ip_limit",
            "custom_price",
        ],
    )
    .await;
    let order = VpnPurchase {
        user_id,
        amount,
        gig,
        panel_code,
        selected_plan_id: purchase_session
            .get("selected_plan_id")
            .cloned()
            .unwrap_or(Value::Null),
        username: value_str(&username),
        discount_code: discount_code.map(str::to_string),
        custom_days: purchase_session
            .get("custom_days")
            .cloned()
            .unwrap_or(Value::Null),
        custom_ip_limit: purchase_session
            .get("custom_ip_limit")
            .cloned()
            .unwrap_or(Value::Null),
        custom_price: purchase_session
            .get("custom_price")
            .cloned()
            .unwrap_or(Value::Null),
    };
    // Leave the confirm step so a double tap cannot buy twice; a failed purchase can be retried.
    let confirm_step = get_step(ctx, user_id)
        .await
        .filter(|step| matches!(step.as_str(), "crconf" | "Takhfif_confirm_purchase"));
    let Some(confirm_step) = confirm_step else {
        if let Source::Callback(event) = source {
            notify_session_expired(event).await?;
        }
        return Ok(());
    };
    set_step(ctx, user_id, "home").await;
    let result = create_vpn_purchase_for_user(ctx, order).await;
    let retryable = match &result {
        Ok((bought, _)) => !bought,
        // The charge is kept, so confirming again would charge twice.
        Err(err) => !err.is::<UnconfirmedService>(),
    };
    if retryable && get_step(ctx, user_id).await.as_deref() == Some("home") {
        set_step(ctx, user_id, &confirm_step).await;
    }
    let (_, reason) = result?;
    if reason == "username_conflict" {
        let username = value_str(&username);
        match source {
            Source::Callback(event) => handle_buy_username_conflict(event, &username).await?,
            _ => {
                let text = tr("shop.username_taken", &[("username", &username)]);
                source
                    .respond(&text, bhome_buttons(ctx, user_id).await?, true)
                    .await?;
            }
        }
    }
    Ok(())
}

pub fn value_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|v| v as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

pub fn value_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

pub fn value_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}
