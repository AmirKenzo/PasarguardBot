use crate::keyboards::registry::is_menu_button;
use pgb_core::i18n::{is_text, tr};
use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::panels as panels_repo;
use pgb_domain::repo::services::{get_services_reverse, get_user_services_paginated};
use pgb_domain::texts::{default_bot_text, get_bot_text};
use pgb_services::Ctx;
use pgb_services::support::snapshot::{
    ServiceSnapshot, ServiceState, card_state_text, load_service_snapshot, load_service_states,
    load_services_overview, panel_error_text, service_belongs_to, service_warnings, state_label, state_style,
};
use pgb_telegram::UserInfo;

use crate::framework::{
    AnyEvent, CallbackEvent, CallbackFilter, EventCommon, HandlerResult, MessageEvent, MessageFilter,
    stop_propagation,
};
use crate::keyboards::common::{
    build_telegram_button_style, is_keyboard_config_step, is_wizard_step, styled_callback_button,
};
use crate::keyboards::home::{bhome_buttons, home_back_button};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::middlewares::maintenance::bot_is_offline;
use crate::plugins::PluginContext;
use crate::plugins::user::services::helpers::{find_service, parse_code, value_text};
use crate::shared::support_ticket::{
    SupportTicket, TARGET_ALL, TARGET_GENERAL, expiry_text, last_online_text, mint_token,
    send_ticket_to_admins, shorten, size_text,
};
use crate::state::{delete_data_many, get_data, get_step, set_data, set_step};

pub const MODULE_NAME: &str = "user.support";
pub const MODULE_DESCRIPTION: &str = "User support messaging flow";

const IGNORE_COMMANDS: [&str; 13] = [
    "/start",
    "/panel",
    "/support",
    "/help",
    "/buy",
    "/charge",
    "/myconfigs",
    "/mywallet",
    "/games",
    "/dice",
    "/redeem",
    "/listapps",
    "/language",
];
const IGNORE_BUTTON_KEYS: [&str; 10] = [
    "bt.menu_add_balance",
    "bt.menu_admin_panel",
    "bt.menu_advanced_settings",
    "bt.menu_buy_service",
    "bt.menu_get_trial",
    "bt.menu_help",
    "bt.menu_my_services",
    "bt.menu_profile",
    "bt.menu_support",
    "bt.menu_uptime",
];

const MAX_MESSAGE_CHARS: usize = 600;
const SERVICES_PER_PAGE: usize = 6;

const SUPPORT_STEP: &str = "support";
const PICK_STEP: &str = "support_pick";
const STATUS_STEP: &str = "support_status";
const ALL_STEP: &str = "support_all";

const TARGET_KEY: &str = "support_target";
const ORIGIN_KEY: &str = "support_origin";
const ORIGIN_MENU: &str = "menu";
const ORIGIN_PICKER: &str = "picker";
const ORIGIN_SERVICE: &str = "service";

const CB_PICK: &str = "sup:pick:";
const CB_SERVICE: &str = "sup:svc:";
const CB_CONTINUE: &str = "sup:cont:";
const CB_REPORT: &str = "sup:report:";
const CB_ALL: &str = "sup:all";
const CB_GENERAL: &str = "sup:general";
const CB_BACK: &str = "sup:back";

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    plugin.on_message(
        MessageFilter::new().incoming().func(support_menu_filter),
        bot_is_offline(support_menu),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(is_support_message),
        bot_is_offline(support_message),
    )?;
    plugin.on_message(
        MessageFilter::new().incoming().func(is_pending_support_text),
        bot_is_offline(support_screen_text),
    )?;
    plugin.on_callback(
        CallbackFilter::new().func_sync(support_callback_filter),
        bot_is_offline(support_callback),
    )?;
    Ok(())
}

pub fn report_button_data(service_code: i64) -> String {
    format!("{CB_REPORT}{service_code}")
}

async fn support_menu_filter(event: MessageEvent) -> bool {
    if event.is_channel() {
        return false;
    }
    let ctx = event.ctx();
    let step = get_step(ctx, event.sender_id()).await;
    if is_wizard_step(step.as_deref()) || is_keyboard_config_step(step.as_deref()) {
        return false;
    }
    event.text() == "/support" || is_menu_button(&ctx.app.db, "bt.menu_support", event.text()).await
}

pub async fn support_menu<E: EventCommon>(event: E) -> HandlerResult {
    show_entry(&event.to_any()).await?;
    stop_propagation()
}

async fn is_reserved_text(ctx: &Ctx, msg: &str) -> bool {
    if IGNORE_COMMANDS.iter().any(|command| msg.starts_with(command))
        || is_text("common.back_to_panel", msg)
        || msg.starts_with(['/', '🏠', '☎'])
    {
        return true;
    }
    for key in IGNORE_BUTTON_KEYS {
        if is_menu_button(&ctx.app.db, key, msg).await {
            return true;
        }
    }
    false
}

async fn is_support_message(event: MessageEvent) -> bool {
    !event.text().is_empty()
        && get_step(event.ctx(), event.sender_id()).await.as_deref() == Some(SUPPORT_STEP)
        && !is_reserved_text(event.ctx(), event.text()).await
}

async fn is_pending_support_text(event: MessageEvent) -> bool {
    !event.text().is_empty()
        && matches!(
            get_step(event.ctx(), event.sender_id()).await.as_deref(),
            Some(PICK_STEP | STATUS_STEP | ALL_STEP)
        )
        && !is_reserved_text(event.ctx(), event.text()).await
}

async fn support_screen_text(event: MessageEvent) -> HandlerResult {
    let hint = match get_step(event.ctx(), event.sender_id()).await.as_deref() {
        Some(PICK_STEP) => tr("support.hint_pick", &[]),
        Some(ALL_STEP) => tr("support.hint_all", &[]),
        _ => tr("support.hint_status", &[]),
    };
    event.reply(hint).await?;
    stop_propagation()
}

async fn support_message(event: MessageEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let message = event.text();
    if message.chars().count() > MAX_MESSAGE_CHARS {
        event
            .reply(tr("support.text_only", &[("max", &MAX_MESSAGE_CHARS)]))
            .await?;
        return Ok(());
    }

    let stored = value_text(&get_data(ctx, user_id, TARGET_KEY).await);
    let (target, service) = normalized_target(ctx, user_id, stored.as_deref()).await;
    let sender = event.get_sender().await.unwrap_or_else(|err| {
        tracing::warn!("support: could not read the sender {user_id}: {err}");
        None
    });
    let ticket = SupportTicket {
        user_id,
        text: message.to_string(),
        sender_name: display_name(sender.as_ref()),
        sender_username: sender.and_then(|user| user.username),
        created_at: now_secs(),
        token: mint_token(),
        target,
    };
    if send_ticket_to_admins(ctx, &ticket).await == 0 {
        event.reply(tr("support.send_failed", &[])).await?;
        return Ok(());
    }

    let context = target_context_text(&ticket.target, service.as_ref());
    event
        .reply(tr("support.sent", &[("target", &context)]))
        .buttons(bhome_buttons(ctx, user_id).await?)
        .await?;
    delete_data_many(ctx, user_id, &[TARGET_KEY, ORIGIN_KEY]).await;
    set_step(ctx, user_id, "home").await;
    stop_propagation()
}

async fn show_entry(event: &AnyEvent) -> HandlerResult {
    let services = get_services_reverse(&event.ctx().app.db, event.sender_id()).await;
    render_picker(event, 1, services).await
}

async fn show_no_service_prompt(event: &AnyEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let text = format!("{}\n\n{}", support_text(ctx).await, tr("support.no_service", &[]));
    set_data(ctx, user_id, TARGET_KEY, TARGET_GENERAL).await;
    set_step(ctx, user_id, SUPPORT_STEP).await;
    render(event, &text, vec![vec![home_back_button()]]).await
}

async fn render_picker(event: &AnyEvent, page: usize, services: Vec<Service>) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    match services.as_slice() {
        [] => return show_no_service_prompt(event).await,
        [service] => return render_service_status(event, service, 1, Some(ORIGIN_MENU)).await,
        _ => {}
    }
    let panels: Vec<Panels> = panels_repo::get_all_panels(&ctx.app.db).await?;
    let total = services.len();
    let pages = total.div_ceil(SERVICES_PER_PAGE);
    let page = page.clamp(1, pages);
    let start = (page - 1) * SERVICES_PER_PAGE;
    let visible = &services[start..total.min(start + SERVICES_PER_PAGE)];

    let mut rows: InlineRows = load_service_states(visible, &panels)
        .await
        .iter()
        .map(|card| {
            vec![button(
                picker_label(card),
                format!("{CB_SERVICE}{}", card.code),
                state_style(card.state),
            )]
        })
        .collect();
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(button(
            tr("support.prev_page", &[]),
            format!("{CB_PICK}{}", page - 1),
            None,
        ));
    }
    if page < pages {
        navigation.push(button(
            tr("support.next_page", &[]),
            format!("{CB_PICK}{}", page + 1),
            None,
        ));
    }
    if !navigation.is_empty() {
        rows.push(navigation);
    }
    rows.push(vec![
        button(tr("support.all_button", &[]), CB_ALL.into(), None),
        general_button(),
    ]);
    rows.push(vec![home_back_button()]);

    let text = tr(
        "support.picker",
        &[("total", &total), ("page", &page), ("pages", &pages)],
    );
    set_data(ctx, user_id, TARGET_KEY, TARGET_GENERAL).await;
    set_step(ctx, user_id, PICK_STEP).await;
    render(event, &text, rows).await
}

async fn render_service_status(
    event: &AnyEvent,
    service: &Service,
    services_total: i64,
    origin: Option<&str>,
) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let snapshot = load_service_snapshot(ctx, service).await;
    let origin = match origin {
        Some(origin) => {
            set_data(ctx, user_id, ORIGIN_KEY, origin).await;
            origin.to_string()
        }
        None => value_text(&get_data(ctx, user_id, ORIGIN_KEY).await).unwrap_or_else(|| ORIGIN_MENU.into()),
    };
    set_data(ctx, user_id, TARGET_KEY, snapshot.code.to_string()).await;
    set_step(ctx, user_id, STATUS_STEP).await;
    let back_data = if origin == ORIGIN_SERVICE {
        format!("service_info:{}", snapshot.code)
    } else {
        picker_back_data(services_total)
    };
    render(
        event,
        &status_text(&snapshot),
        status_buttons(&snapshot, back_data),
    )
    .await
}

async fn render_all(event: &AnyEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let overview = load_services_overview(ctx, user_id).await;
    if overview.total() == 0 {
        return show_no_service_prompt(event).await;
    }
    set_data(ctx, user_id, TARGET_KEY, TARGET_ALL).await;
    set_step(ctx, user_id, ALL_STEP).await;

    let mut text = tr(
        "support.all_services",
        &[
            ("total", &overview.total()),
            ("active", &overview.count(ServiceState::Active)),
            ("expired", &overview.count(ServiceState::Expired)),
            ("unknown", &overview.count(ServiceState::Unknown)),
        ],
    );
    if overview.expiring_soon() > 0 {
        text += "\n";
        text += &tr(
            "support.all_expiring_soon",
            &[("count", &overview.expiring_soon())],
        );
    }
    text += "\n\n";
    text += &tr("support.all_note", &[]);

    let back_data = picker_back_data(i64::try_from(overview.total()).unwrap_or(i64::MAX));
    let rows = vec![
        vec![button(
            tr("support.continue_button", &[]),
            format!("{CB_CONTINUE}{TARGET_ALL}"),
            Some("primary"),
        )],
        vec![general_button(), back_button(back_data)],
    ];
    render(event, &text, rows).await
}

async fn show_message_prompt(event: &AnyEvent, target: &str) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let (target, service) = normalized_target(ctx, user_id, Some(target)).await;
    let context = target_context_text(&target, service.as_ref());
    let text = format!(
        "{}\n\n{}",
        support_text(ctx).await,
        tr("support.prompt", &[("target", &context)])
    );
    set_data(ctx, user_id, TARGET_KEY, target).await;
    set_step(ctx, user_id, SUPPORT_STEP).await;
    render(event, &text, vec![vec![back_button(CB_BACK.into())]]).await
}

async fn go_back(event: &AnyEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let target = value_text(&get_data(ctx, user_id, TARGET_KEY).await).unwrap_or_default();
    if target == TARGET_ALL {
        return render_all(event).await;
    }
    if let Some(service) = owned_service(ctx, user_id, &target).await {
        let total = count_services(ctx, user_id).await;
        return render_service_status(event, &service, total, None).await;
    }
    show_entry(event).await
}

fn status_text(snapshot: &ServiceSnapshot) -> String {
    let mut lines = vec![tr(
        "support.status_header",
        &[
            ("name", &snapshot.config_name),
            ("code", &snapshot.code),
            ("panel", &snapshot.panel_name),
            ("state", &state_label(snapshot.state)),
        ],
    )];
    if snapshot.is_test {
        lines.push(tr("support.status_test", &[]));
    }
    if snapshot.panel_available {
        lines.extend(live_lines(snapshot));
        lines.push(String::new());
        lines.extend(state_lines(snapshot));
    } else {
        lines.push(tr(
            "support.status_panel_error",
            &[("error", &panel_error_text(snapshot.panel_error))],
        ));
        if let Some(expire_at) = snapshot.expire_at {
            lines.push(tr(
                "support.status_stored_expiry",
                &[("expiry", &expiry_text(expire_at))],
            ));
        }
        lines.push(String::new());
        lines.push(tr("support.status_panel_down", &[]));
    }
    let warnings = service_warnings(snapshot);
    if !warnings.is_empty() {
        lines.push(String::new());
        lines.extend(warnings);
    }
    lines.join("\n")
}

fn live_lines(snapshot: &ServiceSnapshot) -> Vec<String> {
    let mut lines = Vec::new();
    if snapshot.unlimited() {
        lines.push(tr("support.status_unlimited", &[]));
    } else if snapshot.data_limit_bytes.is_some() {
        lines.push(tr(
            "support.status_volume",
            &[
                ("used", &size_text(snapshot.used_bytes, 2)),
                ("remaining", &size_text(snapshot.remaining_bytes, 2)),
                ("total", &size_text(snapshot.data_limit_bytes, 2)),
            ],
        ));
    }
    if let Some(expire_at) = snapshot.expire_at {
        lines.push(tr(
            "support.status_expiry",
            &[("expiry", &expiry_text(expire_at))],
        ));
    }
    if let Some(online_at) = snapshot.online_at {
        lines.push(tr(
            "support.status_online",
            &[("online", &last_online_text(online_at))],
        ));
    }
    lines
}

fn state_lines(snapshot: &ServiceSnapshot) -> Vec<String> {
    let renew_hint = if snapshot.can_renew {
        "support.hint_renew"
    } else {
        "support.hint_message"
    };
    let (state, hint) = match snapshot.state {
        ServiceState::Active => ("support.state_active", None),
        ServiceState::Expired => ("support.state_expired", Some(renew_hint)),
        ServiceState::Limited => {
            let hint = match (snapshot.can_buy_volume, snapshot.can_renew) {
                (true, true) => "support.hint_volume_or_renew",
                (true, false) => "support.hint_volume",
                (false, true) => "support.hint_volume_only_renew",
                (false, false) => "support.hint_message",
            };
            ("support.state_limited", Some(hint))
        }
        ServiceState::ExpiredLimited => ("support.state_expired_limited", Some(renew_hint)),
        ServiceState::Disabled => ("support.state_disabled", None),
        ServiceState::OnHold => ("support.state_on_hold", None),
        ServiceState::Unknown => ("support.state_unknown", None),
    };
    std::iter::once(state)
        .chain(hint)
        .map(|key| tr(key, &[]))
        .collect()
}

fn status_buttons(snapshot: &ServiceSnapshot, back_data: String) -> InlineRows {
    let mut actions = Vec::new();
    if snapshot.can_renew
        && matches!(
            snapshot.state,
            ServiceState::Expired | ServiceState::Limited | ServiceState::ExpiredLimited
        )
    {
        actions.push(button(
            tr("support.renew_button", &[]),
            format!("TamdidVPN_{}", snapshot.code),
            Some("primary"),
        ));
    }
    if snapshot.can_buy_volume && snapshot.state == ServiceState::Limited {
        actions.push(button(
            tr("support.volume_button", &[]),
            format!("KharidSize:{}", snapshot.code),
            Some("primary"),
        ));
    }
    let mut rows = Vec::new();
    if !actions.is_empty() {
        rows.push(actions);
    }
    rows.push(vec![button(
        tr("support.need_support_button", &[]),
        format!("{CB_CONTINUE}{}", snapshot.code),
        Some("primary"),
    )]);
    rows.push(vec![general_button(), back_button(back_data)]);
    rows
}

fn picker_back_data(services_total: i64) -> String {
    if services_total > 1 {
        format!("{CB_PICK}1")
    } else {
        "home.back".to_string()
    }
}

fn picker_label(card: &ServiceSnapshot) -> String {
    tr(
        "support.picker_row",
        &[
            ("state", &card_state_text(card)),
            ("name", &shorten(&card.config_name, 24)),
            ("panel", &shorten(&card.panel_name, 14)),
            ("code", &card.code),
        ],
    )
}

fn support_callback_filter(event: &CallbackEvent) -> bool {
    let data = event.data_str();
    [CB_PICK, CB_SERVICE, CB_CONTINUE, CB_REPORT]
        .iter()
        .any(|prefix| data.starts_with(prefix))
        || [CB_ALL, CB_GENERAL, CB_BACK].contains(&data.as_str())
}

async fn support_callback(event: CallbackEvent) -> HandlerResult {
    let ctx = event.ctx();
    let user_id = event.sender_id();
    let data = event.data_str();
    let any = event.to_any();

    let opened = [(CB_SERVICE, ORIGIN_PICKER), (CB_REPORT, ORIGIN_SERVICE)]
        .into_iter()
        .find_map(|(prefix, origin)| Some((data.strip_prefix(prefix)?, origin)));
    if let Some((code, origin)) = opened {
        let Some(service) = owned_service(ctx, user_id, code).await else {
            event.answer_alert(tr("support.not_your_service", &[])).await?;
            return Ok(());
        };
        event.answer().await?;
        let total = count_services(ctx, user_id).await;
        return render_service_status(&any, &service, total, Some(origin)).await;
    }

    event.answer().await?;
    if let Some(page) = data.strip_prefix(CB_PICK) {
        let services = get_services_reverse(&ctx.app.db, user_id).await;
        return render_picker(&any, page.trim().parse().unwrap_or(1), services).await;
    }
    if let Some(target) = data.strip_prefix(CB_CONTINUE) {
        return show_message_prompt(&any, target).await;
    }
    match data.as_str() {
        CB_ALL => render_all(&any).await,
        CB_GENERAL => show_message_prompt(&any, TARGET_GENERAL).await,
        _ => go_back(&any).await,
    }
}

fn button(text: String, data: String, style: Option<&str>) -> InlineButton {
    styled_callback_button(text, data, build_telegram_button_style(style, None))
}

fn general_button() -> InlineButton {
    button(tr("support.general_button", &[]), CB_GENERAL.into(), None)
}

fn back_button(data: String) -> InlineButton {
    button(tr("support.back_button", &[]), data, None)
}

async fn render(event: &AnyEvent, text: &str, buttons: InlineRows) -> HandlerResult {
    match event {
        AnyEvent::Callback(event) => {
            let edited = event
                .edit(text)
                .link_preview(false)
                .buttons(buttons.clone())
                .await;
            match edited {
                Ok(()) => return Ok(()),
                Err(err) if err.rpc_name() == Some("MESSAGE_NOT_MODIFIED") => return Ok(()),
                Err(err) => tracing::warn!("support: edit failed, sending a new message: {err}"),
            }
            event.respond(text).link_preview(false).buttons(buttons).await?;
        }
        AnyEvent::Message(event) => {
            event.respond(text).link_preview(false).buttons(buttons).await?;
        }
        AnyEvent::ChatAction(_) | AnyEvent::Raw(_) => {}
    }
    Ok(())
}

async fn support_text(ctx: &Ctx) -> String {
    let default = default_bot_text(&ctx.app.i18n, "support_message", None).unwrap_or_default();
    get_bot_text(&ctx.app.db, "support_message", &default, None).await
}

async fn count_services(ctx: &Ctx, user_id: i64) -> i64 {
    let (_, total) = get_user_services_paginated(&ctx.app.db, user_id, 1, 1, None, None).await;
    total
}

async fn owned_service(ctx: &Ctx, user_id: i64, code: &str) -> Option<Service> {
    let service = find_service(ctx, parse_code(code)?).await?;
    service_belongs_to(&service, user_id).then_some(service)
}

async fn normalized_target(ctx: &Ctx, user_id: i64, raw: Option<&str>) -> (String, Option<Service>) {
    match raw {
        Some(TARGET_ALL) => (TARGET_ALL.into(), None),
        None | Some(TARGET_GENERAL) => (TARGET_GENERAL.into(), None),
        Some(code) => match owned_service(ctx, user_id, code).await {
            Some(service) => (service.code.to_string(), Some(service)),
            None => (TARGET_GENERAL.into(), None),
        },
    }
}

fn target_context_text(target: &str, service: Option<&Service>) -> String {
    match service {
        Some(service) => tr(
            "support.target_service",
            &[("name", &service.username), ("code", &service.code)],
        ),
        None if target == TARGET_ALL => tr("support.target_all", &[]),
        None => tr("support.target_general", &[]),
    }
}

fn display_name(sender: Option<&UserInfo>) -> String {
    let field = |value: Option<&String>| value.cloned().unwrap_or_default();
    let full_name = sender.map(|user| {
        let name = format!(
            "{} {}",
            field(user.first_name.as_ref()),
            field(user.last_name.as_ref())
        );
        match name.trim() {
            "" => field(user.username.as_ref()),
            name => name.to_string(),
        }
    });
    full_name
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| tr("support.default_name", &[]))
}
