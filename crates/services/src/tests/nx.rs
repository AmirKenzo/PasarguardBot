// Runs on a real NX panel: also needs `TEST_NX_PANEL_URL` and `TEST_NX_PANEL_TOKEN`.

use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::bot_reseller::GB;
use pgb_domain::repo::panels;
use pgb_panel::enums::UserStatus;
use pgb_panel::models::{ProxyTable, UserModify, UserResponse};
use pgb_panel::{PanelClient, PanelType};
use serde_json::{Value, json};

use super::{World, run};
use crate::billing::panel_tools::panel_client;
use crate::billing::upgrade::{Upgrade, add_volume, extend_time};
use crate::billing::vpn_purchase::{VpnPurchase, create_vpn_purchase_for_user};
use crate::billing::vpn_renew::{VpnRenew, create_vpn_renew_for_user};
use crate::lifecycle::expiration::handle_service_expiration;
use crate::lifecycle::low_volume::check_low_volume;
use crate::panels::free_trial;
use crate::panels::nodes::fetch_node_names;
use crate::webapp::config_links::fetch_service_config_links;
use crate::webapp::usage_chart::fetch_usage_chart_series;

const PRICE: i64 = 1000;
const DAY: i64 = 86_400;
const CODE: i64 = 2;

async fn nx_panel(w: &World) -> Option<Panels> {
    let vars = ["TEST_NX_PANEL_URL", "TEST_NX_PANEL_TOKEN"].map(std::env::var);
    let [Ok(url), Ok(token)] = vars else {
        eprintln!("skipped: TEST_NX_PANEL_URL and TEST_NX_PANEL_TOKEN are not set");
        return None;
    };
    let panel = panels::add_panel(
        w.db(),
        CODE,
        "nx",
        Some(true),
        url.trim_end_matches('/'),
        "-",
        "",
        &token,
        None,
        None,
        None,
        "api_key",
        PanelType::Nx,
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
    run(|w| async move {
        let Some(panel) = nx_panel(w).await else {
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
