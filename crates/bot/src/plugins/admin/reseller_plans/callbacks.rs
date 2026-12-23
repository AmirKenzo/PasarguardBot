use pgb_core::i18n::tr;
use pgb_domain::db::{ColKind, Model, SqlValue};
use pgb_domain::format::conversions::{as_int, gigabytes_to_bytes};
use pgb_domain::models::ResellerPlan;
use pgb_domain::repo::{panels as panels_repo, reseller_accounts, reseller_plans, user as user_repo};
use pgb_services::Ctx;
use pgb_services::panels::Panel;
use pgb_services::panels::admins::find_admin_by_username;
use pgb_services::panels::roles::{PanelRole, fetch_panel_roles};
use pgb_services::reseller::import_existing::{format_panel_admin_preview, import_existing_reseller_admin};
use pgb_services::reseller::plan_rules::rule_for;
use pgb_services::reseller::plan_validation::{CREATABLE_MODES, Need, normalize_plan, validate_plan};
use serde_json::{Map, Value};

use super::service::{
    edit_button_label, format_reseller_import_plan_button, format_reseller_plan_detail,
    format_reseller_plan_list_label, plan_field_value, plan_manage_buttons, reseller_plan_display_buttons,
    reseller_plan_display_config_text, reseller_plan_main_menu_buttons,
};
use super::states::{
    EDIT_FIELD_KEY, EDIT_PLAN_KEY, FIELD_KEY, MODE_KEY, PANEL_KEY, ROLE_ID_KEY, ROLE_NAME_KEY,
    STEP_ADD_FIELD, STEP_EDIT_BTN_ICON, STEP_EDIT_BTN_TEXT, STEP_EDIT_FIELD, STEP_IMPORT_TELEGRAM_ID,
    STEP_IMPORT_USERNAME, VALUE_KEY_PREFIX, pricing_mode_labels,
};
use crate::framework::{
    CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, SendBuilder,
};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::middlewares::decorators::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::reseller::helpers::format_plan_button_text;
use crate::shared::reseller_plan_guides::{
    admin_mode_name, admin_type_guide, create_fields, editable_fields, field_label, field_prompt,
    format_field_value, load_guide_context, plan_values_summary,
};
use crate::state;

pub const ALL_VALUE_FIELDS: [&str; 8] = [
    "price",
    "unit_price",
    "data_limit",
    "max_users",
    "duration",
    "addon_day_price",
    "addon_gb_price",
    "addon_user_price",
];

const ROLE_PAGE_SIZE: usize = 15;

fn value_key(name: &str) -> String {
    format!("{VALUE_KEY_PREFIX}{name}")
}

fn value_keys() -> Vec<String> {
    ALL_VALUE_FIELDS.iter().map(|name| value_key(name)).collect()
}

pub fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

pub fn py_str(value: &Value) -> String {
    value_text(value).unwrap_or_else(|| "None".to_string())
}

pub async fn data_text(ctx: &Ctx, user_id: i64, key: &str) -> Option<String> {
    value_text(&state::get_data(ctx, user_id, key).await)
}

pub async fn data_truthy(ctx: &Ctx, user_id: i64, key: &str) -> Option<String> {
    data_text(ctx, user_id, key).await.filter(|text| !text.is_empty())
}

pub async fn data_int(ctx: &Ctx, user_id: i64, key: &str) -> Option<i64> {
    as_int(data_text(ctx, user_id, key).await.as_deref())
}

pub async fn clear_plan_wizard(ctx: &Ctx, user_id: i64) {
    let values = value_keys();
    let mut keys = vec![ROLE_ID_KEY, ROLE_NAME_KEY, MODE_KEY, FIELD_KEY];
    keys.extend(values.iter().map(String::as_str));
    state::delete_data_many(ctx, user_id, &keys).await;
}

pub fn mode_picker_buttons() -> InlineRows {
    let mut rows: InlineRows = pricing_mode_labels()
        .into_iter()
        .map(|(key, label)| vec![InlineButton::inline(label, format!("ResellerPlanMode_{key}"))])
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        "ResellerPlanAddPanel",
    )]);
    rows
}

fn parse_float(raw: &str) -> anyhow::Result<f64> {
    pgb_services::pyval::py_float_str(raw)
        .ok_or_else(|| anyhow::anyhow!("could not convert string to float: {raw:?}"))
}

pub async fn wizard_values(ctx: &Ctx, user_id: i64) -> anyhow::Result<Map<String, Value>> {
    let mut values = Map::new();
    values.insert(
        "pricing_mode".into(),
        state::get_data(ctx, user_id, MODE_KEY).await,
    );
    for name in ALL_VALUE_FIELDS {
        let Some(raw) = data_text(ctx, user_id, &value_key(name)).await else {
            continue;
        };
        let number = parse_float(&raw)?;
        let value = match name {
            "data_limit" if number > 0.0 => Value::from(gigabytes_to_bytes(number)),
            "data_limit" => Value::from(0),
            "max_users" | "duration" => Value::from(number.trunc() as i64),
            _ => Value::from(number),
        };
        values.insert(name.into(), value);
    }
    Ok(values)
}

pub fn wizard_cancel_row() -> Vec<InlineButton> {
    vec![InlineButton::inline(
        tr("common.cancel", &[]),
        "ResellerPlanCancel",
    )]
}

pub async fn ask_create_field(
    ctx: &Ctx,
    user_id: i64,
    mode: &str,
    field: &str,
    event: Option<&CallbackEvent>,
    intro: Option<&str>,
) -> HandlerResult {
    state::set_data(ctx, user_id, FIELD_KEY, field).await;
    state::set_step(ctx, user_id, STEP_ADD_FIELD).await;
    let fields = create_fields(mode);
    let index = fields
        .iter()
        .position(|name| *name == field)
        .ok_or_else(|| anyhow::anyhow!("{field:?} is not in list"))?;
    let mut text = tr(
        "admin_reseller_plans.wizard_step",
        &[
            ("step", &(index + 1)),
            ("count", &fields.len()),
            ("prompt", &field_prompt(field, mode)),
        ],
    );
    if let Some(intro) = intro.filter(|intro| !intro.is_empty()) {
        text = format!("{intro}\n\n━━━━━━━━━━━━\n{text}");
    }
    let role_id = py_str(&state::get_data(ctx, user_id, ROLE_ID_KEY).await);
    let buttons = vec![
        vec![InlineButton::inline(
            tr("admin_reseller_plans.change_mode_button", &[]),
            format!("ResellerPlanRole_{role_id}"),
        )],
        wizard_cancel_row(),
    ];
    match event {
        Some(event) => event.edit(text).buttons(buttons).await?,
        None => {
            SendBuilder::new(ctx.tg.clone(), user_id, text)
                .buttons(buttons)
                .await?;
        }
    }
    Ok(())
}

fn number_of(values: &Map<String, Value>, key: &str) -> f64 {
    match values.get(key) {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        _ => 0.0,
    }
}

fn complete_values(values: &Map<String, Value>) -> Map<String, Value> {
    let mut base: Map<String, Value> = ALL_VALUE_FIELDS
        .iter()
        .map(|name| (name.to_string(), Value::from(0)))
        .collect();
    for (key, value) in values {
        base.insert(key.clone(), value.clone());
    }
    let mut out = normalize_plan(&base);
    if (number_of(&out, "max_users").trunc() as i64) <= 0 {
        out.insert("addon_user_price".into(), Value::from(0));
    }
    out
}

pub async fn send_create_review(ctx: &Ctx, user_id: i64) -> HandlerResult {
    let values = complete_values(&wizard_values(ctx, user_id).await?);
    let mode = py_str(values.get("pricing_mode").unwrap_or(&Value::Null));
    state::set_step(ctx, user_id, "panel").await;
    let summary = plan_values_summary(&values);
    let retry = vec![InlineButton::inline(
        tr("admin_reseller_plans.enter_again_button", &[]),
        format!("ResellerPlanMode_{mode}"),
    )];
    if let Some(error) = validate_plan(&values, None) {
        SendBuilder::new(
            ctx.tg.clone(),
            user_id,
            tr(
                "admin_reseller_plans.plan_invalid",
                &[("summary", &summary), ("error", &error)],
            ),
        )
        .buttons(vec![retry, wizard_cancel_row()])
        .await?;
        return Ok(());
    }
    SendBuilder::new(
        ctx.tg.clone(),
        user_id,
        tr("admin_reseller_plans.plan_review", &[("summary", &summary)]),
    )
    .buttons(vec![
        vec![InlineButton::inline(
            tr("admin_reseller_plans.create_plan_button", &[]),
            "ResellerPlanCreateConfirm",
        )],
        retry,
        wizard_cancel_row(),
    ])
    .await?;
    Ok(())
}

pub fn plan_model_values(plan: &ResellerPlan) -> Map<String, Value> {
    let mut values = Map::new();
    values.insert("pricing_mode".into(), Value::from(plan.pricing_mode.clone()));
    for name in ALL_VALUE_FIELDS.iter().chain(["min_volume", "max_volume"].iter()) {
        let value = match *name {
            "data_limit" => Value::from(plan.data_limit),
            "max_users" => Value::from(plan.max_users),
            "duration" => Value::from(plan.duration),
            other => Value::from(plan_field_value(plan, other)),
        };
        values.insert(name.to_string(), value);
    }
    values
}

fn without_other_errors(values: &Map<String, Value>, field: &str) -> Map<String, Value> {
    let mode = values.get("pricing_mode").and_then(Value::as_str).unwrap_or("");
    let spec = rule_for(Some(mode));
    let mut out = values.clone();
    for name in ALL_VALUE_FIELDS {
        if name != field && number_of(&out, name) < 0.0 {
            out.insert(name.into(), Value::from(0));
        }
    }
    let mut required = vec![spec.price_field];
    if spec.volume == Need::Required {
        required.push("data_limit");
    }
    if spec.duration == Need::Required {
        required.push("duration");
    }
    for name in required {
        if name != field && number_of(&out, name) <= 0.0 {
            out.insert(name.into(), Value::from(1));
        }
    }
    if field != "min_volume"
        && field != "max_volume"
        && number_of(&out, "max_volume") < number_of(&out, "min_volume")
    {
        out.insert("max_volume".into(), Value::from(0));
    }
    out
}

pub fn edit_error(plan: &ResellerPlan, field: &str, value: Value) -> Option<String> {
    let mut values = plan_model_values(plan);
    values.insert(field.into(), value);
    let values = without_other_errors(&values, field);
    validate_plan(&values, Some(&plan.pricing_mode))
}

fn role_rows(panel_code: i64, roles: &[PanelRole], page: usize, has_next: bool) -> InlineRows {
    let start = page * ROLE_PAGE_SIZE;
    let end = (start + ROLE_PAGE_SIZE).min(roles.len());
    let mut rows: InlineRows = roles
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .map(|role| {
            vec![InlineButton::inline(
                role.name.clone(),
                format!("ResellerPlanRole_{}", role.id),
            )]
        })
        .collect();
    let mut nav = Vec::new();
    if page > 0 {
        nav.push(InlineButton::inline(
            tr("admin_reseller_plans.prev_page_button", &[]),
            format!("ResellerPlanRoles_{panel_code}:{}", page - 1),
        ));
    }
    if has_next {
        nav.push(InlineButton::inline(
            tr("admin_reseller_plans.next_page_button", &[]),
            format!("ResellerPlanRoles_{panel_code}:{}", page + 1),
        ));
    }
    if !nav.is_empty() {
        rows.push(nav);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        "ResellerPlanAddPanel",
    )]);
    rows
}

fn selectable_roles(roles: Vec<PanelRole>) -> Vec<PanelRole> {
    let filtered: Vec<PanelRole> = roles.iter().filter(|r| !r.is_owner).cloned().collect();
    if filtered.is_empty() { roles } else { filtered }
}

fn split_int(data: &str) -> anyhow::Result<i64> {
    let raw = data
        .split('_')
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("list index out of range"))?;
    pgb_telegram::format::pystr::py_int_str(raw)
        .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {raw:?}"))
}

async fn edit_detail(event: &CallbackEvent, plan: &ResellerPlan, prefix: &str) -> HandlerResult {
    let detail = format_reseller_plan_detail(event.ctx(), plan).await?;
    event
        .edit(format!("{prefix}{detail}"))
        .buttons(plan_manage_buttons(plan))
        .await?;
    Ok(())
}

async fn edit_display_config(event: &CallbackEvent, plan: &ResellerPlan) -> HandlerResult {
    event
        .edit(reseller_plan_display_config_text(plan))
        .buttons(reseller_plan_display_buttons(plan.id, plan.panel_code))
        .await?;
    Ok(())
}

async fn import_plan_picker(ctx: &Ctx, panel_code: i64) -> anyhow::Result<(String, InlineRows)> {
    let panel = panels_repo::get_panel_by_code(&ctx.app.db, panel_code).await?;
    let panel_name = panel.map_or_else(|| panel_code.to_string(), |panel| panel.name);
    let plans = reseller_plans::get_all_plans(&ctx.app.db, Some(panel_code), false).await;
    if plans.is_empty() {
        return Ok((tr("admin_reseller_plans.no_plans_for_panel", &[]), Vec::new()));
    }
    let mut rows: InlineRows = plans
        .iter()
        .map(|plan| {
            vec![InlineButton::inline(
                format_reseller_import_plan_button(plan),
                format!("ResellerImportPlan_{}", plan.id),
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("ResellerImportPanel_{panel_code}"),
    )]);
    Ok((
        tr(
            "admin_reseller_plans.import_choose_plan",
            &[("name", &panel_name)],
        ),
        rows,
    ))
}

pub async fn process_reseller_import_username(
    event: &MessageEvent,
    user_id: i64,
    username: &str,
) -> HandlerResult {
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let Some(panel_code) = data_int(ctx, user_id, "reseller_import_panel_code").await else {
        event
            .respond(tr("admin_reseller_plans.panel_not_selected", &[]))
            .await?;
        return Ok(());
    };
    let username = username.trim();
    if username.is_empty() {
        event
            .respond(tr("admin_reseller_plans.username_invalid", &[]))
            .await?;
        return Ok(());
    }
    let Some(panel) = panels_repo::get_panel_by_code(db, panel_code).await? else {
        event
            .respond(tr("admin_reseller_plans.panel_not_found", &[]))
            .await?;
        return Ok(());
    };
    if reseller_accounts::get_by_panel_username(db, panel_code, username)
        .await
        .is_some()
    {
        event
            .respond(tr("admin_reseller_plans.admin_already_added", &[]))
            .await?;
        return Ok(());
    }
    let mut client = Panel::new(panel.clone());
    let admin = match find_admin_by_username(ctx, &mut client, username).await {
        Ok(admin) => admin,
        Err(_) => {
            event
                .respond(tr("admin_reseller_plans.admin_fetch_failed", &[]))
                .await?;
            return Ok(());
        }
    };
    let Some(admin) = admin else {
        event
            .respond(tr("admin_reseller_plans.admin_not_found", &[]))
            .await?;
        return Ok(());
    };
    state::set_data(ctx, user_id, "reseller_import_username", username).await;
    state::set_step(ctx, user_id, STEP_IMPORT_TELEGRAM_ID).await;
    event
        .respond(format_panel_admin_preview(&admin, &panel.name))
        .await?;
    Ok(())
}

pub async fn process_reseller_import_telegram_id(
    event: &MessageEvent,
    user_id: i64,
    raw_id: &str,
) -> HandlerResult {
    let ctx = event.ctx();
    let panel_code = data_int(ctx, user_id, "reseller_import_panel_code").await;
    let Some(panel_code) = panel_code else {
        event
            .respond(tr("admin_reseller_plans.panel_not_selected", &[]))
            .await?;
        return Ok(());
    };
    let Some(telegram_id) = as_int(Some(raw_id.replace(',', "").trim())) else {
        event
            .respond(tr("admin_reseller_plans.telegram_id_invalid", &[]))
            .await?;
        return Ok(());
    };
    if user_repo::read_user(&ctx.app.db, telegram_id).await?.is_none() {
        event
            .respond(tr(
                "admin_reseller_plans.user_not_started",
                &[("user_id", &telegram_id)],
            ))
            .await?;
        return Ok(());
    }
    state::set_data(
        ctx,
        user_id,
        "reseller_import_telegram_id",
        telegram_id.to_string(),
    )
    .await;
    let (text, buttons) = import_plan_picker(ctx, panel_code).await?;
    event.respond(text).buttons(buttons).await?;
    Ok(())
}

fn sql_value(key: &str, value: &Value) -> SqlValue {
    let number = match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::Bool(flag) => f64::from(u8::from(*flag)),
        Value::String(text) => return SqlValue::from(text.clone()),
        _ => 0.0,
    };
    match ResellerPlan::column_kind(key) {
        Some(ColKind::Int) => SqlValue::from(number.trunc() as i64),
        _ => SqlValue::from(number),
    }
}

async fn finalize_new_plan(event: &CallbackEvent, user_id: i64) -> HandlerResult {
    let ctx = event.ctx();
    let panel_code = data_int(ctx, user_id, PANEL_KEY).await;
    let role_id = data_int(ctx, user_id, ROLE_ID_KEY).await;
    let role_name = data_truthy(ctx, user_id, ROLE_NAME_KEY).await;
    let raw_values = wizard_values(ctx, user_id).await?;
    let mode = raw_values
        .get("pricing_mode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let (Some(panel_code), Some(role_id)) = (panel_code, role_id) else {
        event
            .answer_alert(tr("admin_reseller_plans.wizard_expired", &[]))
            .await?;
        return Ok(());
    };
    if !CREATABLE_MODES.contains(&mode.as_str()) {
        event
            .answer_alert(tr("admin_reseller_plans.wizard_expired", &[]))
            .await?;
        return Ok(());
    }
    if let Some(missing) = create_fields(&mode)
        .into_iter()
        .find(|name| !raw_values.contains_key(*name) && *name != "addon_user_price")
    {
        event
            .answer_alert(tr(
                "admin_reseller_plans.field_missing",
                &[("field", &field_label(missing, &mode))],
            ))
            .await?;
        return Ok(());
    }
    let values = complete_values(&raw_values);
    if let Some(error) = validate_plan(&values, None) {
        event.answer_alert(error).await?;
        return Ok(());
    }

    let role_name = role_name.unwrap_or_else(|| role_id.to_string());
    let mut columns: Vec<(&str, SqlValue)> = vec![
        ("panel_code", panel_code.into()),
        ("min_volume", 0.0.into()),
        ("max_volume", 0.0.into()),
        ("volume_step", 1.0.into()),
        ("role_id", role_id.into()),
        ("role_name", role_name.into()),
        ("enable", true.into()),
    ];
    for (key, value) in &values {
        columns.push((key.as_str(), sql_value(key, value)));
    }
    let plan = reseller_plans::add_plan(&ctx.app.db, columns).await?;
    clear_plan_wizard(ctx, user_id).await;
    state::set_step(ctx, user_id, "panel").await;
    let Some(plan) = plan else {
        event
            .edit(tr("admin_reseller_plans.create_failed", &[]))
            .buttons(vec![vec![InlineButton::inline(
                tr("admin_reseller_plans.back_to_menu_button", &[]),
                "ResellerPlanMainMenu",
            )]])
            .await?;
        return Ok(());
    };
    edit_detail(
        event,
        &plan,
        &tr("admin_reseller_plans.plan_created", &[("id", &plan.id)]),
    )
    .await
}

async fn show_role_page(event: &CallbackEvent, panel_code: i64, page: Option<i64>) -> HandlerResult {
    let ctx = event.ctx();
    let Some(panel) = panels_repo::get_panel_by_code(&ctx.app.db, panel_code).await? else {
        event
            .answer_alert(tr("admin_reseller_plans.panel_not_found", &[]))
            .await?;
        return Ok(());
    };
    let (roles, roles_error) = fetch_panel_roles(ctx, &panel).await?;
    if roles.is_empty() {
        event.answer_alert(roles_error.unwrap_or_default()).await?;
        return Ok(());
    }
    let filtered = selectable_roles(roles);
    let (page, has_next) = match page {
        None => {
            state::set_data(ctx, event.sender_id(), PANEL_KEY, panel_code.to_string()).await;
            (0, ROLE_PAGE_SIZE < filtered.len())
        }
        Some(page) => {
            let total_pages = ((filtered.len() as i64 - 1) / ROLE_PAGE_SIZE as i64 + 1).max(1);
            let page = page.min(total_pages - 1).max(0);
            (page as usize, page < total_pages - 1)
        }
    };
    event
        .edit(tr("admin_reseller_plans.choose_role", &[]))
        .buttons(role_rows(panel_code, &filtered, page, has_next))
        .await?;
    Ok(())
}

async fn panel_list(event: &CallbackEvent, prefix: &str) -> anyhow::Result<Option<InlineRows>> {
    let panels = panels_repo::get_reseller_panels(&event.ctx().app.db).await?;
    if panels.is_empty() {
        return Ok(None);
    }
    let mut rows: InlineRows = panels
        .iter()
        .map(|panel| {
            vec![InlineButton::inline(
                panel.name.clone(),
                format!("{prefix}{}", panel.code),
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        "ResellerPlanMainMenu",
    )]);
    Ok(Some(rows))
}

async fn reseller_plan_callbacks(event: CallbackEvent) -> HandlerResult {
    if !event.is_private() || !event.bot().is_admin(event.sender_id()) {
        return Ok(());
    }
    let ctx = event.ctx();
    let db = &ctx.app.db;
    let data = event.data_str();
    let data = data.as_str();
    let user_id = event.sender_id();

    if data == "ResellerPlanMainMenu" {
        event
            .edit(tr("admin_reseller_plans.menu", &[]))
            .buttons(reseller_plan_main_menu_buttons())
            .await?;
        return Ok(());
    }

    if data == "ResellerPlanCancel" {
        clear_plan_wizard(ctx, user_id).await;
        state::clear_user(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        event.delete().await?;
        return Ok(());
    }

    if data == "ResellerImportPanel" {
        let Some(rows) = panel_list(&event, "ResellerImportPanel_").await? else {
            event
                .answer_alert(tr("admin_reseller_plans.no_panel", &[]))
                .await?;
            return Ok(());
        };
        event
            .edit(tr("admin_reseller_plans.import_choose_panel", &[]))
            .buttons(rows)
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerImportPanel_") {
        let panel_code = split_int(data)?;
        let Some(panel) = panels_repo::get_panel_by_code(db, panel_code).await? else {
            event
                .answer_alert(tr("admin_reseller_plans.panel_not_found", &[]))
                .await?;
            return Ok(());
        };
        state::set_data(ctx, user_id, "reseller_import_panel_code", panel_code.to_string()).await;
        state::set_step(ctx, user_id, STEP_IMPORT_USERNAME).await;
        event
            .edit(tr(
                "admin_reseller_plans.import_username_prompt",
                &[("name", &panel.name)],
            ))
            .buttons(vec![vec![InlineButton::inline(
                tr("common.back", &[]),
                "ResellerImportPanel",
            )]])
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerImportPlan_") {
        let plan_id = split_int(data)?;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.plan_not_found", &[]))
                .await?;
            return Ok(());
        };
        let panel_code = data_int(ctx, user_id, "reseller_import_panel_code").await;
        let username = data_truthy(ctx, user_id, "reseller_import_username").await;
        let telegram_id = data_int(ctx, user_id, "reseller_import_telegram_id").await;
        let (Some(panel_code), Some(username), Some(telegram_id)) = (panel_code, username, telegram_id)
        else {
            event
                .answer_alert(tr("admin_reseller_plans.import_incomplete_restart", &[]))
                .await?;
            return Ok(());
        };
        if plan.panel_code != panel_code {
            event
                .answer_alert(tr("admin_reseller_plans.plan_of_other_panel", &[]))
                .await?;
            return Ok(());
        }
        state::set_data(ctx, user_id, "reseller_import_plan_id", plan_id.to_string()).await;
        let mode = admin_mode_name(Some(&plan.pricing_mode));
        event
            .edit(tr(
                "admin_reseller_plans.import_confirm",
                &[
                    ("username", &username),
                    ("user_id", &telegram_id),
                    ("id", &plan.id),
                    ("mode", &mode),
                ],
            ))
            .buttons(vec![
                vec![InlineButton::inline(
                    tr("admin_reseller_plans.import_confirm_button", &[]),
                    "ResellerImportConfirm",
                )],
                vec![InlineButton::inline(
                    tr("admin_reseller_plans.back_to_plan_list_button", &[]),
                    format!("ResellerImportBackPlans_{panel_code}"),
                )],
            ])
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerImportBackPlans_") {
        let (text, buttons) = import_plan_picker(ctx, split_int(data)?).await?;
        event.edit(text).buttons(buttons).await?;
        return Ok(());
    }

    if data == "ResellerImportConfirm" {
        let panel_code = data_int(ctx, user_id, "reseller_import_panel_code").await;
        let username = data_truthy(ctx, user_id, "reseller_import_username").await;
        let telegram_id = data_int(ctx, user_id, "reseller_import_telegram_id").await;
        let plan_id = data_int(ctx, user_id, "reseller_import_plan_id").await;
        let (Some(panel_code), Some(username), Some(telegram_id), Some(plan_id)) =
            (panel_code, username, telegram_id, plan_id)
        else {
            event
                .answer_alert(tr("admin_reseller_plans.import_incomplete", &[]))
                .await?;
            return Ok(());
        };
        let outcome =
            import_existing_reseller_admin(ctx, panel_code, &username, telegram_id, plan_id, Some(user_id))
                .await?;
        if outcome.ok {
            state::clear_user(ctx, user_id).await;
            state::set_step(ctx, user_id, "panel").await;
        }
        event
            .edit(outcome.message)
            .buttons(vec![vec![InlineButton::inline(
                tr("admin_reseller_plans.back_to_menu_button", &[]),
                "ResellerPlanMainMenu",
            )]])
            .await?;
        return Ok(());
    }

    if data == "ResellerPlanAddPanel" {
        clear_plan_wizard(ctx, user_id).await;
        state::set_step(ctx, user_id, "panel").await;
        let Some(rows) = panel_list(&event, "ResellerPlanAdd_").await? else {
            event
                .answer_alert(tr("admin_reseller_plans.no_panel", &[]))
                .await?;
            return Ok(());
        };
        event
            .edit(tr("admin_reseller_plans.choose_panel", &[]))
            .buttons(rows)
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerPlanAdd_") {
        let panel_code = split_int(data)?;
        return show_role_page(&event, panel_code, None).await;
    }

    if let Some(payload) = data.strip_prefix("ResellerPlanRoles_") {
        let Some((raw_code, raw_page)) = payload.split_once(':') else {
            event
                .answer_alert(tr("admin_reseller_plans.invalid_data", &[]))
                .await?;
            return Ok(());
        };
        let (Some(panel_code), Some(page)) = (as_int(Some(raw_code)), as_int(Some(raw_page))) else {
            event
                .answer_alert(tr("admin_reseller_plans.invalid_data", &[]))
                .await?;
            return Ok(());
        };
        return show_role_page(&event, panel_code, Some(page)).await;
    }

    if let Some(raw_role) = data.strip_prefix("ResellerPlanRole_") {
        let Some(role_id) = as_int(Some(raw_role)) else {
            event
                .answer_alert(tr("admin_reseller_plans.invalid_data", &[]))
                .await?;
            return Ok(());
        };
        let Some(panel_code) = data_int(ctx, user_id, PANEL_KEY).await else {
            event
                .answer_alert(tr("admin_reseller_plans.panel_not_selected", &[]))
                .await?;
            return Ok(());
        };
        let mut role_name = data_truthy(ctx, user_id, ROLE_NAME_KEY).await;
        let stored_role = py_str(&state::get_data(ctx, user_id, ROLE_ID_KEY).await);
        if role_name.is_none() || stored_role != role_id.to_string() {
            let mut name = role_id.to_string();
            if let Some(panel) = panels_repo::get_panel_by_code(db, panel_code).await? {
                let (roles, _) = fetch_panel_roles(ctx, &panel).await?;
                if let Some(role) = roles.iter().find(|role| role.id == role_id) {
                    name = role.name.clone();
                }
            }
            role_name = Some(name);
        }
        state::set_data(ctx, user_id, ROLE_ID_KEY, role_id.to_string()).await;
        state::set_data(ctx, user_id, ROLE_NAME_KEY, role_name.unwrap_or_default()).await;
        state::set_step(ctx, user_id, "panel").await;
        event
            .edit(tr("admin_reseller_plans.choose_mode", &[]))
            .buttons(mode_picker_buttons())
            .await?;
        return Ok(());
    }

    if let Some(mode) = data.strip_prefix("ResellerPlanMode_") {
        if !CREATABLE_MODES.contains(&mode) {
            event
                .answer_alert(tr("admin_reseller_plans.mode_not_creatable", &[]))
                .await?;
            return Ok(());
        }
        if data_truthy(ctx, user_id, PANEL_KEY).await.is_none()
            || data_truthy(ctx, user_id, ROLE_ID_KEY).await.is_none()
        {
            event
                .answer_alert(tr("admin_reseller_plans.wizard_expired", &[]))
                .await?;
            return Ok(());
        }
        let values = value_keys();
        let mut keys = vec![FIELD_KEY];
        keys.extend(values.iter().map(String::as_str));
        state::delete_data_many(ctx, user_id, &keys).await;
        state::set_data(ctx, user_id, MODE_KEY, mode).await;
        let guide = admin_type_guide(mode, &load_guide_context(db).await);
        let fields = create_fields(mode);
        let first = fields
            .first()
            .ok_or_else(|| anyhow::anyhow!("no create fields for {mode}"))?;
        return ask_create_field(ctx, user_id, mode, first, Some(&event), Some(&guide)).await;
    }

    if data == "ResellerPlanCreateConfirm" {
        return finalize_new_plan(&event, user_id).await;
    }

    if data == "ResellerPlanManagePanel" {
        let panels = panels_repo::get_reseller_panels(db).await?;
        let mut rows: InlineRows = panels
            .iter()
            .map(|panel| {
                vec![InlineButton::inline(
                    panel.name.clone(),
                    format!("ResellerPlanManage_{}", panel.code),
                )]
            })
            .collect();
        rows.push(vec![InlineButton::inline(
            tr("common.back", &[]),
            "ResellerPlanMainMenu",
        )]);
        event
            .edit(tr("admin_reseller_plans.panels_title", &[]))
            .buttons(rows)
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerPlanManage_") {
        let panel_code = split_int(data)?;
        let panel = panels_repo::get_panel_by_code(db, panel_code).await?;
        let plans = reseller_plans::get_all_plans(db, Some(panel_code), false).await;
        if plans.is_empty() {
            event
                .answer_alert(tr("admin_reseller_plans.no_plans", &[]))
                .await?;
            return Ok(());
        }
        let panel_name = panel.map_or_else(|| panel_code.to_string(), |panel| panel.name);
        let mut rows: InlineRows = plans
            .iter()
            .map(|plan| {
                vec![InlineButton::inline(
                    format_reseller_plan_list_label(plan),
                    format!("ResellerPlanView_{}", plan.id),
                )]
            })
            .collect();
        rows.push(vec![InlineButton::inline(
            tr("common.back", &[]),
            "ResellerPlanManagePanel",
        )]);
        event
            .edit(tr("admin_reseller_plans.choose_plan", &[("name", &panel_name)]))
            .buttons(rows)
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerPlanView_") {
        let plan_id = split_int(data)?;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        state::set_step(ctx, user_id, "panel").await;
        return edit_detail(&event, &plan, "").await;
    }

    if data.starts_with("ResellerPlanToggle_") {
        let plan_id = split_int(data)?;
        if let Some(plan) = reseller_plans::get_plan(db, plan_id).await {
            reseller_plans::update_plan(db, plan_id, vec![("enable", (!plan.enable).into())]).await;
            if let Some(plan) = reseller_plans::get_plan(db, plan_id).await {
                edit_detail(&event, &plan, "").await?;
            }
        }
        return Ok(());
    }

    if data.starts_with("ResellerPlanDelete_") {
        let plan_id = split_int(data)?;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        let (ok, message) = reseller_plans::delete_plan(db, plan_id).await;
        event.answer_alert(message).await?;
        if !ok {
            return Ok(());
        }
        event
            .edit(tr("admin_reseller_plans.plan_deleted", &[]))
            .buttons(vec![vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("ResellerPlanManage_{}", plan.panel_code),
            )]])
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerPlanEditPrice_") || data.starts_with("ResellerPlanEditField_") {
        let payload = data.split_once('_').map_or("", |(_, rest)| rest);
        let (raw_id, field) = payload.split_once(':').unwrap_or((payload, ""));
        let plan = match as_int(Some(raw_id)) {
            Some(plan_id) => reseller_plans::get_plan(db, plan_id).await,
            None => None,
        };
        let Some(plan) = plan else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        let field = if field.is_empty() {
            rule_for(Some(&plan.pricing_mode)).price_field
        } else {
            field
        };
        if !editable_fields(&plan.pricing_mode, Some(&plan)).contains(&field) {
            event
                .answer_alert(tr("admin_reseller_plans.field_not_editable", &[]))
                .await?;
            return Ok(());
        }
        state::set_data(ctx, user_id, EDIT_PLAN_KEY, plan.id.to_string()).await;
        state::set_data(ctx, user_id, EDIT_FIELD_KEY, field).await;
        state::set_step(ctx, user_id, STEP_EDIT_FIELD).await;
        event
            .edit(tr(
                "admin_reseller_plans.edit_field_prompt",
                &[
                    ("label", &edit_button_label(field, &plan.pricing_mode)),
                    ("id", &plan.id),
                    (
                        "value",
                        &format_field_value(field, Some(plan_field_value(&plan, field))),
                    ),
                    ("prompt", &field_prompt(field, &plan.pricing_mode)),
                ],
            ))
            .buttons(vec![vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("ResellerPlanView_{}", plan.id),
            )]])
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerPlanDisplay_") {
        let plan_id = split_int(data)?;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        return edit_display_config(&event, &plan).await;
    }

    if data.starts_with("ResellerPlanBtnText_") {
        let plan_id = split_int(data)?;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        let preview = format_plan_button_text(&plan);
        state::set_data(ctx, user_id, EDIT_PLAN_KEY, plan_id.to_string()).await;
        state::set_step(ctx, user_id, STEP_EDIT_BTN_TEXT).await;
        event
            .edit(tr(
                "admin_reseller_plans.button_text_prompt",
                &[("id", &plan_id), ("preview", &preview)],
            ))
            .buttons(vec![vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("ResellerPlanDisplay_{plan_id}"),
            )]])
            .await?;
        return Ok(());
    }

    if let Some(payload) = data.strip_prefix("ResellerPlanBtnColor_") {
        let (raw_id, style) = payload
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("not enough values to unpack (expected 2, got 1)"))?;
        let plan_id = pgb_telegram::format::pystr::py_int_str(raw_id)
            .ok_or_else(|| anyhow::anyhow!("invalid literal for int() with base 10: {raw_id:?}"))?;
        let style = if style == "none" { "" } else { style };
        reseller_plans::update_plan(db, plan_id, vec![("button_style", style.into())]).await;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        event
            .answer_text(tr("admin_reseller_plans.button_color_saved", &[]))
            .await?;
        return edit_display_config(&event, &plan).await;
    }

    if data.starts_with("ResellerPlanBtnIconClear_") {
        let plan_id = split_int(data)?;
        reseller_plans::update_plan(db, plan_id, vec![("button_icon", SqlValue::null_int())]).await;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        event
            .answer_text(tr("admin_reseller_plans.icon_cleared", &[]))
            .await?;
        return edit_display_config(&event, &plan).await;
    }

    if data.starts_with("ResellerPlanBtnIcon_") {
        let plan_id = split_int(data)?;
        if reseller_plans::get_plan(db, plan_id).await.is_none() {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        }
        state::set_data(ctx, user_id, EDIT_PLAN_KEY, plan_id.to_string()).await;
        state::set_step(ctx, user_id, STEP_EDIT_BTN_ICON).await;
        event
            .edit(tr("admin_reseller_plans.icon_prompt", &[("id", &plan_id)]))
            .buttons(vec![vec![InlineButton::inline(
                tr("common.back", &[]),
                format!("ResellerPlanDisplay_{plan_id}"),
            )]])
            .await?;
        return Ok(());
    }

    if data.starts_with("ResellerPlanBtnReset_") {
        let plan_id = split_int(data)?;
        reseller_plans::update_plan(
            db,
            plan_id,
            vec![
                ("display_button_text", SqlValue::null_text()),
                ("button_style", SqlValue::null_text()),
                ("button_icon", SqlValue::null_int()),
            ],
        )
        .await;
        let Some(plan) = reseller_plans::get_plan(db, plan_id).await else {
            event
                .answer_alert(tr("admin_reseller_plans.not_found", &[]))
                .await?;
            return Ok(());
        };
        event
            .answer_text(tr("admin_reseller_plans.display_reset", &[]))
            .await?;
        return edit_display_config(&event, &plan).await;
    }
    Ok(())
}

pub fn register(kenzo: &mut PluginContext<'_>) -> anyhow::Result<()> {
    kenzo.on_callback(
        CallbackFilter::new().pattern(r"^(ResellerPlan|ResellerImport)"),
        bot_is_offline(reseller_plan_callbacks),
    )?;
    Ok(())
}
