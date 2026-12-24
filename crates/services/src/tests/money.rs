use async_trait::async_trait;
use futures_util::future::join_all;
use pgb_core::i18n::fa;
use pgb_core::time::now_secs;
use pgb_domain::models::{CryptoPayments, Wallet};
use pgb_domain::repo::services::{ServiceLookup, get_service};
use pgb_domain::repo::stars_transactions;
use serde_json::{Value, json};

use super::{Fault, World, entry, run};
use crate::Ctx;
use crate::billing::direct_pay::{self, KIND_RENEW, KIND_VPN};
use crate::billing::sticky_discount::claim_discount_use;
use crate::billing::vpn_purchase::{VpnPurchase, create_vpn_purchase_for_user};
use crate::billing::vpn_renew::{VpnRenew, create_vpn_renew_for_user};
use crate::payments::crypto::usdt::Trc20Chain;
use crate::payments::crypto::{CryptoChain, Fact, TxDetails, client, load_settings, run_chain};
use crate::payments::manual_card;
use crate::webapp::purchase::{PurchaseRequest, confirm_purchase};

const PRICE: i64 = 1000;
const GB: i64 = 1 << 30;
const DAY: i64 = 86_400;

fn order(user_id: i64, plan_id: i64, username: &str) -> VpnPurchase {
    VpnPurchase {
        user_id,
        amount: PRICE,
        gig: json!(10),
        panel_code: json!(1),
        selected_plan_id: json!(plan_id),
        username: username.into(),
        discount_code: None,
        custom_days: Value::Null,
        custom_ip_limit: Value::Null,
        custom_price: Value::Null,
    }
}

fn renewal(user_id: i64, plan_id: i64, service_code: i64) -> VpnRenew {
    VpnRenew {
        user_id,
        amount: PRICE,
        service_code: json!(service_code),
        plan_id: json!(plan_id),
        panel_code: json!(1),
        discount_code: None,
        config_name: Value::Null,
    }
}

fn is_days_from_now(expire: Option<i64>, days: i64) -> bool {
    expire.is_some_and(|at| (at - now_secs() - days * DAY).abs() < DAY)
}

async fn bought(w: &World, username: &str, duration: i64) -> (i64, i64) {
    let user = w.user(PRICE).await;
    let plan = w.plan(PRICE, 10, duration).await;
    let (ok, error) = create_vpn_purchase_for_user(&w.ctx, order(user, plan, username))
        .await
        .unwrap();
    assert!(ok, "{error}");
    (user, w.services(user).await[0].code)
}

async fn transaction(w: &World, user: i64, amount: i64) -> i64 {
    let id = w.id();
    let now = now_secs();
    w.sql(&format!(
        "INSERT INTO transactions (id, user_id, amount, method, status, created_at, auto_approve_at) \
         VALUES ({id}, {user}, {amount}, 'manual', 'pending', {now}, {now})"
    ))
    .await;
    id
}

async fn is_approved(w: &World, transaction: i64) -> bool {
    w.sql(&format!(
        "UPDATE transactions SET message_id = 0 WHERE id = {transaction} AND status = 'approved'"
    ))
    .await
        == 1
}

#[test]
fn purchase_follows_the_days_of_the_plan() {
    run(|w| async move {
        for (duration, name) in [(0, "forever"), (30, "month")] {
            let (user, _) = bought(w, name, duration).await;
            let service = &w.services(user).await[0];
            let on_panel = w.panel.user(name).unwrap();
            assert_eq!(service.package_size, Some(10 * GB));
            assert_eq!(on_panel["data_limit"], 10 * GB);
            assert_eq!(on_panel["expire"].as_i64(), service.expiration_time);
            assert_eq!(service.expiration_time.is_none(), duration == 0);
            assert!(duration == 0 || is_days_from_now(service.expiration_time, duration));
            assert_eq!(w.balance(user).await, 0);
            assert_eq!(w.ledger(user).await, [entry(-PRICE, "purchase")]);
        }
    });
}

#[test]
fn web_purchase_follows_the_days_of_the_plan() {
    run(|w| async move {
        for (duration, name) in [(0, "webforever"), (30, "webmonth")] {
            let user = w.user(PRICE).await;
            let request = PurchaseRequest {
                user_id: user,
                panel_code: 1,
                plan_id: w.plan(PRICE, 10, duration).await,
                username: name,
                discount_code: None,
            };
            let receipt = confirm_purchase(&w.ctx, &request).await.unwrap();
            assert_eq!((receipt.amount_paid, receipt.new_balance), (PRICE, 0));
            let service = &w.services(user).await[0];
            assert_eq!(
                w.panel.user(name).unwrap()["expire"].as_i64(),
                service.expiration_time
            );
            assert_eq!(service.expiration_time.is_none(), duration == 0);
            assert!(duration == 0 || is_days_from_now(service.expiration_time, duration));
            assert_eq!(w.ledger(user).await, [entry(-PRICE, "purchase")]);
        }
    });
}

#[test]
fn renewal_follows_the_days_of_the_plan() {
    run(|w| async move {
        let (user, code) = bought(w, "renewed", 30).await;
        for duration in [0, 60] {
            w.sql(&format!("UPDATE user SET amount = {PRICE} WHERE id = {user}"))
                .await;
            let plan = w.plan(PRICE, 5, duration).await;
            let (ok, error) = create_vpn_renew_for_user(&w.ctx, renewal(user, plan, code))
                .await
                .unwrap();
            assert!(ok, "{error}");
            let service = &w.services(user).await[0];
            let on_panel = w.panel.user("renewed").unwrap();
            assert_eq!(on_panel["expire"].as_i64(), service.expiration_time);
            assert_eq!(on_panel["data_limit"].as_i64(), service.package_size);
            assert_eq!(service.expiration_time.is_none(), duration == 0);
            assert!(duration == 0 || is_days_from_now(service.expiration_time, duration));
            assert_eq!(w.balance(user).await, 0);
        }
        let renew = entry(-PRICE, "renew");
        assert_eq!(
            w.ledger(user).await,
            [entry(-PRICE, "purchase"), renew.clone(), renew]
        );
    });
}

#[test]
fn failed_purchase_is_refunded_once() {
    run(|w| async move {
        for (fault, name) in [
            (Some(Fault::Status(500)), "refused"),
            (Some(Fault::Status(409)), "conflict"),
            (Some(Fault::Unreached), "unreached"),
            (None, "badinsert_vpn"),
        ] {
            w.panel.reset();
            if let Some(fault) = fault {
                w.panel.fail("POST /api/user", fault);
            }
            let user = w.user(PRICE).await;
            let code = w.discount(10, 5).await;
            let mut order = order(user, w.plan(PRICE, 10, 30).await, name);
            order.discount_code = Some(code.clone());
            let result = create_vpn_purchase_for_user(&w.ctx, order).await;
            assert!(!matches!(result, Ok((true, _))), "{name}");
            if name == "conflict" {
                assert_eq!(result.unwrap().1, "username_conflict");
            }
            assert_eq!(w.balance(user).await, PRICE, "{name}");
            assert_eq!(
                w.ledger(user).await,
                [entry(-PRICE, "purchase"), entry(PRICE, "refund")]
            );
            assert_eq!(w.discount_uses(&code).await, 0, "{name}");
            assert!(w.services(user).await.is_empty(), "{name}");
            assert!(w.panel.user(name).is_none(), "{name}");
        }
    });
}

#[test]
fn failed_web_purchase_leaves_nothing_behind() {
    run(|w| async move {
        let user = w.user(PRICE).await;
        let code = w.discount(10, 5).await;
        let request = PurchaseRequest {
            user_id: user,
            panel_code: 1,
            plan_id: w.plan(PRICE, 10, 30).await,
            username: "badinsert_web",
            discount_code: Some(&code),
        };
        assert!(confirm_purchase(&w.ctx, &request).await.is_err());
        assert_eq!(w.balance(user).await, PRICE);
        assert_eq!(
            w.ledger(user).await,
            [entry(-900, "purchase"), entry(900, "refund")]
        );
        assert_eq!(w.discount_uses(&code).await, 0);
        assert!(w.panel.user("badinsert_web").is_none());

        w.panel.fail("POST /api/user", Fault::Status(500));
        let request = PurchaseRequest {
            username: "webrefused",
            ..request
        };
        assert!(confirm_purchase(&w.ctx, &request).await.is_err());
        assert_eq!(w.ledger(user).await.len(), 2);
    });
}

#[test]
fn purchase_with_a_lost_answer_keeps_the_created_user() {
    run(|w| async move {
        w.panel.fail("POST /api/user", Fault::AnswerLost);
        let (user, _) = bought(w, "lostanswer", 30).await;
        assert_eq!(w.panel.state().users.len(), 1);
        assert_eq!(w.panel.count("POST /api/user"), 1);
        assert_eq!(w.services(user).await.len(), 1);
        assert_eq!(w.ledger(user).await, [entry(-PRICE, "purchase")]);
    });
}

#[test]
fn failed_renewal_is_refunded_once() {
    run(|w| async move {
        for (fault, name) in [(Fault::Status(500), "norenew"), (Fault::Unreached, "nopanel")] {
            w.panel.reset();
            let (user, code) = bought(w, name, 30).await;
            let before = w.services(user).await[0].expiration_time;
            w.sql(&format!("UPDATE user SET amount = {PRICE} WHERE id = {user}"))
                .await;
            w.panel.fail("PUT /api/user", fault);
            let discount = w.discount(10, 5).await;
            let mut order = renewal(user, w.plan(PRICE, 5, 60).await, code);
            order.discount_code = Some(discount.clone());
            let (ok, _) = create_vpn_renew_for_user(&w.ctx, order).await.unwrap();
            assert!(!ok);
            assert_eq!(w.balance(user).await, PRICE);
            let expected = [
                entry(-PRICE, "purchase"),
                entry(-PRICE, "renew"),
                entry(PRICE, "refund"),
            ];
            assert_eq!(w.ledger(user).await, expected);
            assert_eq!(w.discount_uses(&discount).await, 0);
            assert_eq!(w.services(user).await[0].expiration_time, before);
        }
    });
}

#[test]
fn renewal_with_a_used_up_discount_is_not_charged() {
    run(|w| async move {
        let (user, code) = bought(w, "useddiscount", 30).await;
        w.sql(&format!("UPDATE user SET amount = {PRICE} WHERE id = {user}"))
            .await;
        let before = w.services(user).await[0].expiration_time;
        let discount = w.discount(10, 5).await;
        w.sql(&format!(
            "UPDATE discount_codes SET per_user_limit = 1 WHERE code = '{discount}'"
        ))
        .await;
        assert!(claim_discount_use(&w.ctx, &discount, user).await.is_ok());
        assert_eq!(
            claim_discount_use(&w.ctx, &discount, user).await,
            Err(fa("errors.discount_used_by_user"))
        );
        let mut order = renewal(user, w.plan(PRICE, 5, 60).await, code);
        order.discount_code = Some(discount.clone());
        let (ok, error) = create_vpn_renew_for_user(&w.ctx, order).await.unwrap();
        assert!(!ok);
        assert_eq!(error, "discount_unavailable");
        assert_eq!(w.balance(user).await, PRICE);
        assert_eq!(w.discount_uses(&discount).await, 1);
        assert_eq!(w.services(user).await[0].expiration_time, before);
    });
}

#[test]
fn applied_renewal_keeps_the_charge() {
    run(|w| async move {
        for (fault, name) in [(Some(Fault::AnswerLost), "lostrenew"), (None, "badupdate_vpn")] {
            w.panel.reset();
            let (user, code) = bought(w, name, 30).await;
            w.sql(&format!("UPDATE user SET amount = {PRICE} WHERE id = {user}"))
                .await;
            if let Some(fault) = fault {
                w.panel.fail("PUT /api/user", fault);
            }
            let plan = w.plan(PRICE, 5, 60).await;
            let (ok, error) = create_vpn_renew_for_user(&w.ctx, renewal(user, plan, code))
                .await
                .unwrap();
            assert!(ok, "{name}: {error}");
            assert_eq!(w.balance(user).await, 0);
            assert_eq!(
                w.ledger(user).await,
                [entry(-PRICE, "purchase"), entry(-PRICE, "renew")]
            );
            assert!(is_days_from_now(
                w.panel.user(name).unwrap()["expire"].as_i64(),
                60
            ));
            let saved = w.services(user).await[0].expiration_time;
            assert_eq!(is_days_from_now(saved, 60), fault.is_some(), "{name}");
        }
    });
}

#[test]
fn one_balance_and_one_discount_use_pay_for_one_purchase() {
    run(|w| async move {
        let plan = w.plan(PRICE, 10, 30).await;
        let user = w.user(PRICE + PRICE / 2).await;
        let names: Vec<String> = (0..6).map(|n| format!("same{user}_{n}")).collect();
        let results = join_all(
            names
                .iter()
                .map(|name| create_vpn_purchase_for_user(&w.ctx, order(user, plan, name))),
        )
        .await;
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Ok((true, _))))
                .count(),
            1
        );
        assert_eq!(w.balance(user).await, PRICE / 2);
        assert_eq!(w.services(user).await.len(), 1);
        assert_eq!(w.panel.state().users.len(), 1);

        let code = w.discount(10, 1).await;
        let mut users = Vec::new();
        for _ in 0..6 {
            users.push(w.user(PRICE).await);
        }
        let results = join_all(users.iter().map(|user| {
            let mut order = order(*user, plan, &format!("disc{user}"));
            order.discount_code = Some(code.clone());
            create_vpn_purchase_for_user(&w.ctx, order)
        }))
        .await;
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Ok((true, _))))
                .count(),
            1
        );
        assert_eq!(w.discount_uses(&code).await, 1);
        let mut charged = 0;
        for user in users {
            charged += PRICE - w.balance(user).await;
        }
        assert_eq!(charged, PRICE);
    });
}

#[test]
fn referral_reward_is_paid_once() {
    run(|w| async move {
        let referrer = w.user(0).await;
        let user = w.user(3 * PRICE).await;
        w.sql(&format!("UPDATE user SET ref = {referrer} WHERE id = {user}"))
            .await;
        let plan = w.plan(PRICE, 10, 30).await;
        let names: Vec<String> = (0..3).map(|n| format!("ref{user}_{n}")).collect();
        let bought = join_all(
            names
                .iter()
                .map(|name| create_vpn_purchase_for_user(&w.ctx, order(user, plan, name))),
        )
        .await;
        assert!(bought.iter().all(|result| matches!(result, Ok((true, _)))));
        assert_eq!(w.ledger(referrer).await, [entry(500, "referral")]);
        assert_eq!(w.balance(user).await, 300);
    });
}

#[test]
fn receipt_confirmed_twice_credits_and_fulfils_once() {
    run(|w| async move {
        w.set(json!({"manual_bonus_enabled": true, "manual_bonus_percent": 10}))
            .await;
        let user = w.user(0).await;
        let plan = w.plan(PRICE, 10, 0).await;
        let payload = json!({
            "gig": 10, "panel": 1, "selected_plan_id": plan, "username": "directpay",
        });
        direct_pay::save_pending(&w.ctx, user, KIND_VPN, PRICE, PRICE, payload)
            .await
            .unwrap();
        let paid = transaction(w, user, PRICE).await;
        direct_pay::link_transaction(&w.ctx, user, paid)
            .await
            .unwrap()
            .unwrap();

        for result in join_all((0..8).map(|_| manual_card::auto_confirm(&w.ctx))).await {
            result.unwrap();
        }
        assert!(is_approved(w, paid).await);
        assert_eq!(
            w.ledger(user).await,
            [entry(1100, "topup_card"), entry(-PRICE, "purchase")]
        );
        assert_eq!(w.balance(user).await, 100);
        let services = w.services(user).await;
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].expiration_time, None);
        assert!(direct_pay::get_pending(&w.ctx, user).await.is_none());
        assert!(
            !direct_pay::try_fulfill_after_manual_credit(&w.ctx, paid, user)
                .await
                .unwrap()
        );
    });
}

#[test]
fn payment_fulfils_only_its_own_order() {
    run(|w| async move {
        let (user, code) = bought(w, "ownorder", 30).await;
        let plan = w.plan(PRICE, 5, 60).await;
        let payload = json!({"service_code": code, "selected_plan_id": plan, "panel": 1});
        direct_pay::save_pending(&w.ctx, user, KIND_RENEW, PRICE, PRICE, payload)
            .await
            .unwrap();

        let early = transaction(w, user, PRICE).await;
        manual_card::auto_confirm(&w.ctx).await.unwrap();
        assert!(is_approved(w, early).await);
        assert_eq!(w.balance(user).await, PRICE);

        let linked = w.id();
        direct_pay::link_transaction(&w.ctx, user, linked)
            .await
            .unwrap()
            .unwrap();
        let other = transaction(w, user, PRICE).await;
        manual_card::auto_confirm(&w.ctx).await.unwrap();
        assert!(is_approved(w, other).await);
        // A crypto invoice may have the same number as the transaction.
        assert!(
            !direct_pay::try_fulfill_after_crypto_credit(&w.ctx, linked, user)
                .await
                .unwrap()
        );
        assert!(
            !direct_pay::try_fulfill_after_manual_credit(&w.ctx, linked, w.user(PRICE).await)
                .await
                .unwrap()
        );
        direct_pay::cancel_after_manual_reject(&w.ctx, other, user).await;
        assert_eq!(w.balance(user).await, 2 * PRICE);

        assert!(
            direct_pay::try_fulfill_after_manual_credit(&w.ctx, linked, user)
                .await
                .unwrap()
        );
        assert_eq!(w.balance(user).await, PRICE);
        let ServiceLookup::Found(service) = get_service(w.db(), code).await else {
            panic!("the service is gone");
        };
        assert!(is_days_from_now(service.expiration_time, 60));
    });
}

struct FakeChain(Option<Vec<(&'static str, &'static str)>>);

#[async_trait]
impl CryptoChain for FakeChain {
    type Item = (&'static str, &'static str);
    type Prep = ();

    fn arz(&self) -> &'static str {
        Trc20Chain { mainnet: true }.arz()
    }
    fn label(&self) -> &'static str {
        "fake"
    }
    fn asset(&self) -> &'static str {
        "fake"
    }
    fn expiry_tag(&self) -> &'static str {
        "fake"
    }
    fn block_label(&self) -> &'static str {
        "block"
    }
    fn credit_facts(&self) -> &[Fact] {
        &[]
    }
    fn expiry_facts(&self) -> &[Fact] {
        &[]
    }
    fn prepare(&self, _: &Ctx, _: Option<&Wallet>) -> Option<()> {
        Some(())
    }
    async fn fetch(
        &self,
        _: &reqwest::Client,
        _: &(),
        _: &str,
        _: &[CryptoPayments],
    ) -> anyhow::Result<Vec<Self::Item>> {
        self.0.clone().ok_or_else(|| anyhow::anyhow!("no answer"))
    }
    fn tx_time(&self, _: &Self::Item) -> anyhow::Result<Option<i64>> {
        Ok(Some(now_secs()))
    }
    fn accepts(&self, item: &Self::Item, amount: &str, _: &str) -> anyhow::Result<bool> {
        Ok(item.1 == amount)
    }
    fn tx_details(&self, item: &Self::Item, _: &str) -> TxDetails {
        TxDetails {
            hash: item.0.into(),
            from: String::new(),
            to: String::new(),
            timestamp: json!(now_secs()),
            block: String::new(),
            confirmed: true,
            explorer: None,
        }
    }
    fn tx_hash(&self, item: &Self::Item) -> Option<String> {
        Some(item.0.into())
    }
}

async fn invoice(w: &World, user: i64, minutes_old: i64) {
    w.sql(&format!(
        "INSERT INTO cryptopayments (status, user_id, arz, amount, amount_irt, createtime) \
         VALUES ('Pending', {user}, 'USDT-TRC20', '1.5', {PRICE}, {})",
        now_secs() - minutes_old * 60
    ))
    .await;
}

#[test]
fn unpaid_crypto_invoice_expires_after_40_minutes() {
    run(|w| async move {
        w.sql("DELETE FROM cryptopayments").await;
        w.sql("INSERT INTO wallets (address, type) VALUES ('address', 'USDT-TRC20')")
            .await;
        let settings = load_settings(&w.ctx).await.unwrap();
        for transfers in [None, Some(Vec::new())] {
            let is_answered = transfers.is_some();
            let (young, old) = (w.user(0).await, w.user(0).await);
            invoice(w, young, 39).await;
            invoice(w, old, 41).await;
            run_chain(&w.ctx, &FakeChain(transfers), &client(), &settings)
                .await
                .unwrap();
            for (user, is_open) in [(young, true), (old, !is_answered)] {
                let sql = format!("SELECT status FROM cryptopayments WHERE user_id = {user}");
                let status: String = sqlx::query_scalar(&sql).fetch_one(w.db().pool()).await.unwrap();
                assert_eq!(status == "Pending", is_open, "{status}");
            }
        }
        w.sql("DELETE FROM cryptopayments").await;
        w.sql("DELETE FROM wallets").await;
    });
}

#[test]
fn crypto_transfer_pays_one_invoice_once() {
    run(|w| async move {
        assert_eq!(FakeChain(None).arz(), "USDT-TRC20");
        w.set(json!({"crypto_bonus_enabled": true, "crypto_bonus_percent": 5}))
            .await;
        w.sql("INSERT INTO wallets (address, type) VALUES ('address', 'USDT-TRC20')")
            .await;
        let users = [w.user(0).await, w.user(0).await];
        for user in users {
            invoice(w, user, 0).await;
        }
        let settings = load_settings(&w.ctx).await.unwrap();
        let chain = FakeChain(Some(vec![("hash-1", "1.5")]));
        let http = client();
        for result in join_all((0..8).map(|_| run_chain(&w.ctx, &chain, &http, &settings))).await {
            result.unwrap();
        }
        run_chain(&w.ctx, &chain, &http, &settings).await.unwrap();
        let mut ledger = w.ledger(users[0]).await;
        ledger.extend(w.ledger(users[1]).await);
        assert_eq!(ledger, [entry(1050, "topup_crypto")]);
    });
}

#[test]
fn stars_invoice_is_credited_once() {
    run(|w| async move {
        let user = w.user(0).await;
        let stars = stars_transactions::create(w.db(), user, PRICE, 10, "pending")
            .await
            .unwrap();
        let approve = || stars_transactions::approve_and_credit(w.db(), stars.id, PRICE, now_secs());
        let credited = join_all((0..8).map(|_| approve())).await;
        assert_eq!(
            credited
                .iter()
                .filter(|result| matches!(result, Ok(Some(_))))
                .count(),
            1
        );
        assert_eq!(w.ledger(user).await, [entry(PRICE, "topup_stars")]);
    });
}
