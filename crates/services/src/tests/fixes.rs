use std::collections::{HashMap, HashSet};

use futures_util::future::{join, join_all};
use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, ResellerAccount, Service};
use pgb_domain::repo::bot_reseller::{self as bot_resellers, GB, UsageReading};
use pgb_domain::repo::services::{ServiceLookup, get_service};
use pgb_domain::repo::{
    auto_card, ir_gateway_payments, panels, plans, reseller_accounts, stars_transactions, tonpays_invoices,
    trial_records,
};
use serde_json::{Value, json};

use super::{Fault, World, entry, run};
use crate::billing::renewal::{PanelUsage, execute_paid_service_renewal};
use crate::billing::upgrade::{Upgrade, add_volume, extend_time};
use crate::billing::vpn_purchase::{VpnPurchase, create_vpn_purchase_for_user};
use crate::lifecycle::expiration::{cleanup_expired_services, handle_service_expiration};
use crate::lifecycle::low_volume::check_low_volume;
use crate::panels::bulk_increase::run_bulk_increase;
use crate::panels::free_trial;
use crate::panels::load_panel;
use crate::payments::ir_gateways::check_payments;
use crate::payments::tonpays::refresh_invoice;
use crate::reseller::addons::{AddonOrder, buy_addon};
use crate::reseller::billing::{Expiry, expire_account, purge_account};
use crate::reseller::renewal::renew_reseller_account;
use crate::users::locks::{acquire_user_lock, release_user_lock, with_reseller_account_lock};
use crate::webapp::purchase::{PurchaseRequest, confirm_purchase};
use crate::webapp::user_message;

const PRICE: i64 = 1000;
const DAY: i64 = 86_400;

async fn panel(w: &World) -> Panels {
    panels::get_panel_by_code(w.db(), 1).await.unwrap().unwrap()
}

async fn service(w: &World, code: i64) -> Option<Service> {
    match get_service(w.db(), code).await {
        ServiceLookup::Found(service) => Some(*service),
        _ => None,
    }
}

/// A service and its panel user, with their own expiry each; 0 is no expiry and no volume limit.
async fn delivered(w: &World, user: i64, saved_expiry: i64, expiry: i64, limit: i64) -> (i64, i64) {
    let (code, panel_id) = (w.id(), w.id());
    w.panel.state().users.insert(
        panel_id,
        json!({
            "id": panel_id, "username": format!("svc{code}"), "status": "active", "used_traffic": GB,
            "created_at": "2026-01-01T00:00:00Z", "subscription_url": "/sub",
            "data_limit": limit, "expire": (expiry != 0).then_some(expiry),
        }),
    );
    let saved_expiry = if saved_expiry == 0 {
        "NULL".to_string()
    } else {
        saved_expiry.to_string()
    };
    w.sql(&format!(
        "INSERT INTO services (code, username, enable, in_panel, panel_userid, id, package_size, \
         expiration_time, warning, low_volume_notified, expire_notified, data_limit_reset_strategy, \
         ip_limit, is_test) VALUES ({code}, 'svc{code}', 1, 1, {panel_id}, {user}, {limit}, \
         {saved_expiry}, 1, 0, 1, 'no_reset', 0, 0)"
    ))
    .await;
    (code, panel_id)
}

fn on_panel(w: &World, panel_id: i64) -> Option<Value> {
    w.panel.state().users.get(&panel_id).cloned()
}

fn is_near(value: i64, expected: i64) -> bool {
    (value - expected).abs() < 60
}

async fn clean_up(w: &World) -> u64 {
    cleanup_expired_services(&w.ctx, &[1], now_secs(), &mut HashSet::new())
        .await
        .unwrap()
}

#[test]
fn cleanup_deletes_only_what_really_expired() {
    run(|w| async move {
        w.sql("DELETE FROM services").await;
        let user = w.user(0).await;
        let (long_ago, later) = (now_secs() - 60 * DAY, now_secs() + 9 * DAY);
        let (endless, endless_id) = delivered(w, user, long_ago, 0, GB).await;
        let (renewed, renewed_id) = delivered(w, user, long_ago, later, GB).await;
        let (expired, expired_id) = delivered(w, user, long_ago, long_ago, GB).await;
        let (gone, gone_id) = delivered(w, user, long_ago, long_ago, GB).await;
        w.panel.state().users.remove(&gone_id);

        for fault in [Fault::Status(500), Fault::Status(401), Fault::Unreached] {
            w.panel.fail("GET /api/user/", fault);
            assert_eq!(clean_up(w).await, 0);
            w.panel.reset_faults();
        }
        w.panel.fail("DELETE /api/user/", Fault::Status(500));
        assert_eq!(clean_up(w).await, 1);
        assert!(service(w, gone).await.is_none());
        assert!(service(w, expired).await.is_some());
        w.panel.reset_faults();
        assert_eq!(clean_up(w).await, 1);
        assert!(service(w, expired).await.is_none());
        assert!(on_panel(w, expired_id).is_none());

        for (code, panel_id, expiry) in [(endless, endless_id, None), (renewed, renewed_id, Some(later))] {
            let row = service(w, code).await.unwrap();
            assert_eq!(row.expiration_time, expiry);
            assert_eq!((row.warning, row.expire_notified), (0, false));
            assert!(on_panel(w, panel_id).is_some());
        }
        w.sql("DELETE FROM services").await;
    });
}

/// A free trial with its record; `expiry` is saved in the bot and on the panel.
async fn trial(w: &World, user: i64, expiry: i64, limit: i64) -> (i64, i64) {
    let (code, panel_id) = delivered(w, user, expiry, expiry, limit).await;
    w.sql(&format!(
        "UPDATE services SET is_test = 1, warning = 0, expire_notified = 0 WHERE code = {code}"
    ))
    .await;
    w.sql(&format!(
        "INSERT INTO trial_records (service_code, user_id, panel_code, data_limit, started_at) \
         VALUES ({code}, {user}, 1, {limit}, {})",
        now_secs() - DAY
    ))
    .await;
    (code, panel_id)
}

async fn trial_end(w: &World, code: i64) -> (Option<String>, Option<i64>) {
    let record = trial_records::get(w.db(), code).await.unwrap().unwrap();
    assert_eq!(record.ended_at.is_some(), record.ended_by.is_some());
    (record.ended_by, record.used_bytes)
}

#[test]
fn a_new_trial_gets_a_record() {
    run(|w| async move {
        w.sql("DELETE FROM services").await;
        w.sql(
            "UPDATE panels SET test_settings = '{\"enabled\": true, \"volume_gb\": 1, \"duration_days\": 1}' \
             WHERE code = 1",
        )
        .await;
        w.set(json!({"bot_mode": true, "test_mode": true, "test_phone_verify": false}))
            .await;
        let user = w.user(0).await;
        let trial = free_trial::claim(&w.ctx, user, 1).await;
        let trial = trial.map_err(|_| "the trial was refused").unwrap();
        let record = trial_records::get(w.db(), trial.code).await.unwrap().unwrap();
        assert_eq!(
            (record.user_id, record.panel_code, record.data_limit),
            (user, Some(1), Some(GB))
        );
        assert!(is_near(record.started_at, now_secs()));
        assert_eq!((record.ended_at, record.used_bytes), (None, None));
        w.sql("UPDATE panels SET test_settings = '{}' WHERE code = 1")
            .await;
        w.sql("DELETE FROM services").await;
    });
}

#[test]
fn trial_out_of_data_stays_listed_and_tells_its_owner_once() {
    run(|w| async move {
        w.sql("DELETE FROM services").await;
        let user = w.user(0).await;
        let (code, panel_id) = trial(w, user, now_secs() + DAY, GB).await;
        w.ctx.tg.keep_sent(true);
        check_low_volume(&w.ctx).await.unwrap();
        check_low_volume(&w.ctx).await.unwrap();
        handle_service_expiration(&w.ctx).await.unwrap();

        let sent = w.ctx.tg.keep_sent(false);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, user);
        assert!(sent[0].1.contains("حجم تست رایگان شما تمام شد"));
        assert!(sent[0].1.contains(&format!("svc{code}")));
        assert!(service(w, code).await.is_some());
        assert!(on_panel(w, panel_id).is_some());
        assert_eq!(trial_end(w, code).await, (Some("data".into()), Some(GB)));
        w.sql("DELETE FROM services").await;
    });
}

#[test]
fn trial_out_of_time_tells_its_owner_and_goes_after_the_grace_days() {
    run(|w| async move {
        w.sql("DELETE FROM services").await;
        let user = w.user(0).await;
        let (code, panel_id) = trial(w, user, now_secs() - 60, 5 * GB).await;
        let (running, _) = trial(w, user, now_secs() + 9 * DAY, 5 * GB).await;
        w.ctx.tg.keep_sent(true);
        handle_service_expiration(&w.ctx).await.unwrap();
        handle_service_expiration(&w.ctx).await.unwrap();

        let sent = w.ctx.tg.keep_sent(true);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, user);
        assert!(sent[0].1.contains("زمان تست رایگان شما تمام شد"));
        assert!(service(w, code).await.is_some());
        assert!(on_panel(w, panel_id).is_some());
        assert_eq!(trial_end(w, code).await, (Some("time".into()), None));

        let long_ago = now_secs() - 60 * DAY;
        w.sql(&format!(
            "UPDATE services SET expiration_time = {long_ago} WHERE code = {code}"
        ))
        .await;
        w.panel.state().users.get_mut(&panel_id).unwrap()["expire"] = json!(long_ago);
        handle_service_expiration(&w.ctx).await.unwrap();
        let sent = w.ctx.tg.keep_sent(false);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].1.contains("از لیست سرویس‌ها حذف شد"));
        assert!(service(w, code).await.is_none());
        assert!(on_panel(w, panel_id).is_none());
        assert_eq!(trial_end(w, code).await, (Some("time".into()), Some(GB)));

        assert!(service(w, running).await.is_some());
        assert_eq!(trial_end(w, running).await, (None, None));
        w.sql("DELETE FROM services").await;
    });
}

#[test]
fn trial_notice_that_was_not_sent_is_tried_again() {
    run(|w| async move {
        w.sql("DELETE FROM services").await;
        let user = w.user(0).await;
        let (code, _) = trial(w, user, now_secs() - 60, 5 * GB).await;
        handle_service_expiration(&w.ctx).await.unwrap();
        assert_eq!(service(w, code).await.unwrap().warning, 0);
        assert_eq!(trial_end(w, code).await, (None, None));

        w.ctx.tg.keep_sent(true);
        handle_service_expiration(&w.ctx).await.unwrap();
        assert_eq!(w.ctx.tg.keep_sent(false).len(), 1);
        assert_eq!(service(w, code).await.unwrap().warning, 1);
        w.sql("DELETE FROM services").await;
    });
}

#[test]
fn bulk_increase_leaves_ended_trials_alone() {
    run(|w| async move {
        w.sql("DELETE FROM services").await;
        w.panel.state().bulk_owner = true;
        let (past, later) = (now_secs() - 60, now_secs() + 9 * DAY);
        let user = w.user(0).await;
        let (by_time, by_time_id) = trial(w, user, past, 5 * GB).await;
        let (by_data, by_data_id) = trial(w, user, later, GB).await;
        w.sql(&format!("UPDATE services SET warning = 1 WHERE code = {by_data}"))
            .await;
        let (running, running_id) = trial(w, user, later, 5 * GB).await;
        let (paid, _) = delivered(w, user, later, later, 5 * GB).await;
        let (state, _) = run_bulk_increase(&w.ctx, &[panel(w).await], Some("1"), Some("2"), "main", None)
            .await
            .unwrap();
        assert_eq!((state.success, state.processed), (2, 2));
        for (code, expiry) in [
            (by_time, past),
            (by_data, later),
            (running, later + 2 * DAY),
            (paid, later + 2 * DAY),
        ] {
            assert_eq!(service(w, code).await.unwrap().expiration_time, Some(expiry));
        }
        for (panel_id, expiry) in [
            (by_time_id, past),
            (by_data_id, later),
            (running_id, later + 2 * DAY),
        ] {
            assert_eq!(on_panel(w, panel_id).unwrap()["expire"], json!(expiry));
        }
        w.sql("DELETE FROM services").await;
    });
}

#[test]
fn cleanup_asks_a_silent_panel_once() {
    run(|w| async move {
        w.sql("DELETE FROM services").await;
        let user = w.user(0).await;
        let long_ago = now_secs() - 60 * DAY;
        for _ in 0..4 {
            delivered(w, user, long_ago, long_ago, GB).await;
        }
        for (fault, asked) in [
            (Fault::Unreached, 1),
            (Fault::Status(401), 1),
            (Fault::Status(500), 4),
        ] {
            w.panel.state().calls.clear();
            w.panel.fail("GET /api/user/", fault);
            assert_eq!(clean_up(w).await, 0);
            let mut calls = w.panel.state().calls.clone();
            calls.dedup();
            assert_eq!(calls.len(), asked);
            w.panel.reset_faults();
        }
        w.sql("DELETE FROM services").await;
    });
}

#[test]
fn bulk_increase_leaves_unlimited_services_alone() {
    run(|w| async move {
        for by_bulk in [false, true] {
            w.sql("DELETE FROM services").await;
            w.panel.state().bulk_owner = by_bulk;
            let later = now_secs() + 9 * DAY;
            let user = w.user(0).await;
            let (endless, endless_id) = delivered(w, user, 0, 0, 0).await;
            let (limited, limited_id) = delivered(w, user, later, later, 5 * GB).await;
            let (state, _) = run_bulk_increase(&w.ctx, &[panel(w).await], Some("1"), Some("2"), "main", None)
                .await
                .unwrap();
            assert_eq!((state.success, state.skipped, state.processed), (1, 1, 2));
            assert_eq!((state.total_volume_added, state.total_time_added), (GB, 2));

            let row = service(w, endless).await.unwrap();
            assert_eq!((row.expiration_time, row.package_size), (None, Some(0)));
            let user = on_panel(w, endless_id).unwrap();
            assert_eq!((&user["expire"], &user["data_limit"]), (&Value::Null, &json!(0)));
            let row = service(w, limited).await.unwrap();
            assert_eq!(
                (row.expiration_time, row.package_size),
                (Some(later + 2 * DAY), Some(6 * GB))
            );
            let user = on_panel(w, limited_id).unwrap();
            assert_eq!(
                (&user["expire"], &user["data_limit"]),
                (&json!(later + 2 * DAY), &json!(6 * GB))
            );
        }
        w.sql("DELETE FROM services").await;
    });
}

#[test]
fn failed_card_message_credits_when_it_is_sent_again() {
    run(|w| async move {
        let (user, amount) = (w.id(), w.id());
        auto_card::create(w.db(), w.id(), now_secs(), amount, PRICE, user, false, None)
            .await
            .unwrap();
        let credit = || auto_card::approve_and_credit(w.db(), amount, true, 10);
        assert!(credit().await.is_err());
        w.sql(&format!("INSERT INTO user (id, amount) VALUES ({user}, 5)"))
            .await;
        let credits = join_all((0..8).map(|_| credit())).await;
        let paid: Vec<_> = credits.into_iter().filter_map(|credit| credit.unwrap()).collect();
        assert_eq!(paid.len(), 1);
        assert_eq!((paid[0].bonus, paid[0].new_balance), (100, 1105));
        assert_eq!(w.ledger(user).await, [entry(1100, "topup_card")]);
        let sql = format!("SELECT amount, method, status FROM transactions WHERE user_id = {user}");
        let rows: Vec<(i64, String, String)> = sqlx::query_as(&sql).fetch_all(w.db().pool()).await.unwrap();
        assert_eq!(rows, [(PRICE, "auto".to_string(), "approved".to_string())]);
    });
}

#[test]
fn unverified_gateway_payment_stays_open_for_a_day() {
    run(|w| async move {
        w.sql("DELETE FROM ir_gateway_payments").await;
        let user = w.user(0).await;
        for (minutes, status) in [(31, "pending"), (25 * 60, "expired")] {
            let id = w.id();
            // No merchant is configured, so the provider cannot be asked.
            w.sql(&format!(
                "INSERT INTO ir_gateway_payments (id, gateway, order_id, authority, user_id, amount, \
                 status, created_at) VALUES ({id}, 'zarinpal', 'o{id}', 'a{id}', {user}, {PRICE}, 'pending', {})",
                now_secs() - minutes * 60
            ))
            .await;
            check_payments(&w.ctx).await.unwrap();
            let payment = ir_gateway_payments::get(w.db(), id).await.unwrap().unwrap();
            assert_eq!(payment.status, status);
        }
        w.sql("DELETE FROM ir_gateway_payments").await;
    });
}

#[test]
fn tonpays_invoice_stays_open_for_a_day_without_an_answer() {
    run(|w| async move {
        w.sql("DELETE FROM tonpays_invoices").await;
        let user = w.user(0).await;
        for (hours, status) in [(2, "pending"), (25, "expired")] {
            let id = w.id();
            // No API key is configured, so the provider cannot be asked.
            w.sql(&format!(
                "INSERT INTO tonpays_invoices (id, order_id, invoice_id, user_id, amount, status, created_at) \
                 VALUES ({id}, 'o{id}', 'i{id}', {user}, {PRICE}, 'pending', {})",
                now_secs() - hours * 3600
            ))
            .await;
            let invoice = tonpays_invoices::get(w.db(), id).await.unwrap().unwrap();
            assert_eq!(refresh_invoice(&w.ctx, invoice).await.unwrap().status, status);
        }
        w.sql("DELETE FROM tonpays_invoices").await;
    });
}

#[test]
fn paid_stars_invoice_is_credited_when_it_is_old() {
    run(|w| async move {
        for status in ["pending", "expired"] {
            let user = w.user(0).await;
            let invoice = stars_transactions::create(w.db(), user, PRICE, 10, status)
                .await
                .unwrap();
            w.sql(&format!(
                "UPDATE stars_transactions SET created_at = 1 WHERE id = {}",
                invoice.id
            ))
            .await;
            for is_first in [true, false] {
                let credited =
                    stars_transactions::approve_and_credit(w.db(), invoice.id, PRICE, now_secs()).await;
                assert_eq!(credited.unwrap().is_some(), is_first);
            }
            assert_eq!(w.ledger(user).await, [entry(PRICE, "topup_stars")]);
        }
    });
}

fn upgrade<'a>(user_id: i64, service: &'a Service, panel: &'a Panels) -> Upgrade<'a> {
    Upgrade {
        user_id,
        service,
        panel,
        price: PRICE,
    }
}

#[test]
fn extra_time_counts_from_now_on_an_expired_service() {
    run(|w| async move {
        let panel = panel(w).await;
        for (expiry, base) in [
            (now_secs() - 5 * DAY, now_secs()),
            (now_secs() + 5 * DAY, now_secs() + 5 * DAY),
        ] {
            let user = w.user(PRICE).await;
            let (code, panel_id) = delivered(w, user, expiry, expiry, GB).await;
            let service_row = service(w, code).await.unwrap();
            let done = extend_time(&w.ctx, upgrade(user, &service_row, &panel), 3).await;
            let (expire, balance) = done.unwrap().unwrap();
            assert!(is_near(expire, base + 3 * DAY));
            assert_eq!(balance, 0);
            assert_eq!(on_panel(w, panel_id).unwrap()["expire"], expire);
            let row = service(w, code).await.unwrap();
            assert_eq!((row.expiration_time, row.warning), (Some(expire), 0));
        }
    });
}

#[test]
fn unlimited_services_are_refused_before_the_charge() {
    run(|w| async move {
        let panel = panel(w).await;
        let user = w.user(PRICE).await;
        let (code, _) = delivered(w, user, 0, 0, 0).await;
        let service = service(w, code).await.unwrap();
        let time = extend_time(&w.ctx, upgrade(user, &service, &panel), 3).await;
        let volume = add_volume(&w.ctx, upgrade(user, &service, &panel), GB).await;
        for refused in [time, volume] {
            assert!(user_message(&refused.unwrap_err()).is_some());
        }
        assert!(w.ledger(user).await.is_empty());
        assert_eq!(w.panel.count("PUT"), 0);
    });
}

#[test]
fn upgrade_is_refunded_only_when_it_is_not_on_the_panel() {
    run(|w| async move {
        let panel = panel(w).await;
        for (fault, is_applied) in [
            (Fault::AnswerLost, true),
            (Fault::Unreached, false),
            (Fault::Status(500), false),
        ] {
            w.panel.reset();
            let user = w.user(2 * PRICE).await;
            let later = now_secs() + DAY;
            let (code, panel_id) = delivered(w, user, later, later, 5 * GB).await;
            let row = service(w, code).await.unwrap();
            w.panel.fail("PUT /api/user", fault);
            let time = extend_time(&w.ctx, upgrade(user, &row, &panel), 1).await;
            let volume = add_volume(&w.ctx, upgrade(user, &row, &panel), GB).await;
            assert_eq!((time.is_ok(), volume.is_ok()), (is_applied, is_applied));
            assert_eq!(w.balance(user).await, if is_applied { 0 } else { 2 * PRICE });
            let limit = if is_applied { 6 * GB } else { 5 * GB };
            assert_eq!(on_panel(w, panel_id).unwrap()["data_limit"], limit);
            assert_eq!(service(w, code).await.unwrap().package_size, Some(limit));
        }
    });
}

#[test]
fn changes_of_one_service_run_one_after_another() {
    run(|w| async move {
        let panel = panel(w).await;
        let user = w.user(8 * PRICE).await;
        let later = now_secs() + DAY;
        let (code, panel_id) = delivered(w, user, later, later, GB).await;
        let row = service(w, code).await.unwrap();
        let volumes = join_all((0..4).map(|_| add_volume(&w.ctx, upgrade(user, &row, &panel), GB)));
        let times = join_all((0..4).map(|_| extend_time(&w.ctx, upgrade(user, &row, &panel), 1)));
        let (volumes, times) = join(volumes, times).await;
        assert!(
            volumes
                .into_iter()
                .chain(times)
                .all(|done| done.unwrap().is_some())
        );
        let changed = on_panel(w, panel_id).unwrap();
        assert_eq!(changed["data_limit"], 5 * GB);
        assert_eq!(changed["expire"], later + 4 * DAY);
    });
}

#[test]
fn only_the_owner_releases_a_lock() {
    run(|w| async move {
        let id = w.id();
        let take = || acquire_user_lock(&w.ctx, id, "test", Some(30));
        let stale = take().await.unwrap();
        assert!(take().await.is_none());
        let mut conn = w.ctx.app.redis.get().await.unwrap();
        let key = w.ctx.app.redis.key(&format!("lock:{id}:test"));
        redis::cmd("DEL")
            .arg(&key)
            .query_async::<()>(&mut conn)
            .await
            .unwrap();
        let owned = take().await.unwrap();
        release_user_lock(&w.ctx, stale).await;
        assert!(take().await.is_none());
        release_user_lock(&w.ctx, owned).await;
        assert!(take().await.is_some());
    });
}

#[test]
fn renewal_keeps_zero_volume_unlimited() {
    run(|w| async move {
        let panel = panel(w).await;
        for (before, storage, after) in [(5 * GB, 0, 0), (0, 10, 10 * GB), (0, 0, 0), (5 * GB, 10, 15 * GB)] {
            let user = w.user(PRICE).await;
            let later = now_secs() + DAY;
            let (code, panel_id) = delivered(w, user, later, later, before).await;
            let row = service(w, code).await.unwrap();
            let plan_id = w.plan(PRICE, storage, 30).await;
            let plan = plans::get_plan(w.db(), plan_id).await.unwrap();
            let usage = PanelUsage {
                data_limit: Some(before),
                used_traffic: Some(GB),
                expire: Some(later),
            };
            execute_paid_service_renewal(&w.ctx, &row, &panel, &plan, PRICE, &usage)
                .await
                .unwrap();
            let changed = on_panel(w, panel_id).unwrap();
            assert_eq!(changed["data_limit"], after);
            let renewed = service(w, code).await.unwrap();
            assert_eq!(renewed.package_size, Some(after));
            assert!(
                renewed
                    .period_start
                    .is_some_and(|start| is_near(start, now_secs()))
            );
            let was_reset = changed["used_traffic"] == 0;
            assert_eq!(was_reset, before == 0 && storage > 0, "{before} {storage}");
        }
    });
}

fn custom_order(user_id: i64, username: &str, price: i64) -> VpnPurchase {
    VpnPurchase {
        user_id,
        amount: PRICE,
        gig: json!(10),
        panel_code: json!(1),
        selected_plan_id: json!("custom"),
        username: username.into(),
        discount_code: None,
        custom_days: json!(30),
        custom_ip_limit: json!(0),
        custom_price: json!(price),
    }
}

#[test]
fn custom_plan_is_sold_at_the_price_of_its_panel() {
    run(|w| async move {
        let offer = |enabled: bool| {
            format!(
                "UPDATE panels SET feature_settings = '{{\"custom_buy\": {{\"enabled\": {enabled}, \
                 \"price_per_gb\": 70, \"price_per_day\": 10}}}}' WHERE code = 1"
            )
        };
        for (enabled, price, name, refusal) in [
            (true, 1000, "customright", ""),
            (true, 900, "customother", "custom_price_changed"),
            (false, 1000, "customoff", "custom_disabled"),
        ] {
            w.sql(&offer(enabled)).await;
            let user = w.user(PRICE).await;
            let (ok, reason) = create_vpn_purchase_for_user(&w.ctx, custom_order(user, name, price))
                .await
                .unwrap();
            assert_eq!((ok, reason.as_str()), (refusal.is_empty(), refusal));
            assert_eq!(w.panel.user(name).is_some(), ok);
            assert_eq!(w.balance(user).await, if ok { 0 } else { PRICE });
        }
        w.sql("UPDATE panels SET feature_settings = '{}' WHERE code = 1")
            .await;
    });
}

#[test]
fn web_purchase_sends_the_device_limit_of_the_plan() {
    run(|w| async move {
        for (limit, name, sent) in [(3, "weblimited", json!(3)), (0, "webopen", Value::Null)] {
            let user = w.user(PRICE).await;
            let plan_id = w.plan(PRICE, 10, 30).await;
            w.sql(&format!(
                "UPDATE plans SET ip_limit = {limit} WHERE id = {plan_id}"
            ))
            .await;
            let request = PurchaseRequest {
                user_id: user,
                panel_code: 1,
                plan_id,
                username: name,
                discount_code: None,
            };
            confirm_purchase(&w.ctx, &request).await.unwrap();
            let created = w.panel.user(name).unwrap();
            assert_eq!(created.get("hwid_limit").cloned().unwrap_or(Value::Null), sent);
        }
    });
}

#[test]
fn bot_reseller_usage_is_charged_from_the_baseline_it_was_read_with() {
    run(|w| async move {
        let telegram_id = w.user(100_000).await;
        let reseller = w.id();
        let now = now_secs();
        w.sql(&format!(
            "INSERT INTO bot_resellers (id, telegram_id, username_prefix, created_at) \
             VALUES ({reseller}, {telegram_id}, 'p', {now})"
        ))
        .await;
        let mut readings = HashMap::new();
        for (baseline, deleted) in [(0, "NULL"), (2 * GB, "NULL"), (0, "1")] {
            let id = w.id();
            w.sql(&format!(
                "INSERT INTO bot_reseller_users (id, reseller_id, service_id, panel_code, panel_user_id, \
                 username, display_name, baseline_bytes, created_at, deleted_at) \
                 VALUES ({id}, {reseller}, 7, 1, {id}, 'u{id}', 'u', {baseline}, {now}, {deleted})"
            ))
            .await;
            // All were read at baseline 0; the second one was charged and the third deleted since.
            let reading = UsageReading {
                counter: 3 * GB,
                baseline: 0,
            };
            readings.insert(id, reading);
        }
        let prices = HashMap::from([(7, 100.0)]);
        let charge = || bot_resellers::apply_usage(w.db(), reseller, &readings, &prices, None);
        let first = charge().await;
        assert_eq!((first.ok, first.charged, first.skipped), (true, 300, 2));
        let again = charge().await;
        assert_eq!((again.ok, again.charged, again.skipped), (true, 0, 3));
        assert_eq!(w.balance(telegram_id).await, 100_000 - 300);
    });
}

async fn reseller(w: &World, expiration: i64, status: &str) -> ResellerAccount {
    let (code, admin_id, user) = (w.id(), w.id(), w.user(0).await);
    w.panel.state().admins.insert(
        admin_id,
        json!({
            "id": admin_id, "username": format!("agent{code}"), "is_disabled": false,
            "is_limited": false, "used_traffic": 0, "status": "active",
        }),
    );
    w.sql(&format!(
        "INSERT INTO reseller_accounts (code, telegram_id, panel_code, username, password_encrypted, pricing_mode, \
         status, panel_admin_id, expiration_time, createtime) \
         VALUES ({code}, {user}, 1, 'agent{code}', '', 'fixed', '{status}', {admin_id}, {expiration}, 1)"
    ))
    .await;
    reseller_accounts::get_account(w.db(), code).await.unwrap()
}

#[test]
fn reseller_renewed_during_the_billing_run_keeps_its_admin() {
    run(|w| async move {
        let now = now_secs();
        let stale = reseller(w, now - DAY, "active").await;
        let admin_status = |account: &ResellerAccount| {
            w.panel
                .admin(&account.username)
                .map(|admin| admin["status"].clone())
        };
        assert_eq!(
            expire_account(&w.ctx, now, &stale).await.unwrap(),
            Expiry::Expired
        );
        assert_eq!(admin_status(&stale), Some(json!("disabled")));

        let mut renewed = reseller(w, now + DAY, "active").await;
        renewed.expiration_time = Some(now - DAY);
        assert_eq!(
            expire_account(&w.ctx, now, &renewed).await.unwrap(),
            Expiry::Renewed
        );
        assert_eq!(admin_status(&renewed), Some(json!("active")));
        assert_eq!(w.panel.count("PUT /api/admin"), 1);

        let extended = reseller(w, now - DAY, "active").await;
        w.panel.fail("PUT /api/admin", Fault::Slow);
        let extend = async {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            let sql = format!(
                "UPDATE reseller_accounts SET expiration_time = {} WHERE code = {}",
                now + DAY,
                extended.code
            );
            w.sql(&sql).await
        };
        let (expiry, _) = join(expire_account(&w.ctx, now, &extended), extend).await;
        assert_eq!(expiry.unwrap(), Expiry::Renewed);
        assert_eq!(admin_status(&extended), Some(json!("active")));
        assert_eq!(w.panel.count("PUT /api/admin"), 3);
        w.panel.reset_faults();

        renewed.status = "expired".into();
        assert_eq!(purge_account(&w.ctx, now, &renewed).await.unwrap(), None);
        assert!(admin_status(&renewed).is_some());
        let purged = purge_account(&w.ctx, now, &stale).await.unwrap();
        assert_eq!(purged, Some((0, true)));
        assert!(admin_status(&stale).is_none());

        let gone = reseller(w, now - DAY, "expired").await;
        w.panel.state().admins.clear();
        w.panel.fail("DELETE /api/admin/by-id/", Fault::Status(404));
        let kept = purge_account(&w.ctx, now, &gone).await.unwrap();
        assert_eq!(kept, Some((0, false)));
        w.panel.reset_faults();
        let purged = purge_account(&w.ctx, now, &gone).await.unwrap();
        assert_eq!(purged, Some((0, true)));
    });
}

#[test]
fn reseller_changes_share_one_lock() {
    run(|w| async move {
        let account = reseller(w, now_secs() + DAY, "active").await;
        let code = account.code;
        let held = with_reseller_account_lock(&w.ctx, code, async {
            let renewal = renew_reseller_account(&w.ctx, code, 1, account.telegram_id, None, None);
            let order = AddonOrder {
                addon: "extra_volume",
                quantity: 1,
                telegram_id: account.telegram_id,
                actor_id: None,
                source: "test",
            };
            let mut panel = load_panel(&w.ctx, 1).await.unwrap();
            let addon = buy_addon(&w.ctx, &account, panel.as_mut(), None, order).await;
            (renewal.await.unwrap(), addon.unwrap())
        });
        let (renewal, addon) = held.await.unwrap();
        assert_eq!(renewal, addon);
        assert!(!renewal.0);
        assert!(with_reseller_account_lock(&w.ctx, code, async {}).await.is_some());
    });
}
