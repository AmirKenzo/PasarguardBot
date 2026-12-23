use pgb_core::i18n::fa;
use std::collections::HashMap;
use std::sync::OnceLock;

use axum::body::Body as ResponseBody;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use pgb_domain::repo;
use rand::RngCore;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::tg_files;
use crate::auth::{compare_digest_str, now, panel};
use crate::error::ApiResult;
use crate::extract::{Body, Caller, Path};
use crate::models::panel::common::{ActionResponse, PageMeta, PagedRequest, PanelRequest, page_meta};
use crate::panel_ops::finance::{self, UnifiedFilter};
use crate::response::{Failure, Json, Reply};
use crate::routing::Router;
use crate::state::ApiState;
use crate::validate::Validate;

pub fn router() -> Router {
    Router::new()
        .post("/panel/transactions", list_transactions)
        .post("/panel/transactions/approve", approve_transaction)
        .post("/panel/transactions/reject", reject_transaction)
        .post("/panel/transactions/request-fix", request_fix)
        .post("/panel/transactions/report-mismatch", report_mismatch)
        .post("/panel/transactions/receipt-link", receipt_link)
        .get("/panel/transactions/receipt/{token}", stream_receipt)
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelTransactionRow {
    pub id: String,
    pub source: String,
    pub method: String,
    pub user_id: Option<i64>,
    pub amount: i64,
    pub status: String,
    pub created_at: Option<i64>,
    pub has_receipt: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PanelTransactionStats {
    pub pending: i64,
    pub approved_7d: i64,
    pub rejected_7d: i64,
    pub approved_volume_7d: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTransactionsRequest {
    #[field(flatten)]
    pub paged: PagedRequest,
    #[field(default = "")]
    pub tx_id: String,
    #[field(default = "")]
    pub user_id: String,
    #[field(default = "")]
    pub amount: String,
    #[field(default = "")]
    pub method: String,
    #[field(default = "")]
    pub status: String,
    #[field(default = 0)]
    pub days: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelTransactionsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub transactions: Vec<PanelTransactionRow>,
    pub meta: PageMeta,
    pub pending_total: i64,
    pub stats: PanelTransactionStats,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelTransactionActionRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub tx_id: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelReceiptLinkResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct ReceiptToken {
    pub token: String,
}

const NO_STORE: &str = "no-store, private";

async fn list_transactions(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransactionsRequest>,
) -> ApiResult<Json<PanelTransactionsResponse>> {
    let db = &state.app.db;
    let request = &payload;
    panel::run(&state, &caller, &payload.paged.auth, |_| async move {
        let filter = UnifiedFilter {
            tx_id: request.tx_id.clone(),
            user_id: request.user_id.clone(),
            amount: request.amount.clone(),
            method: request.method.clone(),
            status: request.status.clone(),
            days: request.days,
        };
        let ((rows, total), badges, stats) = tokio::try_join!(
            async {
                Ok::<_, anyhow::Error>(
                    finance::list_unified_transactions(db, &filter, request.paged.page, request.paged.limit)
                        .await?,
                )
            },
            finance::sidebar_badges(db),
            finance::transaction_stats(db),
        )?;
        Ok(PanelTransactionsResponse {
            transactions: rows
                .into_iter()
                .map(|row| {
                    let has_receipt = row.source == "tx" && row.method == "manual_card";
                    PanelTransactionRow {
                        id: row.raw_id,
                        source: row.source,
                        method: row.method,
                        user_id: row.user_id,
                        amount: row.amount.unwrap_or(0),
                        status: row.status,
                        created_at: row.created_at,
                        has_receipt,
                    }
                })
                .collect(),
            meta: page_meta(total, request.paged.page, request.paged.limit),
            pending_total: badges
                .get("transactions")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
            stats: PanelTransactionStats {
                pending: stats.pending,
                approved_7d: stats.approved_7d,
                rejected_7d: stats.rejected_7d,
                approved_volume_7d: stats.approved_volume_7d,
            },
            ..PanelTransactionsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn approve_transaction(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransactionActionRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let ctx = state.ctx();
    let tx_id = payload.tx_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        if !finance::approve_transaction(ctx, &actor, tx_id).await? {
            return Ok(ActionResponse::failure(fa("api_transactions.not_actionable")));
        }
        Ok(action_message(fa("api_transactions.approved")))
    })
    .await
    .map(Json)
}

async fn reject_transaction(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransactionActionRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let ctx = state.ctx();
    let tx_id = payload.tx_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        if !finance::reject_transaction(ctx, &actor, tx_id).await? {
            return Ok(ActionResponse::failure(fa("api_transactions.not_actionable")));
        }
        Ok(action_message(fa("api_transactions.rejected")))
    })
    .await
    .map(Json)
}

async fn request_fix(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransactionActionRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let ctx = state.ctx();
    let tx_id = payload.tx_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        if !finance::request_receipt_fix_transaction(ctx, &actor, tx_id).await? {
            return Ok(ActionResponse::failure(fa("api_transactions.not_actionable")));
        }
        Ok(action_message(fa("api_transactions.amount_fix_requested")))
    })
    .await
    .map(Json)
}

async fn report_mismatch(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransactionActionRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let ctx = state.ctx();
    let tx_id = payload.tx_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        if !finance::report_card_mismatch_transaction(ctx, &actor, tx_id).await? {
            return Ok(ActionResponse::failure(fa("api_transactions.not_actionable")));
        }
        Ok(action_message(fa("api_transactions.card_mismatch_sent")))
    })
    .await
    .map(Json)
}

fn action_message(message: &str) -> ActionResponse {
    ActionResponse {
        message: Some(message.to_string()),
        ..ActionResponse::default()
    }
}

async fn receipt_link(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransactionActionRequest>,
) -> ApiResult<Json<PanelReceiptLinkResponse>> {
    let api = &state;
    let tx_id = payload.tx_id;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        let tx = repo::transactions::get(&api.app.db, tx_id).await?;
        let has_receipt = tx.is_some_and(|tx| {
            tx.message_id.is_some_and(|id| id != 0) && tx.message_chat_id.is_some_and(|id| id != 0)
        });
        if !has_receipt {
            return Ok(PanelReceiptLinkResponse::failure(fa(
                "api_transactions.no_receipt",
            )));
        }
        let token = api.local::<ReceiptLinks>().create(actor.user_id, tx_id)?;
        Ok(PanelReceiptLinkResponse {
            url: Some(format!("/api/panel/transactions/receipt/{token}")),
            ..PanelReceiptLinkResponse::default()
        })
    })
    .await
    .map(Json)
}

fn plain(status: u16, text: &str) -> Response {
    Reply::bytes(text.to_string())
        .status(status)
        .header("cache-control", NO_STORE)
        .into_response()
}

async fn stream_receipt(
    State(state): State<ApiState>,
    Path(params): Path<ReceiptToken>,
) -> ApiResult<Response> {
    let (admin_id, tx_id) = match state.local::<ReceiptLinks>().consume(&params.token)? {
        Ok(ids) => ids,
        Err(error) => return Ok(plain(403, error)),
    };
    if !state.is_admin(admin_id) {
        return Ok(plain(403, fa("api_transactions.bad_link")));
    }
    let tx = repo::transactions::get(&state.app.db, tx_id).await?;
    let Some((chat_id, message_id)) = tx.and_then(|tx| {
        Some((
            tx.message_chat_id.filter(|id| *id != 0)?,
            tx.message_id.filter(|id| *id != 0)?,
        ))
    }) else {
        return Ok(plain(404, fa("api_transactions.receipt_not_found")));
    };
    let media = tg_files::message_media(state.ctx(), chat_id, message_id).await?;
    let Some(media) = media else {
        return Ok(plain(404, fa("api_transactions.receipt_not_found")));
    };
    let source = tg_files::media_source(&media)
        .ok_or_else(|| anyhow::anyhow!("receipt media of tx {tx_id} cannot be downloaded"))?;
    let chunks = tg_files::iter(state.ctx(), &source);
    let stream = futures_util::stream::unfold(chunks, |mut chunks| async move {
        match chunks.next().await {
            Ok(Some(chunk)) => Some((Ok::<_, std::io::Error>(bytes::Bytes::from(chunk)), chunks)),
            Ok(None) => None,
            Err(err) => Some((Err(std::io::Error::other(err.to_string())), chunks)),
        }
    });
    let mut response = Response::new(ResponseBody::from_stream(stream));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE));
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    Ok(response)
}

const LINK_TTL_SECONDS: f64 = 2.0 * 60.0;
const PRUNE_INTERVAL_SECONDS: f64 = 60.0;

#[derive(Default)]
struct ReceiptLinks {
    state: Mutex<LinkState>,
}

#[derive(Default)]
struct LinkState {
    consumed: HashMap<String, f64>,
    last_prune: f64,
}

impl LinkState {
    fn prune(&mut self, now: f64) {
        if now - self.last_prune < PRUNE_INTERVAL_SECONDS {
            return;
        }
        self.last_prune = now;
        self.consumed
            .retain(|_, consumed_at| now - *consumed_at <= LINK_TTL_SECONDS);
    }
}

fn signing_key() -> anyhow::Result<&'static [u8; 32]> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if let Some(key) = KEY.get() {
        return Ok(key);
    }
    let crypto_key = pgb_domain::repo::secrets::get_crypto_key()?;
    let mut hasher = Sha256::new();
    hasher.update(crypto_key.as_bytes());
    hasher.update(b"|receipt_links");
    let digest: [u8; 32] = hasher.finalize().into();
    Ok(KEY.get_or_init(|| digest))
}

fn sign(body: &str) -> anyhow::Result<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(signing_key()?)?;
    mac.update(body.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit())
}

impl ReceiptLinks {
    fn create(&self, admin_id: i64, tx_id: i64) -> anyhow::Result<String> {
        self.state.lock().prune(now());
        let mut nonce = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        let nonce = URL_SAFE_NO_PAD.encode(nonce);
        let exp = now() as i64 + LINK_TTL_SECONDS as i64;
        let body = format!("{admin_id}.{tx_id}.{exp}.{nonce}");
        let signature = sign(&body)?;
        Ok(format!("{body}.{signature}"))
    }

    fn consume(&self, token: &str) -> anyhow::Result<Result<(i64, i64), &'static str>> {
        let current = now();
        self.state.lock().prune(current);
        let parts: Vec<&str> = token.split('.').collect();
        let [admin_id, tx_id, exp, nonce, signature] = parts.as_slice() else {
            return Ok(Err(fa("errors.token_invalid")));
        };
        if !(all_digits(admin_id)
            && all_digits(tx_id)
            && all_digits(exp)
            && !nonce.is_empty()
            && signature.chars().count() == 64)
        {
            return Ok(Err(fa("errors.token_invalid")));
        }
        let body = format!("{admin_id}.{tx_id}.{exp}.{nonce}");
        if !signature.is_ascii() || !compare_digest_str(&sign(&body)?, signature)? {
            return Ok(Err(fa("errors.token_invalid")));
        }
        let (Ok(admin_id), Ok(tx_id), Ok(exp)) =
            (admin_id.parse::<i64>(), tx_id.parse::<i64>(), exp.parse::<i64>())
        else {
            return Ok(Err(fa("errors.token_invalid")));
        };
        let mut state = self.state.lock();
        if state.consumed.contains_key(*nonce) {
            return Ok(Err(fa("errors.receipt_link_used")));
        }
        state.consumed.insert((*nonce).to_string(), now());
        if exp < current as i64 {
            return Ok(Err(fa("errors.receipt_link_expired")));
        }
        Ok(Ok((admin_id, tx_id)))
    }
}
