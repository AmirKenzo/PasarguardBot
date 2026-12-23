// Runs on real panels: also needs `TEST_NX_PANEL_URL` and `TEST_NX_PANEL_TOKEN`, or the same for `XUI`.

use std::panic::AssertUnwindSafe;

use futures_util::FutureExt;
use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::bot_reseller::GB;
use pgb_domain::repo::panels;
use pgb_panel::enums::UserStatus;
use pgb_panel::models::{ProxyTable, UserCreate, UserModify, UserResponse};
use pgb_panel::{PanelClient, PanelType};
use serde_json::{Value, json};

use super::{World, run};
use crate::billing::panel_tools::panel_client;
use crate::billing::upgrade::{Upgrade, add_volume, extend_time};
use crate::billing::vpn_purchase::{VpnPurchase, create_vpn_purchase_for_user};
use crate::billing::vpn_renew::{VpnRenew, create_vpn_renew_for_user};
use crate::lifecycle::expiration::handle_service_expiration;
use crate::lifecycle::low_volume::check_low_volume;
use crate::panels::config_import::{self, import_enabled};
use crate::panels::free_trial;
use crate::panels::nodes::fetch_node_names;
use crate::webapp::config_links::fetch_service_config_links;
use crate::webapp::usage_chart::fetch_usage_chart_series;

const PRICE: i64 = 1000;
const DAY: i64 = 86_400;
const CODE: i64 = 2;

fn access(kind: PanelType) -> Option<(String, String)> {
    let kind = kind.as_str().to_uppercase();
    let read = |name: &str| std::env::var(format!("TEST_{kind}_PANEL_{name}")).ok();
    let found = read("URL").zip(read("TOKEN"));
    if found.is_none() {
        eprintln!("skipped: TEST_{kind}_PANEL_URL and TEST_{kind}_PANEL_TOKEN are not set");
    }
    found
}

async fn live_panel(w: &World, kind: PanelType) -> Option<Panels> {
    let (url, token) = access(kind)?;
    let panel = panels::add_panel(
        w.db(),
        CODE,
        kind.as_str(),
        Some(true),
        url.trim_end_matches('/'),
        "-",
        "",
        &token,
        None,
        None,
        None,
        "api_key",
        kind,
    )
    .await
    .unwrap();
    Some(panel)
}

async fn plan(w: &World, storage: i64, duration: i64) -> i64 {
    let id = w.plan(PRICE, storage, duration).await;
    w.sql(&format!("UPDATE plans SET panel_code = {CODE} WHERE id = {id}"))
        .await;
    id
}

async fn row(w: &World, user: i64) -> Service {
    w.services(user).await.remove(0)
}

async fn live(client: &PanelClient, service: &Service) -> UserResponse {
    client
        .get_user_by_id(service.panel_userid.unwrap())
        .await
        .unwrap()
}

fn expiry(user: &UserResponse) -> Option<i64> {
    user.expire.as_ref().map(|at| at.timestamp())
}

async fn sell_and_manage(w: &World, panel: &Panels, client: &PanelClient, user: i64) {
    let name = format!("bot-live-{user}");
    let order = VpnPurchase {
        user_id: user,
        amount: PRICE,
        gig: json!(10),
        panel_code: json!(CODE),
        selected_plan_id: json!(plan(w, 10, 30).await),
        username: name.clone(),
        discount_code: None,
        custom_days: Value::Null,
        custom_ip_limit: Value::Null,
        custom_price: Value::Null,
    };
    let (ok, error) = create_vpn_purchase_for_user(&w.ctx, order).await.unwrap();
    assert!(ok, "{error}");
    let service = row(w, user).await;
    let bought = live(client, &service).await;
    assert_eq!(
        (bought.username.as_str(), bought.status),
        (name.as_str(), UserStatus::Active)
    );
    assert_eq!(
        (bought.data_limit, expiry(&bought)),
        (Some(10 * GB), service.expiration_time)
    );
    let by_name = client.get_user_by_username(&name).await.unwrap();
    assert_eq!(by_name.id, bought.id);
    let links = fetch_service_config_links(&service, panel).await.unwrap();
    println!("config links: {}", links.len());
    assert!(!links.is_empty());

    let order = VpnRenew {
        user_id: user,
        amount: PRICE,
        service_code: json!(service.code),
        plan_id: json!(plan(w, 5, 60).await),
        panel_code: json!(CODE),
        discount_code: None,
        config_name: Value::Null,
    };
    let (ok, error) = create_vpn_renew_for_user(&w.ctx, order).await.unwrap();
    assert!(ok, "{error}");
    let service = row(w, user).await;
    let renewed = live(client, &service).await;
    assert_eq!(expiry(&renewed), service.expiration_time);
    assert_eq!(renewed.data_limit, service.package_size);
    println!("renewed: {:?} -> {:?}", bought.data_limit, renewed.data_limit);

    let upgrade = |service| Upgrade {
        user_id: user,
        service,
        panel,
        price: PRICE,
    };
    let (expire, _) = extend_time(&w.ctx, upgrade(&service), 3).await.unwrap().unwrap();
    assert_eq!(expiry(&live(client, &service).await), Some(expire));
    add_volume(&w.ctx, upgrade(&service), 2 * GB)
        .await
        .unwrap()
        .unwrap();
    let grown = live(client, &service).await;
    assert_eq!(grown.data_limit, renewed.data_limit.map(|limit| limit + 2 * GB));

    let id = grown.id;
    let status = |status| UserModify {
        status: Some(status),
        ..UserModify::default()
    };
    let disabled = client
        .modify_user_by_id(id, &status(UserStatus::Disabled))
        .await
        .unwrap();
    assert_eq!(disabled.status, UserStatus::Disabled);
    let enabled = client
        .modify_user_by_id(id, &status(UserStatus::Active))
        .await
        .unwrap();
    assert_eq!(enabled.status, UserStatus::Active);

    let new_config = UserModify {
        proxy_settings: Some(ProxyTable::default()),
        ..UserModify::default()
    };
    let changed = client.modify_user_by_id(id, &new_config).await.unwrap();
    assert_eq!(changed.subscription_url, grown.subscription_url);
    assert_ne!(fetch_service_config_links(&service, panel).await.unwrap(), links);
    let revoked = client.revoke_user_subscription_by_id(id).await.unwrap();
    assert_ne!(revoked.subscription_url, grown.subscription_url);
    client.reset_user_data_usage_by_id(id).await.unwrap();
    let owner = client.get_contact(id).await.unwrap().telegram_id;
    assert_eq!(owner, Some(user.to_string()));

    for expire in [now_secs() + DAY / 2, now_secs() - DAY] {
        let modify = UserModify {
            expire: Some(expire.into()),
            ..UserModify::default()
        };
        client.modify_user_by_id(id, &modify).await.unwrap();
        w.sql(&format!(
            "UPDATE services SET expiration_time = {expire} WHERE code = {}",
            service.code
        ))
        .await;
        handle_service_expiration(&w.ctx).await.unwrap();
        check_low_volume(&w.ctx).await.unwrap();
        assert_eq!(row(w, user).await.code, service.code);
    }
    assert_eq!(live(client, &service).await.status, UserStatus::Expired);
    let (expire, _) = extend_time(&w.ctx, upgrade(&row(w, user).await), 3)
        .await
        .unwrap()
        .unwrap();
    let reopened = live(client, &service).await;
    assert_eq!(
        (reopened.status, expiry(&reopened)),
        (UserStatus::Active, Some(expire))
    );

    let long_ago = now_secs() - 90 * DAY;
    let modify = UserModify {
        expire: Some(long_ago.into()),
        ..UserModify::default()
    };
    client.modify_user_by_id(id, &modify).await.unwrap();
    w.sql(&format!(
        "UPDATE services SET expiration_time = {long_ago} WHERE code = {}",
        service.code
    ))
    .await;
    handle_service_expiration(&w.ctx).await.unwrap();
    assert!(w.services(user).await.is_empty());
    assert!(client.get_user_by_id(id).await.unwrap_err().is_not_found());
}

#[test]
fn services_are_sold_and_managed_on_nx() {
    check_services(PanelType::Nx);
}

#[test]
fn services_are_sold_and_managed_on_xui() {
    check_services(PanelType::Xui);
}

fn check_services(kind: PanelType) {
    run(|w| async move {
        let Some(panel) = live_panel(w, kind).await else {
            return;
        };
        w.sql("DELETE FROM services").await;
        let client = panel_client(&panel);
        assert!(client.missing_permissions().await.unwrap().is_empty());
        assert!(!client.list_groups().await.unwrap().is_empty());
        println!(
            "nodes: {:?}",
            fetch_node_names(&w.ctx, &panel).await.unwrap().len()
        );
        let stats = client.get_system_stats(None).await.unwrap();
        println!("panel {}: {} users", stats.version, stats.total_user);

        let user = w.user(PRICE * 10).await;
        sell_and_manage(w, &panel, &client, user).await;

        let user = w.user(0).await;
        w.sql(&format!(
            "UPDATE panels SET test_settings = '{{\"enabled\": true, \"volume_gb\": 1, \"duration_days\": 1}}' \
             WHERE code = {CODE}"
        ))
        .await;
        w.set(json!({"bot_mode": true, "test_mode": true, "test_phone_verify": false}))
            .await;
        let trial = free_trial::claim(&w.ctx, user, CODE).await;
        let trial = trial.map_err(|_| "the trial was refused").unwrap();
        assert_eq!(trial.user.data_limit, Some(GB));
        client.remove_user_by_id(trial.user.id).await.unwrap();

        if let Ok(id) = std::env::var("TEST_NX_USED_USER") {
            let id = id.parse().unwrap();
            let (days, by_node, _) = fetch_usage_chart_series(&panel, id, 30).await.unwrap();
            println!("usage: {} days, nodes {:?}", days.len(), by_node.keys());
            assert!(!days.is_empty());
        }
        w.sql("DELETE FROM services").await;
        w.sql(&format!("DELETE FROM panels WHERE code = {CODE}")).await;
    });
}

async fn set_telegram_id(client: &PanelClient, kind: PanelType, user_id: i64, telegram_id: &str) {
    if kind == PanelType::Xui {
        client
            .set_owner(user_id, telegram_id.parse().unwrap_or(0))
            .await
            .unwrap();
        return;
    }
    let (url, token) = access(kind).unwrap();
    let answer = pgb_panel::shared_http_client()
        .unwrap()
        .patch(format!("{}/api/v1/users/{user_id}", url.trim_end_matches('/')))
        .bearer_auth(token)
        .json(&json!({ "contact": { "telegram_id": telegram_id } }))
        .send()
        .await
        .unwrap();
    assert!(answer.status().is_success(), "{}", answer.status());
}

async fn names(w: &World, user: i64) -> Vec<String> {
    let mut names: Vec<String> = w.services(user).await.into_iter().map(|s| s.username).collect();
    names.sort();
    names
}

async fn fresh(w: &World) -> Panels {
    panels::get_panel_by_code(w.db(), CODE).await.unwrap().unwrap()
}

async fn check_config_import(w: &World, client: &PanelClient, kind: PanelType, made: &mut Vec<i64>) {
    let [ali, sara, later] = [w.user(0).await, w.user(0).await, w.id()];
    let run = now_secs();
    let mut ids = Vec::new();
    for (index, telegram_id) in [
        ali.to_string(),
        ali.to_string(),
        sara.to_string(),
        later.to_string(),
        format!("@{ali}"),
        format!("id{sara}"),
        String::new(),
        sara.to_string(),
    ]
    .iter()
    .enumerate()
    {
        let expire = if index == 7 { run - 30 * DAY } else { run + 9 * DAY };
        let user = UserCreate {
            username: format!("bot-import-{run}-{index}"),
            data_limit: Some(GB),
            expire: Some(expire.into()),
            ..UserCreate::default()
        };
        let id = client.add_user(&user).await.unwrap().id;
        made.push(id);
        ids.push(id);
        if !telegram_id.is_empty() {
            set_telegram_id(client, kind, id, telegram_id).await;
        }
    }
    let name = |index: usize| format!("bot-import-{run}-{index}");

    let view = config_import::view(&w.ctx, &fresh(w).await, 0, 100)
        .await
        .unwrap();
    let mine: Vec<(String, i64)> = view
        .rows
        .iter()
        .map(|row| (row.config.username.clone(), row.config.telegram_id))
        .filter(|(username, _)| username.starts_with("bot-import-"))
        .collect();
    let expected = [(0, ali), (1, ali), (2, sara), (3, later)].map(|(index, id)| (name(index), id));
    assert_eq!(mine, expected);
    assert!(!view.enabled);
    println!("import report: {:?}", view.report);
    assert_eq!(view.report.bad_id.contains(&name(4)), kind == PanelType::Nx);
    assert!(view.report.expired >= 1 && view.report.without_id >= 1);

    config_import::import_approved_configs(&w.ctx).await.unwrap();
    assert!(names(w, ali).await.is_empty());

    let owned = UserCreate::new(format!("bot-import-{run}-owned"));
    let owned = client.add_user_for(ali, &owned).await.unwrap().id;
    made.push(owned);
    let contact = client.get_contact(owned).await.unwrap();
    assert_eq!(contact.telegram_id, Some(ali.to_string()));
    let moved = client.set_owner(owned, sara).await.unwrap();
    assert_eq!(moved.note, Some(sara.to_string()));
    let contact = client.get_contact(owned).await.unwrap();
    assert_eq!(contact.telegram_id, Some(sara.to_string()));
    client.remove_user_by_id(owned).await.unwrap();
    made.pop();

    let not_shown = view
        .rows
        .iter()
        .find(|row| row.config.username == name(2))
        .unwrap();
    let last_shown = not_shown.config.id - 1;
    config_import::approve(&w.ctx, &fresh(w).await, last_shown)
        .await
        .unwrap();
    assert!(import_enabled(&fresh(w).await));
    assert_eq!(names(w, ali).await, [name(0), name(1)]);
    assert!(names(w, sara).await.is_empty());
    let service = w
        .services(ali)
        .await
        .into_iter()
        .find(|s| s.username == name(0))
        .unwrap();
    assert_eq!(
        (service.panel_userid, service.in_panel),
        (Some(ids[0]), Some(CODE))
    );
    assert_eq!(
        (service.package_size, service.expiration_time),
        (Some(GB), Some(run + 9 * DAY))
    );

    set_telegram_id(client, kind, ids[2], &ali.to_string()).await;
    w.sql("UPDATE pending_configs SET approved = 1").await;
    config_import::import_approved_configs(&w.ctx).await.unwrap();
    assert!(names(w, sara).await.is_empty());
    assert_eq!(names(w, ali).await.len(), 2);
    assert!(w.services(later).await.is_empty());

    w.sql(&format!("INSERT INTO user (id, amount) VALUES ({later}, 0)"))
        .await;
    config_import::import_approved_configs(&w.ctx).await.unwrap();
    config_import::import_approved_configs(&w.ctx).await.unwrap();
    assert_eq!(names(w, later).await, [name(3)]);

    set_telegram_id(client, kind, ids[0], &sara.to_string()).await;
    config_import::find_new_configs(&w.ctx).await.unwrap();
    let view = config_import::view(&w.ctx, &fresh(w).await, 0, 100)
        .await
        .unwrap();
    assert!(view.report.other_owner.contains(&name(0)));
    let found = view
        .rows
        .iter()
        .find(|row| row.config.username == name(2))
        .unwrap();
    assert_eq!((found.config.telegram_id, found.config.approved), (ali, false));
    config_import::import_approved_configs(&w.ctx).await.unwrap();
    assert_eq!(names(w, ali).await, [name(0), name(1)]);
    assert!(names(w, sara).await.is_empty());

    config_import::stop(&w.ctx, CODE).await.unwrap();
    assert!(!import_enabled(&fresh(w).await));
    let pending = "SELECT COUNT(*) FROM pending_configs";
    let left: i64 = sqlx::query_scalar(pending)
        .fetch_one(w.db().pool())
        .await
        .unwrap();
    assert_eq!(left, 0);

    config_import::approve(&w.ctx, &fresh(w).await, 0).await.unwrap();
    let started = now_secs() - (config_import::MAX_DAYS + 1) * DAY;
    w.sql(&format!(
        "UPDATE panels SET feature_settings = '{{\"config_import\": {{\"started_at\": {started}}}}}' \
         WHERE code = {CODE}"
    ))
    .await;
    config_import::find_new_configs(&w.ctx).await.unwrap();
    assert!(!import_enabled(&fresh(w).await));
}

#[test]
fn old_configs_only_go_to_their_owner_on_nx() {
    check_old_configs(PanelType::Nx);
}

#[test]
fn old_configs_only_go_to_their_owner_on_xui() {
    check_old_configs(PanelType::Xui);
}

fn check_old_configs(kind: PanelType) {
    run(|w| async move {
        if live_panel(w, kind).await.is_none() {
            return;
        }
        let client = panel_client(&fresh(w).await);
        let mut made = Vec::new();
        let outcome = AssertUnwindSafe(check_config_import(w, &client, kind, &mut made))
            .catch_unwind()
            .await;
        for id in made {
            client.remove_user_by_id(id).await.unwrap();
        }
        w.sql("DELETE FROM services").await;
        w.sql("DELETE FROM pending_configs").await;
        w.sql(&format!("DELETE FROM panels WHERE code = {CODE}")).await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    });
}
