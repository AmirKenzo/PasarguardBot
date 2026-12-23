use axum::extract::State;
use pgb_core::i18n::{fa, fa_with};
use pgb_domain::models::enums::TransactionStatus;
use pgb_domain::models::{ManualCard, Settings};
use pgb_domain::pyfmt::{float_repr, fmt_int_commas, py_round_ndigits};
use pgb_domain::repo::{auto_card, cards, cryptopayments, receipt_hash, transactions, user, wallets};
use pgb_services::LogText;
use pgb_services::billing::user_state::set_step;
use pgb_services::payments::support::{log_type, py_str};
use pgb_services::payments::{ir_gateways, receipts, tonpays, topup};
use rand::seq::IndexedRandom;
use serde_json::Value;

use super::GENERIC_ERROR;
use crate::auth::webapp::{AuthError, authenticate_user};
use crate::error::{ApiError, ApiResult};
use crate::extract::{Body, Caller, Form};
use crate::models::webapp::balance::*;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

const STEP_CONF_NUMBER: &str = "conf_number";

struct Coin {
    code: &'static str,
    wallet_type: &'static str,
    rate_key: &'static str,
}

const fn coin(code: &'static str, wallet_type: &'static str, rate_key: &'static str) -> Coin {
    Coin {
        code,
        wallet_type,
        rate_key,
    }
}

const COINS: [Coin; 7] = [
    coin("trx", "TRX", "arz_trx"),
    coin("usdt", "USDT-TRC20", "arz_usd"),
    coin("usdt-ton", "USDT-TON", "arz_usd"),
    coin("usdt-bep20", "USDT-BEP20", "arz_usd"),
    coin("ton", "TON", "arz_ton"),
    coin("pol", "POL", "arz_pol"),
    coin("nano", "NANO", "arz_nano"),
];

pub fn router() -> Router {
    Router::new()
        .post("/webapp/balance/methods", get_balance_methods)
        .post("/webapp/balance/phone/request", request_phone_verification)
        .post("/webapp/balance/deposit/manual", deposit_manual)
        .post("/webapp/balance/deposit/auto-card", deposit_auto_card)
        .post("/webapp/balance/deposit/manual/receipt", deposit_manual_receipt)
        .post("/webapp/balance/deposit/stars", deposit_stars)
        .post("/webapp/balance/deposit/crypto", deposit_crypto)
        .post(
            "/webapp/balance/deposit/auto-card/status",
            auto_card_deposit_status,
        )
}

pub(super) enum Fail {
    Refused(String),
    Internal(anyhow::Error),
}

impl Fail {
    pub(super) fn refused(message: impl Into<String>) -> Self {
        Self::Refused(message.into())
    }
}

impl From<anyhow::Error> for Fail {
    fn from(err: anyhow::Error) -> Self {
        Self::Internal(err)
    }
}

impl From<sqlx::Error> for Fail {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(err.into())
    }
}

pub(super) type Flow<T> = Result<T, Fail>;

pub(super) async fn auth_user(
    state: &ApiState,
    caller: &Caller,
    init_data: Option<&str>,
    session_token: Option<&str>,
) -> Flow<i64> {
    match authenticate_user(state, &caller.auth, init_data, session_token).await {
        Ok(Some(user_id)) => Ok(user_id),
        Ok(None) => Err(Fail::Internal(anyhow::anyhow!("init data carries no user id"))),
        Err(AuthError::Internal(err)) => Err(Fail::Internal(err)),
        Err(err) => Err(Fail::Refused(err.user_message().to_string())),
    }
}

pub(super) fn finish<T: Failure>(
    context: &str,
    result: Flow<T>,
    catch_all: Option<&str>,
) -> ApiResult<Json<T>> {
    match result {
        Ok(response) => Ok(Json(response)),
        Err(Fail::Refused(message)) => Ok(Json(T::failure(message))),
        Err(Fail::Internal(err)) => match catch_all {
            Some(fallback) => {
                tracing::error!("{context}: {err:#}");
                Ok(Json(T::failure(fallback)))
            }
            None => Err(ApiError::Internal(err)),
        },
    }
}

fn int_setting(settings: &Settings, key: &str) -> i64 {
    settings.get_i64(key).unwrap_or(0)
}

fn text_setting(settings: &Settings, key: &str) -> Option<String> {
    match settings.get(key) {
        None | Some(Value::Null) => None,
        Some(value) => Some(py_str(&value)),
    }
}

fn amount_range_error(min: i64, max: i64) -> String {
    fa_with(
        "api_balance.amount_range",
        &[("min", &fmt_int_commas(min)), ("max", &fmt_int_commas(max))],
    )
}

async fn load_settings(state: &ApiState) -> Option<std::sync::Arc<Settings>> {
    pgb_domain::repo::settings::get_settings(&state.app.db).await
}

async fn enabled_crypto_currencies(state: &ApiState, settings: &Settings) -> Vec<String> {
    let mut enabled = Vec::new();
    if settings.flag("arz_mode") {
        for coin in COINS {
            // Nano is offered only once its rate is set: with arz_nano at 0 no invoice can be priced
            if coin.code == "nano" && int_setting(settings, coin.rate_key) <= 0 {
                continue;
            }
            if wallets::get_wallet_by_type(&state.app.db, coin.wallet_type)
                .await
                .is_some()
            {
                enabled.push(coin.code.to_string());
            }
        }
    }
    enabled
}

async fn manual_card(state: &ApiState, settings: &Settings) -> sqlx::Result<Option<ManualCard>> {
    let cards = cards::get_all_cards(&state.app.db).await?;
    if settings.flag("manual_card_random_mode") {
        return Ok(cards.choose(&mut rand::rng()).cloned());
    }
    Ok(cards.into_iter().find(|card| card.active.unwrap_or(false)))
}

async fn get_balance_methods(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAuthRequest>,
) -> ApiResult<Json<BalanceMethodsResponse>> {
    let result: Flow<BalanceMethodsResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let Some(settings) = load_settings(&state).await else {
            return Err(Fail::refused(fa("api_balance.settings_missing")));
        };
        let user = user::read_user(&state.app.db, user_id).await?;
        let safe = user.as_ref().and_then(|u| u.safe_mode).unwrap_or(false);
        let (tonpays_min, tonpays_max) = tonpays::deposit_limits(&settings);
        let ir_gateways = ir_gateways::available_gateways(&state, &settings, Some(user_id))
            .into_iter()
            .map(|provider| {
                let key = provider.key();
                let (deposit_min, deposit_max) = ir_gateways::deposit_limits(&settings, key);
                IrGatewayMethod {
                    key: key.to_string(),
                    title: provider.title().to_string(),
                    sandbox: ir_gateways::is_sandbox(&settings, key),
                    deposit_min,
                    deposit_max,
                    bonus_percent: ir_gateways::deposit_bonus_percent(&settings, key),
                }
            })
            .collect();
        let manual_card_visible = topup::manual_card_available(&settings, safe);
        let auto_card_visible = topup::auto_card_available(&settings, safe);
        let phone_verify_required = receipts::phone_verify_required(&settings, user.as_ref());
        let card = if manual_card_visible && !phone_verify_required {
            manual_card(&state, &settings).await?
        } else {
            None
        };
        Ok(BalanceMethodsResponse {
            ok: true,
            pay_mode: manual_card_visible,
            arz_mode: settings.flag("arz_mode"),
            cart_sta: settings.flag("cart_sta"),
            auto_cart: auto_card_visible,
            manual_deposit_min: int_setting(&settings, "manual_deposit_min"),
            manual_deposit_max: int_setting(&settings, "manual_deposit_max"),
            auto_deposit_min: int_setting(&settings, "auto_deposit_min"),
            auto_deposit_max: int_setting(&settings, "auto_deposit_max"),
            crypto_deposit_min: int_setting(&settings, "crypto_deposit_min"),
            crypto_deposit_max: int_setting(&settings, "crypto_deposit_max"),
            auto_card_number: text_setting(&settings, "cart_num").filter(|_| auto_card_visible),
            auto_card_name: text_setting(&settings, "cart_name").filter(|_| auto_card_visible),
            manual_bonus_percent: int_setting(&settings, "manual_bonus_percent"),
            crypto_bonus_percent: int_setting(&settings, "crypto_bonus_percent"),
            auto_bonus_percent: if settings.flag("auto_bonus_enabled") {
                int_setting(&settings, "auto_bonus_percent")
            } else {
                0
            },
            stars_bonus_percent: int_setting(&settings, "stars_bonus_percent"),
            arz_usd: int_setting(&settings, "arz_usd"),
            arz_trx: int_setting(&settings, "arz_trx"),
            arz_ton: int_setting(&settings, "arz_ton"),
            arz_pol: int_setting(&settings, "arz_pol"),
            arz_nano: int_setting(&settings, "arz_nano"),
            phone_verify_required,
            tonpays_enabled: tonpays::is_ready(&settings),
            tonpays_mode: tonpays::gateway_mode(&settings).to_string(),
            tonpays_deposit_min: tonpays_min,
            tonpays_deposit_max: tonpays_max,
            tonpays_bonus_percent: if settings.flag("tonpays_bonus_enabled") {
                int_setting(&settings, "tonpays_bonus_percent")
            } else {
                0
            },
            ir_gateways,
            crypto_currencies: enabled_crypto_currencies(&state, &settings).await,
            card_number: card.as_ref().map(|card| card.number.clone()),
            card_name: card.map(|card| card.name),
            error: None,
        })
    }
    .await;
    finish("Webapp balance methods failed", result, Some(GENERIC_ERROR))
}

async fn request_phone_verification(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAuthRequest>,
) -> ApiResult<Json<BalancePhoneRequestResponse>> {
    let result: Flow<BalancePhoneRequestResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        set_step(&state, user_id, STEP_CONF_NUMBER).await;
        Ok(BalancePhoneRequestResponse {
            ok: true,
            error: None,
        })
    }
    .await;
    finish("Webapp phone request failed", result, Some(GENERIC_ERROR))
}

async fn deposit_manual(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAmountRequest>,
) -> ApiResult<Json<BalanceDepositManualResponse>> {
    let result: Flow<BalanceDepositManualResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let db = &state.app.db;
        let user = user::read_user(db, user_id).await?;
        let safe = user.as_ref().and_then(|u| u.safe_mode).unwrap_or(false);
        let settings = load_settings(&state).await;
        let Some(settings) = settings.filter(|s| topup::manual_card_available(s, safe)) else {
            return Err(Fail::refused(fa("api_balance.card_off")));
        };
        if receipts::phone_verify_required(&settings, user.as_ref()) {
            return Err(Fail::refused(fa("api_balance.phone_required")));
        }
        let amount = request.amount;
        let min = int_setting(&settings, "manual_deposit_min");
        let max = int_setting(&settings, "manual_deposit_max");
        if amount < min || amount > max {
            return Err(Fail::Refused(amount_range_error(min, max)));
        }
        let card = match manual_card(&state, &settings).await? {
            Some(card) => Some(card),
            None => cards::get_all_cards(db).await?.into_iter().next(),
        };
        Ok(BalanceDepositManualResponse {
            ok: true,
            card_number: card.as_ref().map(|card| card.number.clone()),
            card_name: card.map(|card| card.name),
            ..BalanceDepositManualResponse::default()
        })
    }
    .await;
    finish("Webapp manual deposit failed", result, Some(GENERIC_ERROR))
}

async fn deposit_auto_card(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAmountRequest>,
) -> ApiResult<Json<BalanceDepositAutoResponse>> {
    let result: Flow<BalanceDepositAutoResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let settings = load_settings(&state).await;
        let user = user::read_user(&state.app.db, user_id).await?;
        let safe = user.as_ref().and_then(|u| u.safe_mode).unwrap_or(false);
        let Some(settings) = settings.filter(|s| topup::auto_card_available(s, safe)) else {
            return Err(Fail::refused(fa("api_balance.auto_card_not_allowed")));
        };
        let amount = request.amount;
        let min = int_setting(&settings, "auto_deposit_min");
        let max = int_setting(&settings, "auto_deposit_max");
        if amount < min || amount > max {
            return Err(Fail::Refused(amount_range_error(min, max)));
        }
        let Some(invoice) = topup::create_auto_card_invoice(&state, user_id, amount).await? else {
            return Err(Fail::refused(fa("api_balance.auto_card_failed")));
        };
        Ok(BalanceDepositAutoResponse {
            ok: true,
            message: Some(fa("api_balance.auto_card_created").into()),
            order_id: Some(invoice.order_id),
            amount_irt: Some(amount),
            amount_rial: Some(invoice.amount_rial),
            card_number: text_setting(&settings, "cart_num"),
            card_name: text_setting(&settings, "cart_name"),
            expires_at: Some(invoice.created_at + topup::AUTO_CARD_TTL_SECONDS),
            created_at: Some(invoice.created_at),
            error: None,
        })
    }
    .await;
    finish("Webapp auto card deposit failed", result, Some(GENERIC_ERROR))
}

fn receipt_sent() -> BalanceDepositManualReceiptResponse {
    BalanceDepositManualReceiptResponse {
        ok: true,
        message: Some(fa("api_balance.receipt_sent").into()),
        error: None,
    }
}

async fn deposit_manual_receipt(
    State(state): State<ApiState>,
    caller: Caller,
    Form(form): Form<BalanceManualReceiptForm>,
) -> ApiResult<Json<BalanceDepositManualReceiptResponse>> {
    let result: Flow<BalanceDepositManualReceiptResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            form.init_data.as_deref(),
            form.session_token.as_deref(),
        )
        .await?;
        let db = &state.app.db;
        let user = user::read_user(db, user_id).await?;
        let safe = user.as_ref().and_then(|u| u.safe_mode).unwrap_or(false);
        let settings = load_settings(&state).await;
        let Some(settings) = settings.filter(|s| topup::manual_card_available(s, safe)) else {
            return Err(Fail::refused(fa("api_balance.card_off")));
        };
        if receipts::phone_verify_required(&settings, user.as_ref()) {
            return Err(Fail::refused(fa("api_balance.phone_required")));
        }
        let amount = form.amount;
        let min = int_setting(&settings, "manual_deposit_min");
        let max = int_setting(&settings, "manual_deposit_max");
        if amount < min || amount > max {
            return Err(Fail::Refused(amount_range_error(min, max)));
        }
        let file = &form.file;
        let filename = file.filename.as_deref();
        let content = receipts::read_receipt_image(filename, file.content_type.as_deref(), &file.data)
            .map_err(Fail::refused)?;
        let (duplicate, phash) =
            receipts::is_duplicate_receipt(&state, user_id, amount, &content, filename).await?;
        if duplicate {
            return Ok(receipt_sent());
        }
        let tx = transactions::create(
            db,
            user_id,
            amount,
            "manual",
            TransactionStatus::Pending.as_str(),
            None,
            None,
        )
        .await?;
        if let Some(phash) = &phash {
            receipt_hash::update_transaction_id(db, phash, tx.id).await?;
        }
        receipts::post_manual_receipt(&state, user_id, &tx, &content, filename, phash.is_none()).await?;
        Ok(receipt_sent())
    }
    .await;
    finish("Webapp manual receipt failed", result, Some(GENERIC_ERROR))
}

async fn deposit_stars(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAmountRequest>,
) -> ApiResult<Json<BalanceDepositStarsResponse>> {
    let result: Flow<BalanceDepositStarsResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let Some(settings) = load_settings(&state).await.filter(|s| s.flag("cart_sta")) else {
            return Err(Fail::refused(fa("api_balance.stars_off")));
        };
        let amount = request.amount;
        let min = int_setting(&settings, "crypto_deposit_min");
        let max = int_setting(&settings, "crypto_deposit_max");
        if amount < min || amount > max {
            return Err(Fail::Refused(amount_range_error(min, max)));
        }
        let usd_rate_irt = int_setting(&settings, "arz_usd");
        if usd_rate_irt == 0 {
            return Err(Fail::refused(fa("api_balance.stars_rate_missing")));
        }
        let (tx, invoice_url, stars) = match topup::create_star_invoice_link(&state, user_id, amount).await {
            Ok(created) => created,
            Err(err) => {
                return Err(match err.downcast::<topup::TopupError>() {
                    Ok(refusal) => Fail::Refused(refusal.0),
                    Err(err) => Fail::Internal(err),
                });
            }
        };
        Ok(BalanceDepositStarsResponse {
            ok: true,
            message: Some(fa("api_balance.stars_invoice_ready").into()),
            tx_id: Some(tx.id),
            invoice_no: Some(tx.invoice_no),
            amount_irt: Some(amount),
            stars: Some(stars),
            usd_rate_irt: Some(usd_rate_irt),
            star_price_irt: Some(py_round_ndigits(usd_rate_irt as f64 * topup::STAR_USD_PRICE, 2)),
            invoice_url: Some(invoice_url),
            error: None,
        })
    }
    .await;
    finish("Stars deposit failed", result, Some(GENERIC_ERROR))
}

async fn deposit_crypto(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceDepositCryptoRequest>,
) -> ApiResult<Json<BalanceDepositCryptoResponse>> {
    let result: Flow<BalanceDepositCryptoResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let db = &state.app.db;
        let Some(settings) = load_settings(&state).await.filter(|s| s.flag("arz_mode")) else {
            return Err(Fail::refused(fa("api_balance.crypto_off")));
        };
        let currency = request.currency.trim().to_lowercase();
        let Some(coin) = COINS.into_iter().find(|coin| coin.code == currency) else {
            return Err(Fail::refused(fa("api_balance.bad_coin")));
        };
        let amount = request.amount;
        let min = int_setting(&settings, "crypto_deposit_min");
        let max = int_setting(&settings, "crypto_deposit_max");
        if amount < min || amount > max {
            return Err(Fail::Refused(amount_range_error(min, max)));
        }
        if cryptopayments::count_pending_orders(db, user_id).await >= 3 {
            return Err(Fail::refused(fa("api_balance.too_many_pending")));
        }
        let Some(order_id) =
            cryptopayments::allocate_order_id(db, cryptopayments::UNIQUE_AMOUNT_ATTEMPTS).await
        else {
            return Err(Fail::refused(fa("api_balance.invoice_not_created")));
        };
        let rate = int_setting(&settings, coin.rate_key);
        if coin.code == "nano" && rate <= 0 {
            return Err(Fail::Refused(fa_with(
                "api_balance.rate_missing",
                &[("arz", &coin.wallet_type)],
            )));
        }
        let arz = coin.wallet_type;
        let Some(wallet) = wallets::get_wallet_by_type(db, arz).await else {
            return Err(Fail::Refused(fa_with(
                "api_balance.wallet_missing",
                &[("arz", &arz)],
            )));
        };
        let created_at = pgb_core::time::now_secs();
        let amount_crypto = cryptopayments::create_pending_crypto_invoice(
            db,
            order_id,
            user_id,
            arz,
            amount,
            created_at,
            |reserved| {
                let picked = topup::crypto_amount_with_tax(rate, amount, &reserved);
                async move { picked }
            },
            None,
        )
        .await?;
        let Some(amount_crypto) = amount_crypto else {
            return Err(Fail::refused(fa("api_balance.invoice_not_created")));
        };
        let amount_text = float_repr(amount_crypto);
        // The admin log must never delay the invoice the user is waiting on.
        let log_state = state.clone();
        let log = LogText::t(
            "admin_logs.webapp_crypto_invoice",
            &[
                ("coin", &arz),
                ("user_id", &user_id),
                ("order_id", &order_id),
                ("amount", &fmt_int_commas(amount)),
                ("coin_amount", &amount_text),
            ],
        );
        tokio::spawn(async move {
            if !log_state.enqueue_log_markdown(log_type::CRYPTO, log).await {
                tracing::error!("Background admin-log enqueue failed");
            }
        });
        Ok(BalanceDepositCryptoResponse {
            ok: true,
            order_id: Some(order_id),
            wallet_address: Some(wallet.address),
            amount_crypto: Some(amount_text),
            amount_irt: Some(amount),
            currency: Some(currency.to_uppercase()),
            error: None,
        })
    }
    .await;
    finish("Webapp crypto deposit failed", result, Some(GENERIC_ERROR))
}

async fn auto_card_deposit_status(
    State(state): State<ApiState>,
    caller: Caller,
    Body(request): Body<BalanceAutoCardStatusRequest>,
) -> ApiResult<Json<BalanceStatusResponse>> {
    let result: Flow<BalanceStatusResponse> = async {
        let user_id = auth_user(
            &state,
            &caller,
            request.init_data.as_deref(),
            request.session_token.as_deref(),
        )
        .await?;
        let db = &state.app.db;
        let invoice = auto_card::read(db, request.order_id).await?;
        let status = if invoice.is_some_and(|invoice| invoice.id == user_id) {
            "pending"
        } else if transactions::exists_recent_approved(
            db,
            user_id,
            "auto",
            request.amount_irt,
            request.created_at,
        )
        .await?
        {
            "paid"
        } else {
            "expired"
        };
        Ok(BalanceStatusResponse {
            ok: true,
            status: Some(status.into()),
            error: None,
        })
    }
    .await;
    finish("Webapp auto card status failed", result, Some(GENERIC_ERROR))
}
