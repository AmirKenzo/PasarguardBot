#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashSet;

use common::TestDb;
use pgb_core::Db;
use pgb_domain::db::SqlValue;
use pgb_domain::models::enums::TransactionStatus;
use pgb_domain::models::{User, WalletLedgerEntry};
use pgb_domain::repo::wallet_ledger::{Change, LedgerKind, Reason, list_for_user};
use pgb_domain::repo::{
    bot_reseller, cryptopayments, discount_codes, ir_gateway_payments, keyboards, manual_auto_approve_rules,
    referral, services, settings, transactions, user,
};
use serde_json::{Value, json};

const USER: i64 = 1001;

async fn execute(db: &Db, sql: &str) {
    sqlx::query(sql).execute(db.pool()).await.unwrap();
}

async fn count(db: &Db, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db.pool()).await.unwrap()
}

async fn add_user_with(db: &Db, id: i64, amount: i64) {
    user::add_user(db, id, "home", Some(1), None).await.unwrap();
    user::update_user(db, id, vec![("amount", amount.into())])
        .await
        .unwrap();
}

async fn read_user(db: &Db, id: i64) -> User {
    user::read_user(db, id).await.unwrap().unwrap()
}

async fn ledger(db: &Db, id: i64) -> Vec<WalletLedgerEntry> {
    list_for_user(db, id, 1, 50, LedgerKind::All).await.unwrap().0
}

#[tokio::test]
async fn new_user_and_trial() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    user::add_user(db, USER, "home", Some(5), Some("en"))
        .await
        .unwrap();
    let created = read_user(db, USER).await;
    assert_eq!(created.amount, Some(0));
    assert_eq!(created.invite, Some(0));
    assert_eq!(created.tested, Some(false));
    assert_eq!(created.language, "en");
    assert_eq!(created.safe_mode, None);

    let (first, second) = tokio::join!(user::claim_trial(db, USER), user::claim_trial(db, USER));
    assert!(first.unwrap() ^ second.unwrap());
    assert!(user::release_trial(db, USER).await.unwrap());
    assert!(!user::release_trial(db, USER).await.unwrap());
    test.drop().await;
}

#[tokio::test]
async fn parallel_debits_never_overdraw() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    add_user_with(db, USER, 1000).await;
    let change = Change::new(Reason::Purchase).about("service", 7);
    let (a, b, c) = tokio::join!(
        user::debit_money_if_sufficient(db, USER, 400, &change),
        user::debit_money_if_sufficient(db, USER, 400, &change),
        user::debit_money_if_sufficient(db, USER, 400, &change),
    );
    let paid = [a, b, c]
        .into_iter()
        .filter(|result| matches!(result, Ok(Some(_))))
        .count();
    assert_eq!(paid, 2);
    assert_eq!(user::get_money(db, USER).await.unwrap(), 200);
    let rows = ledger(db, USER).await;
    assert_eq!(
        rows.iter()
            .map(|row| (row.delta, row.balance_after))
            .collect::<Vec<_>>(),
        [(-400, Some(200)), (-400, Some(600))]
    );
    assert_eq!(rows[0].reason, "purchase");
    assert_eq!(rows[0].ref_type.as_deref(), Some("service"));
    assert_eq!(rows[0].ref_id.as_deref(), Some("7"));
    test.drop().await;
}

#[tokio::test]
async fn every_periodic_charge_has_its_own_ledger_row() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    add_user_with(db, USER, 1000).await;
    let billing = Change::new(Reason::ResellerBilling);
    for _ in 0..2 {
        user::add_money(db, USER, -10, &billing).await.unwrap();
    }
    user::add_money(db, USER, 5, &Change::new(Reason::AdminAdjust).by(9))
        .await
        .unwrap();
    assert_eq!(ledger(db, USER).await.len(), 3);
    let (admin, total) = list_for_user(db, USER, 1, 50, LedgerKind::Admin).await.unwrap();
    assert_eq!((admin.len(), total, admin[0].actor_id), (1, 1, Some(9)));
    test.drop().await;
}

#[tokio::test]
async fn bulk_credit_writes_one_row_per_user() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    for (id, amount) in [(1, 10), (2, 20), (3, 30)] {
        add_user_with(db, id, amount).await;
    }
    let change = Change::new(Reason::AdminBulk).by(9);
    assert_eq!(
        user::add_balance_bulk(db, 5, Some(&[1, 3]), &change)
            .await
            .unwrap(),
        2
    );
    assert_eq!(user::get_money(db, 2).await.unwrap(), 20);
    assert_eq!(ledger(db, 3).await[0].balance_after, Some(35));
    assert!(ledger(db, 2).await.is_empty());
    test.drop().await;
}

#[tokio::test]
async fn manual_receipt_is_credited_once() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    add_user_with(db, USER, 100).await;
    let tx = transactions::create(db, USER, 1000, "manual", "pending", None, None)
        .await
        .unwrap();
    assert_eq!(tx.status, TransactionStatus::Pending);
    let (a, b) = tokio::join!(
        transactions::approve_manual(db, &tx, true, 10),
        transactions::approve_manual(db, &tx, true, 10)
    );
    let approved: Vec<_> = [a.unwrap(), b.unwrap()].into_iter().flatten().collect();
    assert_eq!(approved.len(), 1);
    assert_eq!(
        (approved[0].bonus, approved[0].total, approved[0].new_balance),
        (100, 1100, 1200)
    );
    assert_eq!(user::get_money(db, USER).await.unwrap(), 1200);
    let stored = count(
        db,
        "SELECT COUNT(*) FROM transactions WHERE BINARY status = 'approved'",
    )
    .await;
    assert_eq!(stored, 1);
    let rows = ledger(db, USER).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].reason.as_str(), rows[0].ref_type.as_deref()),
        ("topup_card", Some("transaction"))
    );
    let approved = transactions::count_user_transactions(db, USER, Some("approved"), Some("manual"));
    assert_eq!(approved.await.unwrap(), 1);
    let by_status = transactions::count_user_transactions_by_method_status(db, USER)
        .await
        .unwrap();
    assert_eq!(by_status[&(Some("manual".into()), Some("approved".into()))], 1);
    test.drop().await;
}

#[tokio::test]
async fn auto_approve_rule_schedules_the_receipt() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    add_user_with(db, USER, 0).await;
    let rule = manual_auto_approve_rules::create(db, 0, None, 5, true, None)
        .await
        .unwrap();
    assert_eq!(rule.sort_order, 1);
    let mut tx = transactions::create(db, USER, 1000, "manual", "pending", None, None)
        .await
        .unwrap();
    let matched = manual_auto_approve_rules::schedule_for_transaction(db, &mut tx, Some(true), false);
    assert_eq!(matched.await.unwrap().map(|rule| rule.id), Some(rule.id));
    let stored = transactions::get(db, tx.id).await.unwrap().unwrap();
    assert_eq!(stored.auto_approve_rule_id, Some(rule.id));
    let due = stored.auto_approve_at.unwrap();
    let pending = |now| transactions::get_pending_manual_due_auto_approve(db, now);
    assert!(pending(due - 1).await.unwrap().is_empty());
    assert_eq!(pending(due).await.unwrap().len(), 1);
    test.drop().await;
}

#[tokio::test]
async fn gateway_payment_is_credited_once_under_its_own_name() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    add_user_with(db, USER, 0).await;
    let payment = ir_gateway_payments::create(db, "zarinpal", "ZP", USER, 500, false, "bot")
        .await
        .unwrap();
    assert_eq!(
        ir_gateway_payments::count_open_for_user(db, USER).await.unwrap(),
        1
    );
    execute(db, "UPDATE ir_gateway_payments SET created_at = 1").await;
    assert_eq!(
        ir_gateway_payments::count_open_for_user(db, USER).await.unwrap(),
        0
    );
    let approve = || ir_gateway_payments::approve_and_credit(db, payment.id, 550, Some("ref"), None);
    let (a, b) = tokio::join!(approve(), approve());
    assert!(a.is_some() ^ b.is_some());
    assert_eq!(user::get_money(db, USER).await.unwrap(), 550);
    let rows = ledger(db, USER).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ref_type.as_deref(), Some("zarinpal"));
    assert_eq!(
        ir_gateway_payments::count_open_for_user(db, USER).await.unwrap(),
        0
    );
    test.drop().await;
}

#[tokio::test]
async fn crypto_invoice_is_credited_once() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    add_user_with(db, USER, 0).await;
    let pick = |_: HashSet<String>| async { Ok(1.25) };
    let coin = "USDT-TRC20";
    let now = pgb_core::time::now_secs();
    let amount = cryptopayments::create_pending_crypto_invoice(db, 111111, USER, coin, 900, now, pick, None);
    assert_eq!(amount.await.unwrap(), Some(1.25));
    assert_eq!(cryptopayments::count_pending_orders(db, USER).await, 1);
    execute(db, "UPDATE cryptopayments SET createtime = 1").await;
    assert_eq!(cryptopayments::count_pending_orders(db, USER).await, 0);
    assert_eq!(cryptopayments::get_pending_by_arz(db, coin).await.len(), 1);
    let approve = || cryptopayments::approve_and_credit(db, 111111, 900, Some(50), Some("hash"));
    let (a, b) = tokio::join!(approve(), approve());
    assert!(a.is_some() ^ b.is_some());
    assert_eq!(user::get_money(db, USER).await.unwrap(), 900);
    let paid = cryptopayments::get_global_crypto_breakdown(db).await;
    assert_eq!((paid.count, paid.total_amount), (1, 900));
    assert_eq!(paid.currencies[0].arz, coin);
    assert_eq!(paid.currencies[0].crypto_sum, 1.25);
    test.drop().await;
}

#[tokio::test]
async fn discount_code_stops_at_its_limit() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    discount_codes::create_discount_code(db, "OFF", 10, Some("public"), None, 1, None, None)
        .await
        .unwrap();
    let code = &discount_codes::get_all_discount_codes(db).await[0];
    assert_eq!((code.usage_limit, code.times_used), (Some(1), Some(0)));
    let (a, b) = tokio::join!(
        discount_codes::claim_discount_use(db, "OFF", Some(USER)),
        discount_codes::claim_discount_use(db, "OFF", Some(USER))
    );
    assert!(a.claimed ^ b.claimed);
    discount_codes::release_discount_use(db, "OFF", USER).await;
    assert!(
        discount_codes::claim_discount_use(db, "OFF", Some(USER))
            .await
            .claimed
    );
    test.drop().await;
}

async fn claim(db: &Db, code: &str, user_id: i64) -> bool {
    discount_codes::claim_discount_use(db, code, Some(user_id))
        .await
        .claimed
}

async fn set_per_user_limit(db: &Db, code: &str, limit: Option<i64>) {
    assert!(discount_codes::update_discount_fields(db, code, vec![("per_user_limit", limit.into())]).await);
}

async fn times_used(db: &Db, code: &str) -> Option<i64> {
    discount_codes::discount_get_by_code(db, code)
        .await
        .unwrap()
        .times_used
}

#[tokio::test]
async fn discount_code_stops_at_its_limit_for_each_user() {
    const OTHER: i64 = 1002;
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    discount_codes::create_discount_code(db, "ONCE", 10, Some("public"), None, 1, None, Some(10))
        .await
        .unwrap();
    set_per_user_limit(db, "ONCE", Some(1)).await;

    let (a, b, other) = tokio::join!(
        claim(db, "ONCE", USER),
        claim(db, "ONCE", USER),
        claim(db, "ONCE", OTHER)
    );
    assert!(a ^ b);
    assert!(other);
    // A refused claim takes nothing from the total.
    assert_eq!(times_used(db, "ONCE").await, Some(2));
    assert!(
        discount_codes::validate_discount_code(db, "ONCE", Some(USER))
            .await
            .is_err()
    );
    assert!(
        discount_codes::validate_discount_code(db, "ONCE", Some(1003))
            .await
            .is_ok()
    );

    // A failed purchase gives the use back to the user who made it, and only once.
    discount_codes::release_discount_use(db, "ONCE", USER).await;
    discount_codes::release_discount_use(db, "ONCE", USER).await;
    assert!(!claim(db, "ONCE", OTHER).await);
    assert!(claim(db, "ONCE", USER).await);
    assert!(!claim(db, "ONCE", USER).await);

    // A new name keeps the counts, a reset clears them.
    discount_codes::rename_discount_code(db, "ONCE", "AGAIN")
        .await
        .unwrap();
    assert!(!claim(db, "AGAIN", USER).await);
    assert!(discount_codes::reset_times_used(db, "AGAIN").await);
    assert!(claim(db, "AGAIN", USER).await);

    discount_codes::delete_discount_code(db, "AGAIN").await.unwrap();
    assert_eq!(count(db, "SELECT COUNT(*) FROM discount_code_uses").await, 0);
    test.drop().await;
}

#[tokio::test]
async fn per_user_limit_counts_earlier_uses() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    discount_codes::create_discount_code(db, "FREE", 10, Some("public"), None, 1, None, Some(10))
        .await
        .unwrap();
    assert!(claim(db, "FREE", USER).await);
    assert!(claim(db, "FREE", USER).await);
    set_per_user_limit(db, "FREE", Some(2)).await;
    assert!(!claim(db, "FREE", USER).await);
    set_per_user_limit(db, "FREE", None).await;
    assert!(claim(db, "FREE", USER).await);
    test.drop().await;
}

#[tokio::test]
async fn referral_reward_is_paid_once() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    add_user_with(db, 1, 0).await;
    add_user_with(db, 2, 0).await;
    referral::create_default_settings(db).await.unwrap();
    execute(
        db,
        "UPDATE referral_settings SET referral_enabled = 1, referral_reward_destination = 'wallet'",
    )
    .await;
    let reward = || {
        let amounts = referral::RewardOverrides {
            reward_amount: Some(70),
            bonus_amount: Some(30),
            ..Default::default()
        };
        referral::process_referral_reward(db, 1, 2, None, amounts)
    };
    let (a, b) = tokio::join!(reward(), reward());
    assert!(a.0 ^ b.0, "{a:?} {b:?}");
    assert_eq!(user::get_money(db, 1).await.unwrap(), 70);
    assert_eq!(user::get_money(db, 2).await.unwrap(), 30);
    test.drop().await;
}

#[tokio::test]
async fn service_defaults_and_search() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    for (code, name) in [(501, "a_b"), (502, "axb"), (777, "zed")] {
        let values: Vec<(&str, SqlValue)> = vec![
            ("code", code.into()),
            ("username", name.into()),
            ("id", USER.into()),
            ("in_panel", 3.into()),
        ];
        let (created, message) = services::create_service(db, values).await.unwrap();
        assert!(created, "{message}");
    }
    let find = |query: &'static str| async move {
        let (rows, _) = services::get_user_services_paginated(db, USER, 1, 10, Some(query), None).await;
        rows.into_iter().map(|row| row.code).collect::<Vec<_>>()
    };
    assert_eq!(find("a_").await, [501]);
    assert_eq!(find("77").await, [777]);
    assert_eq!(find("%").await, Vec::<i64>::new());
    assert_eq!(services::get_user_service_panel_counts(db, USER).await, [(3, 3)]);
    assert_eq!(
        services::get_all_services_by_panels_batch(db, &[3], 2, Some(501))
            .await
            .len(),
        2
    );
    test.drop().await;
}

#[tokio::test]
async fn bot_reseller_is_created_once() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    let (a, b) = tokio::join!(
        bot_reseller::ensure_reseller(db, USER),
        bot_reseller::ensure_reseller(db, USER)
    );
    assert_eq!(a.unwrap().unwrap().id, b.unwrap().unwrap().id);
    assert_eq!(count(db, "SELECT COUNT(*) FROM bot_resellers").await, 1);
    test.drop().await;
}

#[tokio::test]
async fn settings_keep_unknown_keys() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    settings::add_default_settings(db).await;
    settings::add_default_settings(db).await;
    assert_eq!(count(db, "SELECT COUNT(*) FROM settings").await, 1);
    let stored = settings::get_settings(db).await.unwrap();
    let defaults: Value = serde_json::from_str(include_str!("../data/settings_defaults.json")).unwrap();
    for (section, keys) in defaults.as_object().unwrap() {
        for (key, value) in keys.as_object().unwrap() {
            assert_eq!(stored.get(key).as_ref(), Some(value), "{section}.{key}");
        }
    }
    execute(
        db,
        "UPDATE settings SET payment_settings = JSON_SET(payment_settings, '$.from_a_newer_version', 7)",
    )
    .await;
    let updated = settings::update_setting(db, stored.id, &[("manual_bonus_percent", json!(12))])
        .await
        .unwrap();
    assert_eq!(updated.get_i64("manual_bonus_percent"), Some(12));
    let kept =
        "SELECT CAST(JSON_EXTRACT(payment_settings, '$.from_a_newer_version') AS SIGNED) FROM settings";
    assert_eq!(count(db, kept).await, 7);
    test.drop().await;
}

#[tokio::test]
async fn keyboard_defaults_and_english_label() {
    let Some(test) = TestDb::create().await else {
        return;
    };
    let db = &test.db;
    keyboards::initialize_default_buttons(db).await;
    keyboards::initialize_default_buttons(db).await;
    let defaults = keyboards::default_buttons();
    assert_eq!(keyboards::get_all(db).await.len(), defaults.len());
    let (key, ..) = &defaults[0];
    assert!(keyboards::set_button_label(db, key, "en", "Buy now").await);
    let button = keyboards::get_button(db, key).await.unwrap();
    assert_eq!(button.button_text_en.as_deref(), Some("Buy now"));
    assert_eq!(
        keyboards::button_cache(db).await.label(key, "en"),
        Some("Buy now")
    );
    test.drop().await;
}
