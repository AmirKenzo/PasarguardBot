use pgb_core::i18n::tr;
use pgb_domain::format::ascii_digit;
use pgb_domain::models::Service;
use pgb_services::Ctx;
use pgb_services::billing::user_state::{delete_data, delete_data_many, get_data, get_step, set_step};

use crate::framework::{CallbackEvent, EventCommon, HandlerResult};
use crate::keyboards::markup::InlineButton;
use crate::shared::guards::callback_guards::notify_session_expired;

use super::helpers::{alert, display_user_service_search_results, value_text};
use super::states::{
    SEARCH_KEYS, SERVICE_SEARCH_CLEAR_CALLBACK, SERVICE_SEARCH_INPUT_STEP, SERVICE_SEARCH_PAGE_KEY,
    SERVICE_SEARCH_QUERY_KEY, SERVICE_SEARCH_RESULTS_STEP, SERVICE_SEARCH_RETURN_KEY,
};

const MAX_SERVICE_SEARCH_LENGTH: usize = 128;

fn normalize_service_search_query(raw: &str) -> String {
    let query: String = raw
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(ascii_digit)
        .collect();
    query.strip_prefix('@').unwrap_or(&query).to_string()
}

pub fn validate_service_search_query(raw: &str) -> Result<String, String> {
    let query = normalize_service_search_query(raw);
    if query.is_empty() {
        return Err(tr("my_services.search_empty", &[]));
    }
    if query.chars().count() > MAX_SERVICE_SEARCH_LENGTH {
        return Err(tr(
            "my_services.search_too_long",
            &[("max", &MAX_SERVICE_SEARCH_LENGTH)],
        ));
    }
    Ok(query)
}

pub fn matching_services(services: Vec<Service>, query: &str) -> Vec<Service> {
    let query = query.to_lowercase();
    let mut ranked: Vec<(u8, Service)> = services
        .into_iter()
        .filter_map(|service| {
            let username = service.username.to_lowercase();
            let rank = if username == query || service.code.to_string() == query {
                0
            } else if username.starts_with(&query) {
                1
            } else if username.contains(&query) {
                2
            } else {
                return None;
            };
            Some((rank, service))
        })
        .collect();
    ranked.sort_by_key(|(rank, service)| (*rank, std::cmp::Reverse((service.createtime, service.code))));
    ranked.into_iter().map(|(_, service)| service).collect()
}

pub fn back_to_services_row() -> Vec<InlineButton> {
    vec![InlineButton::inline(
        tr("my_services.search_back", &[]),
        SERVICE_SEARCH_CLEAR_CALLBACK,
    )]
}

pub async fn ask_query(ctx: &Ctx, event: &CallbackEvent) -> HandlerResult {
    let sender = event.sender_id();
    delete_data_many(ctx, sender, &SEARCH_KEYS).await;
    set_step(ctx, sender, SERVICE_SEARCH_INPUT_STEP).await;
    event
        .edit(tr("my_services.search_prompt", &[]))
        .buttons(vec![back_to_services_row()])
        .send()
        .await?;
    Ok(())
}

pub async fn open_page(ctx: &Ctx, event: &CallbackEvent, page: &str) -> HandlerResult {
    let sender = event.sender_id();
    let query = value_text(&get_data(ctx, sender, SERVICE_SEARCH_QUERY_KEY).await);
    let step = get_step(ctx, sender).await;
    let (Some(SERVICE_SEARCH_RESULTS_STEP), Some(query)) = (step.as_deref(), query) else {
        notify_session_expired(event).await?;
        return Ok(());
    };
    let Ok(page) = page.parse::<i64>() else {
        return alert(event, &tr("my_services.search_invalid", &[])).await;
    };
    display_user_service_search_results(ctx, sender, &query, page, Some(event)).await
}

/// Goes back to the search results a service was opened from; false when it came from the list.
pub async fn return_to_results(ctx: &Ctx, event: &CallbackEvent) -> anyhow::Result<bool> {
    let sender = event.sender_id();
    if get_data(ctx, sender, SERVICE_SEARCH_RETURN_KEY).await.is_null() {
        return Ok(false);
    }
    let Some(query) = value_text(&get_data(ctx, sender, SERVICE_SEARCH_QUERY_KEY).await) else {
        return Ok(false);
    };
    let page = value_text(&get_data(ctx, sender, SERVICE_SEARCH_PAGE_KEY).await)
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(1);
    delete_data(ctx, sender, SERVICE_SEARCH_RETURN_KEY).await;
    set_step(ctx, sender, SERVICE_SEARCH_RESULTS_STEP).await;
    display_user_service_search_results(ctx, sender, &query, page, Some(event)).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_what_users_paste() {
        assert_eq!(normalize_service_search_query(" @ali-vpn \n"), "ali-vpn");
        assert_eq!(normalize_service_search_query("\u{06F5}\u{06F8} \u{0663}"), "583");
    }
}
