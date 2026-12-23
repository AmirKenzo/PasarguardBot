use grammers_tl_types as tl;
use pgb_core::i18n::{DEFAULT_LANGUAGE, tr, with_language};
use pgb_core::time::now_secs;
use pgb_domain::format::dates::{DateInput, relative_time, time_date, timestamp_to_persian_expiry};
use pgb_domain::format::jalali::jalali_to_gregorian;
use pgb_domain::format::traffic::{PyNum, format_size};
use pgb_domain::models::Service;
use pgb_domain::repo::panels::get_all_panels;
use pgb_domain::repo::services::{ServiceLookup, get_service, get_services_reverse};
use pgb_services::Ctx;
use pgb_services::support::snapshot::{
    ServiceSnapshot, ServiceState, build_service_card, card_state_text, load_service_snapshot,
    load_service_states, load_services_overview, panel_error_text, service_belongs_to, service_warnings,
    state_label, state_style,
};
use pgb_telegram::format::escape_html as escape;
use serde::{Deserialize, Serialize};

use crate::framework::SendBuilder;
use crate::keyboards::common::{build_telegram_button_style, styled_callback_button};
use crate::keyboards::markup::{InlineButton, InlineRows};
use crate::plugins::user::services::rich::{button_row, divider, page_button, paragraph, rt, rt_bold};
use crate::state::{get_app_cache, set_app_cache};

pub const TARGET_ALL: &str = "all";
pub const TARGET_GENERAL: &str = "general";
pub const FILTER_ALL: &str = "all";
pub const FILTER_ACTIVE: &str = "active";

const TICKET_CACHE_PREFIX: &str = "support:ticket";
const TICKET_TTL_SECONDS: i64 = 7 * 24 * 3600;
const LIST_CACHE_PREFIX: &str = "support:adminlist";
const LIST_TTL_SECONDS: i64 = 24 * 3600;
const SERVICES_PER_PAGE: usize = 5;
/// Above this many services the list shows the stored states instead of reading every panel.
const LIVE_STATE_LIMIT: usize = 20;
const TEHRAN_OFFSET_SECONDS: i32 = 12_600;

/// Cached in Redis with the same JSON the Python bot writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SupportTicket {
    pub user_id: i64,
    pub target: String,
    pub text: String,
    pub sender_name: String,
    pub sender_username: Option<String>,
    pub created_at: i64,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServicesListContext {
    pub user_id: i64,
    pub target: String,
    pub filter: String,
    pub page: i64,
    pub sender_name: Option<String>,
}

pub struct ServiceCard {
    pub title: String,
    pub rows: Vec<(String, String)>,
    pub note: Option<String>,
}

impl ServiceCard {
    fn new(rows: Vec<(String, String)>) -> Self {
        Self {
            title: text("service_title"),
            rows,
            note: None,
        }
    }

    fn state_only(state: String) -> Self {
        Self::new(vec![(text("state"), state)])
    }
}

fn text(key: &str) -> String {
    tr(&format!("support_ticket.{key}"), &[])
}

pub fn mint_token() -> String {
    format!("{:010x}", rand::random::<u64>() >> 24)
}

pub fn mint_list_context() -> String {
    format!("{:08x}", rand::random::<u32>())
}

fn target_service_code(target: &str) -> Option<i64> {
    if !target.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    target.parse().ok()
}

async fn remember<T: Serialize>(ctx: &Ctx, prefix: &str, token: &str, value: &T, ttl: i64) {
    if token.is_empty() {
        return;
    }
    if let Ok(payload) = serde_json::to_string(value) {
        set_app_cache(ctx, &format!("{prefix}:{token}"), &payload, ttl).await;
    }
}

async fn recall<T: for<'de> Deserialize<'de>>(ctx: &Ctx, prefix: &str, token: &str) -> Option<T> {
    if token.is_empty() {
        return None;
    }
    let raw = get_app_cache(ctx, &format!("{prefix}:{token}")).await?;
    serde_json::from_str(&raw).ok()
}

pub async fn remember_ticket(ctx: &Ctx, ticket: &SupportTicket) {
    remember(
        ctx,
        TICKET_CACHE_PREFIX,
        &ticket.token,
        ticket,
        TICKET_TTL_SECONDS,
    )
    .await;
}

pub async fn recall_ticket(ctx: &Ctx, token: &str) -> Option<SupportTicket> {
    recall(ctx, TICKET_CACHE_PREFIX, token).await
}

pub async fn remember_list_context(ctx: &Ctx, token: &str, context: &ServicesListContext) {
    remember(ctx, LIST_CACHE_PREFIX, token, context, LIST_TTL_SECONDS).await;
}

pub async fn recall_list_context(ctx: &Ctx, token: &str) -> Option<ServicesListContext> {
    recall(ctx, LIST_CACHE_PREFIX, token).await
}

pub fn size_text(bytes: Option<i64>, decimals: usize) -> String {
    format_size(bytes.map(PyNum::Int), decimals)
}

pub fn expiry_text(timestamp: i64) -> String {
    timestamp_to_persian_expiry(DateInput::Timestamp(timestamp as f64)).unwrap_or_default()
}

pub fn last_online_text(timestamp: i64) -> String {
    relative_time(Some(DateInput::Timestamp(timestamp as f64)))
}

pub fn shorten(value: &str, limit: usize) -> String {
    let value = value.trim();
    if value.chars().count() <= limit {
        return value.to_string();
    }
    value.chars().take(limit - 1).chain(['…']).collect()
}

fn volume_text(snapshot: &ServiceSnapshot) -> String {
    if snapshot.unlimited() {
        return text("unlimited");
    }
    if snapshot.remaining_bytes.is_none() {
        return text("volume_unknown");
    }
    tr(
        "support_ticket.volume_of",
        &[
            ("remaining", &size_text(snapshot.remaining_bytes, 0)),
            ("total", &size_text(snapshot.data_limit_bytes, 0)),
        ],
    )
}

pub async fn load_service_card(ctx: &Ctx, user_id: i64, target: &str) -> ServiceCard {
    let Some(code) = target_service_code(target) else {
        return ServiceCard::state_only(text("state_unknown"));
    };
    let ServiceLookup::Found(service) = get_service(&ctx.app.db, code).await else {
        return ServiceCard::state_only(tr("support_ticket.service_missing", &[("code", &code)]));
    };
    if !service_belongs_to(&service, user_id) {
        tracing::warn!("support ticket: service {code} does not belong to user {user_id}");
        return ServiceCard::state_only(text("service_foreign"));
    }
    let snapshot = load_service_snapshot(ctx, &service).await;
    ServiceCard::new(snapshot_rows(&snapshot))
}

fn snapshot_rows(snapshot: &ServiceSnapshot) -> Vec<(String, String)> {
    let mut rows = vec![
        (text("config_name"), snapshot.config_name.clone()),
        (text("service_code"), snapshot.code.to_string()),
        (text("panel"), snapshot.panel_name.clone()),
    ];
    if snapshot.is_test {
        rows.push((text("service_type"), text("trial")));
    }
    if snapshot.panel_available {
        rows.push((text("state"), state_label(snapshot.state)));
        if snapshot.data_limit_bytes.is_some() {
            rows.push((text("volume"), volume_text(snapshot)));
        }
        if snapshot.used_bytes.is_some() {
            rows.push((text("used"), size_text(snapshot.used_bytes, 0)));
        }
        if let Some(expire_at) = snapshot.expire_at {
            rows.push((text("expiry"), expiry_text(expire_at)));
        }
        if let Some(online_at) = snapshot.online_at {
            rows.push((text("last_online"), last_online_text(online_at)));
        }
    } else {
        rows.push((text("state"), text("live_unknown")));
        rows.push((text("panel_info"), panel_error_text(snapshot.panel_error)));
        if let Some(expire_at) = snapshot.expire_at {
            let stored = tr(
                "support_ticket.stored_expiry",
                &[("expiry", &expiry_text(expire_at))],
            );
            rows.push((text("expiry"), stored));
        }
    }
    let warnings: Vec<String> = service_warnings(snapshot)
        .iter()
        .map(|line| line.trim_start_matches("🟡 ").trim().to_string())
        .collect();
    if !warnings.is_empty() {
        rows.push((text("warning"), format!("🟡 {}", warnings.join(" · "))));
    }
    rows
}

async fn all_services_card(ctx: &Ctx, user_id: i64) -> ServiceCard {
    let overview = load_services_overview(ctx, user_id).await;
    if overview.total() == 0 {
        return ServiceCard::state_only(text("no_services"));
    }
    let mut rows = vec![
        (text("total"), overview.total().to_string()),
        (text("active"), overview.count(ServiceState::Active).to_string()),
        (text("expired"), overview.count(ServiceState::Expired).to_string()),
        (text("unknown"), overview.count(ServiceState::Unknown).to_string()),
    ];
    if overview.expiring_soon() > 0 {
        rows.push((text("expiring_soon"), overview.expiring_soon().to_string()));
    }
    ServiceCard {
        title: text("all_title"),
        rows,
        note: Some(text("all_note")),
    }
}

fn card_lines(card: &ServiceCard) -> Vec<String> {
    let mut lines = vec![format!("<b>{}</b>", escape(&card.title))];
    lines.extend(
        card.rows
            .iter()
            .map(|(label, value)| format!("│ <b>{}</b> · {}", escape(label), escape(value))),
    );
    lines.extend(card.note.iter().map(|note| format!("<i>{}</i>", escape(note))));
    lines
}

pub async fn build_ticket_view(ctx: &Ctx, ticket: &SupportTicket) -> (String, InlineRows) {
    let mut sender = format!(
        "<a href=\"tg://user?id={0}\"><b>{1}</b></a> · <code>{0}</code>",
        ticket.user_id,
        escape(&ticket.sender_name)
    );
    if let Some(username) = ticket.sender_username.as_deref().filter(|name| !name.is_empty()) {
        sender += &format!(" · @{}", escape(username));
    }
    let mut lines = vec![
        format!("🏷 <b>{}</b>", escape(&text("heading"))),
        String::new(),
        sender,
    ];
    if ticket.created_at != 0
        && let Ok(date) = time_date(Some(DateInput::Timestamp(ticket.created_at as f64)))
    {
        lines.push(format!("<code>{}</code>", escape(&date.jf)));
    }
    let card = match ticket.target.as_str() {
        TARGET_GENERAL => None,
        TARGET_ALL => Some(all_services_card(ctx, ticket.user_id).await),
        code => Some(load_service_card(ctx, ticket.user_id, code).await),
    };
    if let Some(card) = card {
        lines.push(String::new());
        lines.extend(card_lines(&card));
    }
    lines.push(String::new());
    lines.push(format!("<b>{}</b>", escape(&text("customer_text"))));
    lines.push(format!(
        "<blockquote expandable>{}</blockquote>",
        escape(&ticket.text)
    ));
    (lines.join("\n"), ticket_buttons(ticket))
}

fn ticket_buttons(ticket: &SupportTicket) -> InlineRows {
    let SupportTicket {
        user_id,
        target,
        token,
        ..
    } = ticket;
    let mut reply_row = vec![InlineButton::inline(
        text("reply_button"),
        format!("sendm_{user_id}"),
    )];
    if target != TARGET_GENERAL && !token.is_empty() {
        reply_row.push(InlineButton::inline(
            text("refresh_button"),
            format!("supref:{user_id}:{target}:{token}"),
        ));
    }
    let others = if target == TARGET_ALL {
        "all_details_button"
    } else {
        "others_button"
    };
    let suffix = if token.is_empty() {
        String::new()
    } else {
        format!(":{token}")
    };
    vec![
        reply_row,
        vec![InlineButton::inline(
            text(others),
            format!("supoth:{user_id}:0:{target}{suffix}"),
        )],
        vec![InlineButton::inline(
            text("block_button"),
            format!("bansup_{user_id}"),
        )],
    ]
}

pub async fn send_ticket_to_admins(ctx: &Ctx, ticket: &SupportTicket) -> usize {
    let (body, buttons) = with_language(DEFAULT_LANGUAGE, build_ticket_view(ctx, ticket)).await;
    let mut delivered = 0;
    for admin_id in &ctx.app.config.admin_ids {
        let sent = SendBuilder::new(ctx.tg.clone(), *admin_id, body.clone())
            .html()
            .link_preview(false)
            .buttons(buttons.clone())
            .await;
        match sent {
            Ok(_) => delivered += 1,
            Err(err) => tracing::warn!("support ticket: delivery to admin {admin_id} failed: {err}"),
        }
    }
    if delivered > 0 {
        remember_ticket(ctx, ticket).await;
    }
    delivered
}

fn state_counts(cards: &[ServiceSnapshot]) -> String {
    let buckets: [(&str, &[ServiceState], bool); 6] = [
        ("active", &[ServiceState::Active, ServiceState::OnHold], true),
        ("expired", &[ServiceState::Expired], true),
        ("limited", &[ServiceState::Limited], false),
        ("expired_limited", &[ServiceState::ExpiredLimited], false),
        ("disabled", &[ServiceState::Disabled], false),
        ("unknown", &[ServiceState::Unknown], false),
    ];
    let parts: Vec<String> = buckets
        .iter()
        .filter_map(|(label, states, always)| {
            let count = cards.iter().filter(|card| states.contains(&card.state)).count();
            (count > 0 || *always).then(|| format!("{} {count}", text(label)))
        })
        .collect();
    parts.join(" · ")
}

fn passes_filter(card: &ServiceSnapshot, filter: &str, live: bool) -> bool {
    if filter != FILTER_ACTIVE {
        return true;
    }
    if live {
        matches!(card.state, ServiceState::Active | ServiceState::OnHold)
    } else {
        card.state != ServiceState::Expired
    }
}

pub async fn build_admin_services_list(
    ctx: &Ctx,
    token: &str,
    context: &ServicesListContext,
) -> anyhow::Result<(String, InlineRows)> {
    let panels = get_all_panels(&ctx.app.db).await?;
    let ticket_code = target_service_code(&context.target);
    let others: Vec<Service> = get_services_reverse(&ctx.app.db, context.user_id)
        .await
        .into_iter()
        .filter(|service| Some(service.code) != ticket_code)
        .collect();
    let live = others.len() <= LIVE_STATE_LIMIT;
    let cards = if live {
        load_service_states(&others, &panels).await
    } else {
        let now = now_secs();
        others
            .iter()
            .map(|service| {
                let panel = panels.iter().find(|panel| Some(panel.code) == service.in_panel);
                build_service_card(service, panel, now)
            })
            .collect()
    };
    let shown: Vec<&ServiceSnapshot> = cards
        .iter()
        .filter(|card| passes_filter(card, &context.filter, live))
        .collect();
    let pages = shown.len().div_ceil(SERVICES_PER_PAGE).max(1);
    let page = usize::try_from(context.page).unwrap_or(1).clamp(1, pages);
    let visible: Vec<&ServiceSnapshot> = shown
        .into_iter()
        .skip((page - 1) * SERVICES_PER_PAGE)
        .take(SERVICES_PER_PAGE)
        .collect();

    let header = match context.sender_name.as_deref().filter(|name| !name.is_empty()) {
        Some(name) => format!("👤 <b>{}</b> · <code>{}</code>", escape(name), context.user_id),
        None => format!("👤 <code>{}</code>", context.user_id),
    };
    let filter_label = if context.filter == FILTER_ALL {
        "filter_all"
    } else {
        "filter_active"
    };
    let hint = match (visible.is_empty(), live) {
        (true, _) => "list_empty",
        (false, false) => "list_stored",
        (false, true) => "list_hint",
    };
    let body = [
        header,
        format!(
            "{}: <b>{}</b> · {}",
            text("list_count"),
            others.len(),
            escape(&state_counts(&cards))
        ),
        format!(
            "{}: <b>{}</b> · {}",
            text("list_filter"),
            text(filter_label),
            tr("support_ticket.list_page", &[("page", &page), ("pages", &pages)])
        ),
        String::new(),
        format!("<i>{}</i>", escape(&text(hint))),
    ]
    .join("\n");

    let mut rows: InlineRows = visible
        .into_iter()
        .map(|card| {
            let label = tr(
                "support_ticket.list_row",
                &[
                    ("state", &card_state_text(card)),
                    ("name", &shorten(&card.config_name, 24)),
                    ("code", &card.code),
                ],
            );
            vec![styled_callback_button(
                label,
                format!("supd:{token}:{}", card.code),
                build_telegram_button_style(state_style(card.state), None),
            )]
        })
        .collect();
    let filter_button = |label: &str, filter: &str| {
        let style = (context.filter == filter).then_some("primary");
        styled_callback_button(
            text(label),
            format!("supl:{token}:{filter}:1"),
            build_telegram_button_style(style, None),
        )
    };
    rows.push(vec![
        filter_button("filter_all", FILTER_ALL),
        filter_button("filter_active", FILTER_ACTIVE),
    ]);
    let list_page_button = |label: String, page: usize| {
        InlineButton::inline(label, format!("supl:{token}:{}:{page}", context.filter))
    };
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(list_page_button(tr("support.prev_page", &[]), page - 1));
    }
    if page < pages {
        navigation.push(list_page_button(tr("support.next_page", &[]), page + 1));
    }
    if !navigation.is_empty() {
        rows.push(navigation);
    }
    Ok((body, rows))
}

fn back_to_list_button(token: &str) -> InlineButton {
    InlineButton::inline(text("back_to_list"), format!("supb:{token}"))
}

fn detail_title(code: i64) -> String {
    tr("support_ticket.detail_title", &[("code", &code)])
}

fn table_cell(text: tl::enums::RichText) -> tl::enums::PageTableCell {
    tl::enums::PageTableCell::Cell(tl::types::PageTableCell {
        header: false,
        align_center: false,
        align_right: false,
        valign_middle: false,
        valign_bottom: false,
        text: Some(text),
        colspan: None,
        rowspan: None,
    })
}

pub fn build_admin_service_detail_rich(
    token: &str,
    code: i64,
    card: &ServiceCard,
) -> Vec<tl::enums::PageBlock> {
    let rows = card
        .rows
        .iter()
        .map(|(label, value)| {
            tl::enums::PageTableRow::Row(tl::types::PageTableRow {
                cells: vec![table_cell(rt_bold(label)), table_cell(rt(value))],
            })
        })
        .collect();
    vec![
        paragraph(rt_bold(&text("detail_heading"))),
        tl::enums::PageBlock::Table(tl::types::PageBlockTable {
            bordered: true,
            striped: false,
            compact: true,
            title: rt(&detail_title(code)),
            rows,
        }),
        divider(),
        button_row(vec![page_button(&back_to_list_button(token))], false),
    ]
}

pub fn build_admin_service_detail(token: &str, code: i64, mut card: ServiceCard) -> (String, InlineRows) {
    card.title = detail_title(code);
    let mut lines = vec![
        format!("<b>{}</b>", escape(&text("detail_heading"))),
        String::new(),
    ];
    lines.extend(card_lines(&card));
    (lines.join("\n"), vec![vec![back_to_list_button(token)]])
}

#[derive(Default)]
struct EntityTexts {
    quotes: Vec<String>,
    bolds: Vec<String>,
    codes: Vec<String>,
}

fn entity_texts(message: &tl::types::Message) -> EntityTexts {
    let units: Vec<u16> = message.message.encode_utf16().collect();
    let slice = |offset: i32, length: i32| {
        let start = usize::try_from(offset).unwrap_or_default();
        let end = start.saturating_add(usize::try_from(length).unwrap_or_default());
        String::from_utf16_lossy(units.get(start..end.min(units.len())).unwrap_or_default())
    };
    let mut found = EntityTexts::default();
    for entity in message.entities.iter().flatten() {
        match entity {
            tl::enums::MessageEntity::Blockquote(e) => found.quotes.push(slice(e.offset, e.length)),
            tl::enums::MessageEntity::Bold(e) => found.bolds.push(slice(e.offset, e.length)),
            tl::enums::MessageEntity::Code(e) => found.codes.push(slice(e.offset, e.length)),
            _ => {}
        }
    }
    found
}

fn three_numbers(part: &str, separator: char) -> Option<[i64; 3]> {
    let values: Option<Vec<i64>> = part.split(separator).map(|value| value.parse().ok()).collect();
    values?.try_into().ok()
}

fn parse_jalali_stamp(raw: &str) -> Option<i64> {
    let (date, clock) = raw.split_once(' ')?;
    let [jalali_year, jalali_month, jalali_day] = three_numbers(date, '/')?;
    let [hour, minute, second] = three_numbers(clock, ':')?;
    let (year, month, day) = jalali_to_gregorian(jalali_year, jalali_month, jalali_day);
    let local = chrono::NaiveDate::from_ymd_opt(
        i32::try_from(year).ok()?,
        u32::try_from(month).ok()?,
        u32::try_from(day).ok()?,
    )?
    .and_hms_opt(
        u32::try_from(hour).ok()?,
        u32::try_from(minute).ok()?,
        u32::try_from(second).ok()?,
    )?;
    let offset = chrono::FixedOffset::east_opt(TEHRAN_OFFSET_SECONDS)?;
    Some(local.and_local_timezone(offset).single()?.timestamp())
}

pub fn ticket_from_message(
    message: &tl::enums::Message,
    user_id: i64,
    target: &str,
) -> Option<SupportTicket> {
    let tl::enums::Message::Message(message) = message else {
        return None;
    };
    let mut found = entity_texts(message);
    if found.quotes.len() != 1 || found.quotes[0].is_empty() || found.bolds.len() < 2 {
        return None;
    }
    let sender_name = found.bolds.swap_remove(1);
    let sender_username = message
        .message
        .split_once(&format!("{sender_name} · {user_id}"))
        .and_then(|(_, tail)| tail.lines().next()?.strip_prefix(" · @"))
        .map(str::to_string);
    let created_at = match found.codes.get(1) {
        Some(stamp) => parse_jalali_stamp(stamp)?,
        None => 0,
    };
    Some(SupportTicket {
        user_id,
        target: target.to_string(),
        text: found.quotes.remove(0),
        sender_name,
        sender_username,
        created_at,
        token: mint_token(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jalali_stamp_round_trips() {
        let created_at = 1_750_000_000;
        let stamp = time_date(Some(DateInput::Timestamp(created_at as f64)))
            .expect("valid timestamp")
            .jf;
        assert_eq!(parse_jalali_stamp(&stamp), Some(created_at));
        assert_eq!(parse_jalali_stamp("not a date"), None);
    }

    #[test]
    fn reads_tickets_cached_by_the_python_bot() {
        let raw = r#"{"user_id": 7, "target": "12", "text": "hi", "sender_name": "A", "sender_username": null, "created_at": 5, "token": "ab"}"#;
        let ticket: SupportTicket = serde_json::from_str(raw).expect("python payload");
        assert_eq!((ticket.user_id, ticket.target.as_str()), (7, "12"));
    }

    #[test]
    fn only_digits_name_a_service() {
        assert_eq!(target_service_code("42"), Some(42));
        assert_eq!(target_service_code(TARGET_ALL), None);
        assert_eq!(target_service_code(""), None);
    }
}
