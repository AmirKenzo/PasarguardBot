use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n, fa, fa_with};
use pgb_services::LogText;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use pgb_core::time::now_secs;
use pgb_domain::format::{ascii_digit, time_date};
use pgb_domain::models::User;
use pgb_domain::repo::{discount_codes, secrets, settings as settings_repo, user as user_repo};
use pgb_services::payments::support::send_text;
use pgb_services::webapp::user_message;
use pgb_telegram::ParseMode;
use rand::Rng;
use serde_json::Value;

use crate::auth::init_data::{parse_init_data, validate_webapp_data};
use crate::auth::session::{create_session_token, generate_api_key, hash_api_key, parse_session_token};
use crate::auth::store::{OtpSession, otp_key};
use crate::auth::webapp::{
    AuthError, GENERIC_ERROR, SESSION_INVALID, authenticate_user, ensure_not_banned, init_data_user_id,
};
use crate::auth::{compare_digest, now};
use crate::error::{ApiError, ApiResult};
use crate::extract::{Body, Caller, RawQuery};
use crate::models::webapp::auth::{
    ApiKeyGenerateRequest, ApiKeyGenerateResponse, ApiKeyLoginRequest, LogoutRequest, PhoneLoginStartRequest,
    PhoneLoginVerifyRequest, WebAppChangeResponse, WebAppInfoResponse,
};
use crate::models::webapp::common::{
    DiscountInfo, TransactionStats, TransactionStatsSummary, UserProfile, WebAppAuthRequest, WebAppUserData,
};
use crate::response::{Failure, Json};
use crate::routes::webhook::payment_page::bot_link;
use crate::routing::Router;
use crate::state::ApiState;
use pgb_services::payments::stats::{IR_GATEWAYS, PaidWindow, gateway_totals};

pub fn router() -> Router {
    Router::new()
        .get("/webapp/info", get_webapp_info)
        .post("/webapp/otp/start", start_phone_login)
        .post("/webapp/otp/verify", verify_phone_login)
        .post("/webapp/auth/api-key", login_with_api_key)
        .post("/webapp/profile/api-key/generate", generate_profile_api_key)
        .get("/webapp/info/session", get_webapp_info_session)
        .post("/webapp/logout", logout)
}

#[derive(Debug)]
pub enum Rejection {
    User(String),
    Internal(anyhow::Error),
}

impl Rejection {
    pub fn user(message: impl Into<String>) -> Self {
        Self::User(message.into())
    }
}

impl From<AuthError> for Rejection {
    fn from(err: AuthError) -> Self {
        match err {
            AuthError::Internal(err) => Self::Internal(err),
            other => Self::User(other.user_message().to_string()),
        }
    }
}

impl From<anyhow::Error> for Rejection {
    fn from(err: anyhow::Error) -> Self {
        match user_message(&err) {
            Some(message) => Self::User(message),
            None => Self::Internal(err),
        }
    }
}

impl From<sqlx::Error> for Rejection {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(err.into())
    }
}

pub type Outcome<T> = Result<T, Rejection>;

pub fn reply<T: Failure>(outcome: Outcome<T>, context: &str, generic: &str) -> Json<T> {
    Json(match outcome {
        Ok(value) => value,
        Err(Rejection::User(message)) => T::failure(message),
        Err(Rejection::Internal(err)) => {
            tracing::error!("{context} failed: {err:#}");
            T::failure(generic)
        }
    })
}

pub async fn authenticate(
    state: &ApiState,
    caller: &Caller,
    init_data: Option<&str>,
    session_token: Option<&str>,
) -> Outcome<i64> {
    authenticate_user(state, &caller.auth, init_data, session_token)
        .await?
        .ok_or_else(|| Rejection::Internal(anyhow::anyhow!("init data carries no user id")))
}

pub async fn authenticate_request(
    state: &ApiState,
    caller: &Caller,
    auth: &WebAppAuthRequest,
) -> Outcome<i64> {
    authenticate(
        state,
        caller,
        auth.init_data.as_deref(),
        auth.session_token.as_deref(),
    )
    .await
}

pub async fn verify_caller(state: &ApiState, caller: &Caller, auth: &WebAppAuthRequest) -> Outcome<()> {
    authenticate_user(
        state,
        &caller.auth,
        auth.init_data.as_deref(),
        auth.session_token.as_deref(),
    )
    .await?;
    Ok(())
}

async fn discount_info(state: &ApiState, user_id: i64) -> Option<DiscountInfo> {
    let code = discount_codes::get_code_whith_user_id(&state.app.db, user_id).await?;
    Some(DiscountInfo {
        code: code.code,
        percent: code.discount_percentage,
        times_used: code.times_used.unwrap_or(0),
        usage_limit: code.usage_limit.unwrap_or(0),
        is_public: code.is_public.unwrap_or(false),
        expiration_timestamp: code.expiration_date.filter(|ts| *ts != 0),
    })
}

async fn transaction_stats(state: &ApiState, user_id: i64) -> TransactionStatsSummary {
    let window = PaidWindow {
        user_id: Some(user_id),
        ..PaidWindow::default()
    };
    let totals = match gateway_totals(&state.app.db, window).await {
        Ok(totals) => totals,
        Err(err) => {
            tracing::error!("Error getting transaction stats: {err}");
            Default::default()
        }
    };
    let stats = |key: &str| {
        let total = totals.get(key);
        TransactionStats {
            count: total.count,
            total_amount: total.total_amount,
        }
    };
    TransactionStatsSummary {
        manual: stats("manual"),
        crypto: stats("crypto"),
        stars: stats("stars"),
        tonpays: stats("tonpays"),
        ir_gateways: IR_GATEWAYS
            .iter()
            .map(|key| (key.to_string(), stats(key)))
            .collect(),
    }
}

const PROFILE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);
const PROFILE_TTL: Duration = Duration::from_secs(60 * 60);
const PROFILE_RETRY: Duration = Duration::from_secs(60);
const PROFILE_CACHE_PRUNE_ABOVE: usize = 2048;

static PROFILES: LazyLock<Mutex<HashMap<i64, (Instant, WebAppUserData)>>> = LazyLock::new(Default::default);

async fn telegram_profile(state: &ApiState, user_id: i64) -> WebAppUserData {
    if let Ok(cache) = PROFILES.lock()
        && let Some((expires, profile)) = cache.get(&user_id)
        && *expires > Instant::now()
    {
        return profile.clone();
    }
    let lookup = tokio::time::timeout(PROFILE_LOOKUP_TIMEOUT, state.tg.get_user(user_id)).await;
    let (ttl, profile) = match lookup {
        Ok(Ok(info)) => (
            PROFILE_TTL,
            WebAppUserData {
                id: user_id,
                username: info.username,
                first_name: info.first_name,
                last_name: info.last_name,
                photo_url: None,
            },
        ),
        _ => (
            PROFILE_RETRY,
            WebAppUserData {
                id: user_id,
                ..WebAppUserData::default()
            },
        ),
    };
    if let Ok(mut cache) = PROFILES.lock() {
        let now = Instant::now();
        if cache.len() > PROFILE_CACHE_PRUNE_ABOVE {
            cache.retain(|_, (expires, _)| *expires > now);
        }
        cache.insert(user_id, (now + ttl, profile.clone()));
    }
    profile
}

async fn build_user_profile(
    state: &ApiState,
    user_id: i64,
    user: Option<&User>,
    telegram_user: Option<&WebAppUserData>,
) -> UserProfile {
    let telegram_user = match telegram_user {
        Some(telegram_user) => telegram_user.clone(),
        None => telegram_profile(state, user_id).await,
    };
    UserProfile {
        id: user_id,
        username: telegram_user.username,
        first_name: telegram_user.first_name,
        last_name: telegram_user.last_name,
        photo_url: telegram_user.photo_url,
        invite: user.and_then(|u| u.invite).unwrap_or(0),
        amount: user.and_then(|u| u.amount).unwrap_or(0),
        safe: user.and_then(|u| u.safe_mode).unwrap_or(false),
        number: user.and_then(|u| u.number.clone()),
        join_date: user.and_then(|u| u.time_s).filter(|ts| *ts != 0),
        discount: discount_info(state, user_id).await,
        transactions: transaction_stats(state, user_id).await,
        has_api_key: user
            .and_then(|u| u.api_key_hash.as_deref())
            .is_some_and(|hash| !hash.is_empty()),
        api_key_created_at: user.and_then(|u| u.api_key_created_at).filter(|ts| *ts != 0),
    }
}

pub async fn build_user_payload_no_services(
    state: &ApiState,
    user_id: i64,
    telegram_user: Option<&WebAppUserData>,
    user_record: Option<User>,
) -> anyhow::Result<WebAppInfoResponse> {
    let db = &state.app.db;
    let mut user = user_record;
    if user.is_none() {
        user = user_repo::read_user(db, user_id).await?;
        if user.is_none() {
            let stamp = time_date(None)?.stamp;
            let register = user_repo::add_user(db, user_id, "start", Some(stamp), None);
            match tokio::time::timeout(Duration::from_secs(5), register).await {
                Ok(Ok(())) => user = user_repo::read_user(db, user_id).await?,
                Ok(Err(err)) => {
                    tracing::warn!("webapp: failed to auto-register user {user_id}: {err}")
                }
                Err(_) => tracing::warn!("webapp: failed to auto-register user {user_id}: timeout"),
            }
        }
    }

    let profile = build_user_profile(state, user_id, user.as_ref(), telegram_user).await;
    let api_key_login_mode = settings_repo::get_settings(db)
        .await
        .and_then(|s| s.get_str("api_key_login_mode"))
        .unwrap_or_else(|| "none".to_string());
    Ok(WebAppInfoResponse {
        ok: true,
        user: Some(profile),
        api_key_login_mode,
        ..WebAppInfoResponse::default()
    })
}

async fn send_login_notification(state: &ApiState, user_id: i64, method: &str, user: &User) {
    let result = async {
        let now = time_date(None)?;
        let text = |lang: &str, time: &str| {
            let i18n = I18n::global();
            let phone = user
                .number
                .clone()
                .filter(|number| !number.is_empty())
                .unwrap_or_else(|| i18n.t("format.unknown", Some(lang), &[]));
            i18n.t(
                "admin_logs.webapp_login",
                Some(lang),
                &[
                    ("phone", &phone),
                    ("user_id", &user_id),
                    ("method", &i18n.t(method, Some(lang), &[])),
                    ("time", &time),
                ],
            )
        };
        let log = LogText::new(text(DEFAULT_LANGUAGE, &now.jf), text("en", &now.mf)).about(user_id);
        state.enqueue_log_markdown("user_registration", log).await;
        anyhow::Ok(())
    };
    if let Err(err) = result.await {
        tracing::warn!("Failed to send login notification: {err}");
    }
}

async fn session_payload(state: &ApiState, user_id: i64, user: User) -> anyhow::Result<WebAppInfoResponse> {
    let version = user_repo::get_session_version(&state.app.db, user_id).await?;
    let token = create_session_token(user_id, version)?;
    let mut payload = build_user_payload_no_services(state, user_id, None, Some(user)).await?;
    payload.session_token = Some(token);
    Ok(payload)
}

fn telegram_user(id: i64, user_json: &str) -> WebAppUserData {
    let parsed = crate::json::loads_str(user_json).unwrap_or(Value::Null);
    let text = |key: &str| parsed.get(key).and_then(Value::as_str).map(str::to_string);
    WebAppUserData {
        id,
        username: text("username"),
        first_name: text("first_name"),
        last_name: text("last_name"),
        photo_url: text("photo_url"),
    }
}

async fn get_webapp_info(
    State(state): State<ApiState>,
    caller: Caller,
    query: RawQuery,
) -> ApiResult<Json<WebAppInfoResponse>> {
    let params = match &caller.auth.init_data {
        Some(header_init) => parse_init_data(header_init),
        None => query.to_map(),
    };
    let bot_token = state.app.config.bot_token.expose();
    if let Err(message) = validate_webapp_data(&params, bot_token).map_err(ApiError::Internal)? {
        return Ok(Json(WebAppInfoResponse::failure(message)));
    }
    let outcome = async {
        let Some(user_json) = params.get("user").filter(|json| !json.is_empty()) else {
            return Err(Rejection::user(fa("api_auth.user_not_found")));
        };
        let user_id = init_data_user_id(Some(user_json))?
            .ok_or_else(|| Rejection::Internal(anyhow::anyhow!("init data user has no id")))?;
        ensure_not_banned(&state, user_id).await?;
        let telegram = telegram_user(user_id, user_json);
        Ok(build_user_payload_no_services(&state, user_id, Some(&telegram), None).await?)
    }
    .await;
    Ok(reply(outcome, "Webapp get_webapp_info", GENERIC_ERROR))
}

async fn start_phone_login(
    State(state): State<ApiState>,
    caller: Caller,
    Body(req): Body<PhoneLoginStartRequest>,
) -> Json<WebAppChangeResponse> {
    let outcome = async {
        let store = state.auth();
        store.prune();
        let user = user_repo::get_user_by_phone(&state.app.db, &req.phone).await?;
        let key = match &user {
            Some(user) => otp_key(
                user.number
                    .as_deref()
                    .filter(|number| !number.is_empty())
                    .unwrap_or(&req.phone),
            ),
            None => otp_key(req.phone.trim()),
        };
        let ip_key = format!("otp-ip:{}", caller.client_ip("unknown"));
        if !store.try_register_otp_start(&key, &ip_key) {
            return Err(Rejection::user(fa("api_auth.too_many_requests")));
        }
        let Some(user) = user else {
            return Ok(WebAppChangeResponse {
                error: Some(fa("api_auth.phone_not_registered").into()),
                bot_url: bot_link(&state).await,
                ..WebAppChangeResponse::default()
            });
        };
        ensure_not_banned(&state, user.id).await?;

        let code = format!("{:06}", rand::rng().random_range(0..1_000_000));
        store.set_otp_session(
            &key,
            OtpSession {
                code: code.clone(),
                user_id: user.id,
                exp: now() as i64 + 300,
                attempts: 0,
            },
        );
        let text = fa_with("api_auth.login_code", &[("code", &code)]);
        let _ = send_text(state.ctx(), user.id, &text, ParseMode::CustomMarkdown, None).await;
        Ok(WebAppChangeResponse {
            ok: true,
            ..WebAppChangeResponse::default()
        })
    }
    .await;
    reply(outcome, "Webapp start_phone_login", GENERIC_ERROR)
}

async fn verify_phone_login(
    State(state): State<ApiState>,
    Body(req): Body<PhoneLoginVerifyRequest>,
) -> Json<WebAppInfoResponse> {
    let outcome = async {
        let Some(user) = user_repo::get_user_by_phone(&state.app.db, &req.phone).await? else {
            return Err(Rejection::user(fa("api_auth.phone_not_found")));
        };
        let store = state.auth();
        let key = otp_key(
            user.number
                .as_deref()
                .filter(|number| !number.is_empty())
                .unwrap_or(&req.phone),
        );
        let session = store.otp_session(&key);
        if store.is_otp_locked(&key) {
            store.remove_otp_session(&key);
            return Err(Rejection::user(fa("api_auth.too_many_requests")));
        }
        let Some(session) = session.filter(|session| session.exp >= now() as i64) else {
            store.remove_otp_session(&key);
            return Err(Rejection::user(fa("api_auth.code_expired")));
        };
        if session.attempts >= 5 {
            store.remove_otp_session(&key);
            return Err(Rejection::user(fa("api_auth.too_many_attempts")));
        }
        let code: String = req
            .code
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .map(ascii_digit)
            .collect();
        if !compare_digest(session.code.as_bytes(), code.as_bytes()) {
            store.bump_otp_attempts(&key);
            store.record_otp_failure(&key);
            return Err(Rejection::user(fa("api_auth.wrong_code")));
        }
        store.remove_otp_session(&key);
        store.clear_otp_failures(&key);
        ensure_not_banned(&state, user.id).await?;
        let version = user_repo::get_session_version(&state.app.db, session.user_id).await?;
        let token = create_session_token(session.user_id, version)?;
        let mut payload = build_user_payload_no_services(&state, user.id, None, Some(user.clone())).await?;
        payload.session_token = Some(token);
        send_login_notification(&state, user.id, "admin_logs.login_by_code", &user).await;
        Ok(payload)
    }
    .await;
    reply(outcome, "Webapp verify_phone_login", GENERIC_ERROR)
}

async fn login_with_api_key(
    State(state): State<ApiState>,
    caller: Caller,
    Body(req): Body<ApiKeyLoginRequest>,
) -> Json<WebAppInfoResponse> {
    let outcome = async {
        let client_ip = caller.client_ip("unknown");
        let store = state.auth();
        store.prune();
        if store.is_api_key_login_blocked(&client_ip) {
            return Err(Rejection::user(fa("api_auth.too_many_key_attempts")));
        }
        let raw_key = req.api_key.trim();
        if raw_key.is_empty() {
            return Err(Rejection::user(fa("api_auth.key_missing")));
        }
        let Some(user) = user_repo::get_user_by_api_key_hash(&state.app.db, &hash_api_key(raw_key)).await?
        else {
            store.record_api_key_login_failure(&client_ip);
            return Err(Rejection::user(fa("api_auth.bad_key")));
        };
        ensure_not_banned(&state, user.id).await?;
        let user_id = user.id;
        let payload = session_payload(&state, user_id, user.clone()).await?;
        send_login_notification(&state, user_id, "admin_logs.login_by_key", &user).await;
        Ok(payload)
    }
    .await;
    reply(outcome, "Webapp login_with_api_key", GENERIC_ERROR)
}

async fn generate_profile_api_key(
    State(state): State<ApiState>,
    caller: Caller,
    Body(req): Body<ApiKeyGenerateRequest>,
) -> Json<ApiKeyGenerateResponse> {
    let outcome = async {
        let user_id = authenticate_request(&state, &caller, &req.auth).await?;
        let db = &state.app.db;
        let mode = settings_repo::get_settings(db)
            .await
            .and_then(|settings| settings.get("api_key_login_mode"))
            .unwrap_or_else(|| Value::from("none"));
        if mode == "none" {
            return Err(Rejection::user(fa("api_auth.key_creation_off")));
        }
        let user = user_repo::read_user(db, user_id).await?;
        let has_number = user
            .as_ref()
            .and_then(|user| user.number.as_deref())
            .is_some_and(|number| !number.is_empty());
        if mode == "phone_verified" && !has_number {
            return Err(Rejection::user(fa("api_auth.key_needs_phone")));
        }
        let raw_key = generate_api_key();
        let created_at = now_secs();
        let crypto_key = secrets::get_crypto_key().map_err(anyhow::Error::from)?;
        user_repo::set_user_api_key(
            db,
            user_id,
            &hash_api_key(&raw_key),
            &pgb_domain::crypto::encrypt_data(&raw_key, &crypto_key),
            created_at,
        )
        .await?;
        user_repo::bump_session_version(db, user_id).await?;
        Ok(ApiKeyGenerateResponse {
            ok: true,
            api_key: Some(raw_key),
            created_at: Some(created_at),
            error: None,
        })
    }
    .await;
    reply(outcome, "Webapp generate_profile_api_key", GENERIC_ERROR)
}

fn session_invalid_info(message: &str) -> Json<WebAppInfoResponse> {
    Json(WebAppInfoResponse {
        error_code: Some(SESSION_INVALID.to_string()),
        ..WebAppInfoResponse::failure(message)
    })
}

async fn get_webapp_info_session(
    State(state): State<ApiState>,
    caller: Caller,
    query: RawQuery,
) -> ApiResult<Json<WebAppInfoResponse>> {
    let (token, _) = caller.auth.merge(None, query.get("session_token"));
    let Some(token) = token else {
        return Ok(session_invalid_info(fa("api_auth.token_missing")));
    };
    let store = state.auth();
    store.prune();
    if store.is_revoked(&token) {
        return Ok(session_invalid_info(fa("errors.session_expired")));
    }
    let payload = match parse_session_token(&token).map_err(ApiError::Internal)? {
        Ok(payload) => payload,
        Err(message) => return Ok(session_invalid_info(message)),
    };
    let current = user_repo::get_session_version(&state.app.db, payload.uid).await?;
    if payload.ver != current {
        return Ok(session_invalid_info(fa("api_auth.session_outdated")));
    }
    let outcome = async {
        ensure_not_banned(&state, payload.uid).await?;
        caller.auth.mark_session_verified(&token);
        let mut info = build_user_payload_no_services(&state, payload.uid, None, None).await?;
        info.session_token = Some(token.clone());
        Ok(info)
    }
    .await;
    Ok(reply(outcome, "Webapp get_webapp_info_session", GENERIC_ERROR))
}

async fn logout(
    State(state): State<ApiState>,
    caller: Caller,
    Body(req): Body<LogoutRequest>,
) -> Json<WebAppChangeResponse> {
    let outcome = async {
        let (token, _) = caller.auth.merge(None, Some(&req.session_token));
        let Some(token) = token else {
            return Err(Rejection::user(fa("api_auth.token_missing")));
        };
        let payload = match parse_session_token(&token)? {
            Ok(payload) => payload,
            Err(message) => return Err(Rejection::user(message)),
        };
        state.auth().revoke_session_token(&token);
        let db = &state.app.db;
        if payload.ver == user_repo::get_session_version(db, payload.uid).await? {
            user_repo::bump_session_version(db, payload.uid).await?;
        }
        Ok(WebAppChangeResponse {
            ok: true,
            ..WebAppChangeResponse::default()
        })
    }
    .await;
    reply(outcome, "Webapp logout", GENERIC_ERROR)
}
