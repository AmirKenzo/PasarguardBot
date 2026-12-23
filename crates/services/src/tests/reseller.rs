use futures_util::future::join_all;
use pgb_core::time::now_secs;
use pgb_domain::models::ResellerAccount;
use pgb_domain::repo::{reseller_accounts, reseller_plans};
use serde_json::{Value, json};

use super::{Fault, World, entry, run};
use crate::billing::reseller_purchase::{ResellerPurchase, create_reseller_purchase_for_user};
use crate::panels::load_panel;
use crate::reseller::addons::{AddonOrder, buy_addon};
use crate::reseller::billing::run_reseller_billing;
use crate::reseller::renewal::renew_reseller_account;

const PRICE: i64 = 1000;
const GB: i64 = 1 << 30;

async fn plan(w: &World, mode: &str, duration: i64) -> i64 {
    let id = w.id();
    let data_limit = if mode == "fixed" { 10 * GB } else { 0 };
    w.sql(&format!(
        "INSERT INTO reseller_plans (id, panel_code, pricing_mode, price, unit_price, min_volume, max_volume, \
         volume_step, data_limit, max_users, duration, role_id, enable, addon_gb_price) \
         VALUES ({id}, 1, '{mode}', {PRICE}, 100, 0, 0, 0, {data_limit}, 5, {duration}, 3, 1, 50)"
    ))
    .await;
    id
}

fn order(user_id: i64, amount: i64, plan_id: i64, username: &str) -> ResellerPurchase {
    ResellerPurchase {
        user_id,
        amount,
        reseller_plan_id: json!(plan_id),
        reseller_panel_code: json!(1),
        reseller_username: username.into(),
        reseller_volume: Value::Null,
        discount_code: None,
    }
}

async fn accounts(w: &World, user_id: i64) -> Vec<ResellerAccount> {
    let sql = format!("SELECT code FROM reseller_accounts WHERE telegram_id = {user_id}");
    let codes: Vec<i64> = sqlx::query_scalar(&sql).fetch_all(w.db().pool()).await.unwrap();
    let mut found = Vec::new();
    for code in codes {
        found.push(reseller_accounts::get_account(w.db(), code).await.unwrap());
    }
    found
}

async fn bought(w: &World, mode: &str, duration: i64, amount: i64, left: i64, name: &str) -> ResellerAccount {
    let user = w.user(amount + left).await;
    let plan = plan(w, mode, duration).await;
    let (ok, error) = create_reseller_purchase_for_user(&w.ctx, order(user, amount, plan, name))
        .await
        .unwrap();
    assert!(ok, "{error}");
    accounts(w, user).await.remove(0)
}

fn assert_admins_changed_by_id(w: &World) {
    let state = w.panel.state();
    let named = state
        .calls
        .iter()
        .find(|call| call.contains("/api/admin/by-username/"));
    assert_eq!(named, None);
}

#[test]
fn purchase_saves_the_panel_id_and_the_expiry() {
    run(|w| async move {
        for (duration, name) in [(0, "agentforever"), (30, "agentmonth")] {
            let account = bought(w, "fixed", duration, PRICE, 0, name).await;
            let admin = w.panel.admin(name).unwrap();
            assert_eq!(account.panel_admin_id, admin["id"].as_i64());
            assert_eq!(admin["note"], account.telegram_id.to_string());
            assert_eq!(account.expiration_time.is_none(), duration == 0);
            let now = account.createtime.unwrap();
            let state = format!(
                "{{\"started_at\": {now}, \"last_billed_at\": {now}, \"setup_fee\": {PRICE}, \"total_billed\": 0}}"
            );
            assert_eq!(account.billing_state, Some(state));
            assert_eq!(
                w.ledger(account.telegram_id).await,
                [entry(-PRICE, "reseller_purchase")]
            );
        }
    });
}

#[test]
fn failed_purchase_is_refunded_and_leaves_no_admin() {
    run(|w| async move {
        for (fault, name) in [
            (Some(Fault::Status(500)), "agentrefused"),
            (Some(Fault::Unreached), "agentunreached"),
            (Some(Fault::AnswerLost), "agentlost"),
            (None, "badinsert_agent"),
        ] {
            w.panel.reset();
            if let Some(fault) = fault {
                w.panel.fail("POST /api/admin", fault);
            }
            let user = w.user(PRICE).await;
            let code = w.discount(10, 5).await;
            let mut order = order(user, PRICE, plan(w, "fixed", 30).await, name);
            order.discount_code = Some(code.clone());
            let result = create_reseller_purchase_for_user(&w.ctx, order).await;
            assert!(!matches!(result, Ok((true, _))), "{name}");
            assert_eq!(w.balance(user).await, PRICE, "{name}");
            let expected = [entry(-PRICE, "reseller_purchase"), entry(PRICE, "refund")];
            assert_eq!(w.ledger(user).await, expected, "{name}");
            assert_eq!(w.discount_uses(&code).await, 0, "{name}");
            assert!(accounts(w, user).await.is_empty(), "{name}");
            assert!(w.panel.admin(name).is_none(), "{name}");
            assert_admins_changed_by_id(w);
        }
    });
}

#[test]
fn renewal_and_addon_change_the_admin_by_id_or_are_refunded() {
    run(|w| async move {
        let account = bought(w, "fixed", 30, PRICE, 3 * PRICE, "agentrenew").await;
        let user = account.telegram_id;
        let plan_id = account.plan_id.unwrap();
        // The admin was renamed on the panel; the account still finds it by its id.
        w.panel
            .state()
            .admins
            .get_mut(&account.panel_admin_id.unwrap())
            .unwrap()["username"] = json!("moved");

        let renew = || renew_reseller_account(&w.ctx, account.code, plan_id, user, None, None);
        assert!(renew().await.unwrap().0);
        assert_eq!(w.panel.admin("moved").unwrap()["data_limit"], 20 * GB);
        let renewed = accounts(w, user).await.remove(0);
        let added = renewed.expiration_time.unwrap() - account.expiration_time.unwrap();
        assert_eq!(added, 30 * 86_400);

        let plan = reseller_plans::get_plan(w.db(), plan_id).await;
        let addon = || async {
            let mut panel = load_panel(&w.ctx, 1).await.unwrap();
            let order = AddonOrder {
                addon: "extra_volume",
                quantity: 2,
                telegram_id: user,
                actor_id: None,
                source: "test",
            };
            buy_addon(&w.ctx, &renewed, panel.as_mut(), plan.as_ref(), order)
                .await
                .unwrap()
                .0
        };
        assert!(addon().await);
        assert_eq!(w.panel.admin("moved").unwrap()["data_limit"], 22 * GB);

        w.panel.fail("PUT /api/admin", Fault::Status(500));
        assert!(!renew().await.unwrap().0);
        assert!(!addon().await);
        assert_eq!(w.balance(user).await, 2 * PRICE - 100);
        let expected = [
            entry(-PRICE, "reseller_purchase"),
            entry(-PRICE, "reseller_renew"),
            entry(-100, "reseller_addon"),
            entry(-PRICE, "reseller_renew"),
            entry(PRICE, "refund"),
            entry(-100, "reseller_addon"),
            entry(100, "refund"),
        ];
        assert_eq!(w.ledger(user).await, expected);
        assert_admins_changed_by_id(w);

        w.panel.reset_faults();
        w.panel.fail("PUT /api/admin", Fault::AnswerLost);
        assert!(addon().await);
        assert_eq!(w.panel.admin("moved").unwrap()["data_limit"], 24 * GB);
        assert!(renew().await.unwrap().0);
        assert_eq!(w.panel.admin("moved").unwrap()["data_limit"], 34 * GB);
        assert_eq!(w.balance(user).await, PRICE - 200);
    });
}

#[test]
fn usage_is_billed_once_and_only_while_the_sale_is_on() {
    run(|w| async move {
        let account = bought(w, "usage", 0, 0, PRICE, "agentusage").await;
        let user = account.telegram_id;
        let admin_id = account.panel_admin_id.unwrap();
        w.panel.state().admins.get_mut(&admin_id).unwrap()["used_traffic"] = json!(3 * GB);

        w.set(json!({"reseller_sale_mode": false})).await;
        run_reseller_billing(&w.ctx).await.unwrap();
        assert_eq!(w.balance(user).await, PRICE);

        w.set(json!({"reseller_sale_mode": true})).await;
        for result in join_all((0..4).map(|_| run_reseller_billing(&w.ctx))).await {
            result.unwrap();
        }
        assert_eq!(w.balance(user).await, PRICE - 300);
        let billed: Vec<_> = w
            .ledger(user)
            .await
            .into_iter()
            .filter(|(delta, _)| *delta != 0)
            .collect();
        assert_eq!(billed, [entry(-300, "reseller_billing")]);
        assert_admins_changed_by_id(w);
    });
}

#[test]
fn hours_are_billed_once() {
    run(|w| async move {
        let account = bought(w, "hourly", 0, 0, PRICE, "agenthourly").await;
        let user = account.telegram_id;
        let since = now_secs() - 6 * 3600;
        w.sql(&format!(
            "UPDATE reseller_accounts SET billing_state = '{{\"last_billed_at\": {since}}}' WHERE code = {}",
            account.code
        ))
        .await;
        for result in join_all((0..4).map(|_| run_reseller_billing(&w.ctx))).await {
            result.unwrap();
        }
        let billed: Vec<_> = w
            .ledger(user)
            .await
            .into_iter()
            .filter(|(delta, _)| *delta != 0)
            .collect();
        assert_eq!(billed, [entry(-600, "reseller_billing")]);
        let state = accounts(w, user).await.remove(0).billing_state;
        let state = reseller_accounts::load_billing_state(state.as_deref());
        assert_eq!(state["total_billed"], 600);
        assert_eq!(state["last_billed_at"], since + 6 * 3600);
    });
}
