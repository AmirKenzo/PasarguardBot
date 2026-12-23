use std::collections::HashSet;

use async_trait::async_trait;
use pgb_domain::models::{CryptoPayments, Wallet};
use serde_json::Value;

use super::{CryptoChain, Fact, TxDetails, USD_PRICE, amount_matches, chain_tx_hash, tx_seconds, utc_text};
use crate::Ctx;
use crate::payments::support::{first_truthy, get, parse_py_float, py_int, py_str, truthy};

const NATIVE_TRX_TOKEN_ID: &str = "_";
const TRANSFER_CONTRACT_TYPE: i64 = 1;

pub struct TrxChain;

pub struct TronApi {
    pub base_url: &'static str,
    pub api_key: Option<String>,
}

impl TronApi {
    pub fn for_wallet(ctx: &Ctx, wallet: &Wallet) -> Self {
        let base_url = match ctx.app.config.trx_testnet_mode.as_deref() {
            Some("nile") => "https://nileapi.tronscan.org",
            Some("shasta") => "https://shastapi.tronscan.org",
            _ => "https://apilist.tronscanapi.com",
        };
        let api_key = wallet.api_key.clone().filter(|key| !key.is_empty());
        Self { base_url, api_key }
    }

    pub fn get(&self, http: &reqwest::Client, path: &str) -> reqwest::RequestBuilder {
        let request = http.get(format!("{}{path}", self.base_url));
        match &self.api_key {
            Some(key) => request.header("TRON-PRO-API-KEY", key),
            None => request,
        }
    }
}

pub fn dedupe_key(value: &Value) -> String {
    match value {
        Value::String(text) => format!("s:{text}"),
        other => format!("j:{other}"),
    }
}

async fn fetch_page(request: reqwest::RequestBuilder) -> anyhow::Result<Option<Vec<Value>>> {
    let response = request.send().await?;
    if response.status().as_u16() != 200 {
        return Ok(None);
    }
    let data: Value = response.json().await?;
    anyhow::ensure!(data.is_object(), "unexpected TronScan response");
    match get(&data, "data") {
        Value::Array(rows) if !rows.is_empty() => Ok(Some(rows.clone())),
        value if truthy(value) => anyhow::bail!("unexpected TronScan data"),
        _ => Ok(Some(Vec::new())),
    }
}

fn collect_new(rows: Vec<Value>, seen: &mut HashSet<String>, found: &mut Vec<Value>) -> usize {
    let mut count = 0;
    for tx in rows {
        let Some(hash) = first_truthy(&tx, &["hash", "transactionHash"]) else {
            continue;
        };
        if seen.insert(dedupe_key(hash)) {
            found.push(tx);
            count += 1;
        }
    }
    count
}

async fn fetch_trx_transactions(
    http: &reqwest::Client,
    api: &TronApi,
    address: &str,
    start_time: i64,
    order_id: &str,
) -> anyhow::Result<Vec<Value>> {
    let mut answered = false;
    let mut found = Vec::new();
    let mut seen = HashSet::new();

    let first = api.get(http, "/api/transaction").query(&[
        ("limit", "50"),
        ("address", address),
        ("start_timestamp", &start_time.to_string()),
    ]);
    match fetch_page(first).await {
        Ok(Some(rows)) => {
            let count = collect_new(rows, &mut seen, &mut found);
            if count > 0 {
                tracing::debug!("Found {count} transactions from /api/transaction for payment {order_id}");
                return Ok(found);
            }
            answered = true;
        }
        Ok(None) => {}
        Err(err) => {
            tracing::error!("Failed to fetch from /api/transaction for payment {order_id}: {err}")
        }
    }

    let second = api.get(http, "/api/new/transfer").query(&[
        ("limit", "50"),
        ("address", address),
        ("start_timestamp", &start_time.to_string()),
        ("toAddress", address),
    ]);
    match fetch_page(second).await {
        Ok(Some(rows)) => {
            let count = collect_new(rows, &mut seen, &mut found);
            if count > 0 {
                tracing::debug!("Found {count} transactions from /api/new/transfer for payment {order_id}");
            }
            answered = true;
        }
        Ok(None) => {}
        Err(err) => {
            tracing::error!("Failed to fetch from /api/new/transfer for payment {order_id}: {err}")
        }
    }
    anyhow::ensure!(answered, "TronScan did not answer");
    Ok(found)
}

fn is_native_trx_transfer(tx: &Value) -> anyhow::Result<bool> {
    let contract_type = get(tx, "contractType");
    if !contract_type.is_null() {
        let kind =
            py_int(contract_type).ok_or_else(|| anyhow::anyhow!("invalid contractType {contract_type}"))?;
        if kind != TRANSFER_CONTRACT_TYPE {
            return Ok(false);
        }
    }
    let contract_ret = get(tx, "contractRet");
    if !contract_ret.is_null() && contract_ret.as_str() != Some("SUCCESS") {
        return Ok(false);
    }
    if get(tx, "revert") == &Value::Bool(true) {
        return Ok(false);
    }
    match get(tx, "tokenInfo") {
        Value::Object(info) => Ok(py_str(info.get("tokenId").unwrap_or(&Value::Null)) == NATIVE_TRX_TOKEN_ID),
        Value::Null => Ok(!contract_type.is_null()),
        _ => Ok(false),
    }
}

pub fn extract_amount(tx: &Value, decimals: i32) -> anyhow::Result<Option<f64>> {
    let raw = first_truthy(tx, &["amount", "amount_str", "value", "quant"]);
    let amount = match raw {
        None => 0.0,
        Some(Value::String(text)) => parse_py_float(text).unwrap_or(0.0),
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(other) => anyhow::bail!("invalid transfer amount {other}"),
    };
    if amount == 0.0 {
        return Ok(None);
    }
    Ok(Some(amount / 10f64.powi(decimals)))
}

impl TrxChain {
    fn details(tx: &Value, address: &str) -> TxDetails {
        let hash = first_truthy(tx, &["hash"])
            .cloned()
            .unwrap_or_else(|| tx.get("transactionHash").cloned().unwrap_or("N/A".into()));
        let hash = py_str(&hash);
        let field =
            |keys: &[&str], default: &str| first_truthy(tx, keys).map_or_else(|| default.to_string(), py_str);
        TxDetails {
            explorer: Some(("admin_logs.crypto_on_tronscan", hash.clone())),
            hash,
            from: field(&["from", "fromAddress", "ownerAddress"], "N/A"),
            to: field(&["to", "toAddress", "ownerAddress"], address),
            timestamp: first_truthy(tx, &["timestamp", "block_timestamp"])
                .cloned()
                .unwrap_or(Value::from(0)),
            block: field(&["block", "blockNumber"], "N/A"),
            confirmed: tx.get("confirmed").is_some_and(truthy),
        }
    }
}

pub fn recipient_matches(recipient: Option<&Value>, address: &str) -> anyhow::Result<bool> {
    match recipient {
        None => Ok(true),
        Some(Value::String(to)) => Ok(to.to_lowercase() == address.to_lowercase()),
        Some(other) => anyhow::bail!("invalid recipient {other}"),
    }
}

#[async_trait]
impl CryptoChain for TrxChain {
    type Item = Value;
    type Prep = TronApi;

    fn arz(&self) -> &'static str {
        "TRX"
    }
    fn label(&self) -> &'static str {
        "TRX"
    }
    fn asset(&self) -> &'static str {
        "TRX"
    }
    fn expiry_tag(&self) -> &'static str {
        "trx"
    }
    fn block_label(&self) -> &'static str {
        "crypto_invoice.block"
    }
    fn credit_facts(&self) -> &[Fact] {
        const FACTS: [Fact; 3] = [
            Fact::Amount {
                title: "crypto_invoice.amount_trx",
                unit: "TRX",
            },
            Fact::Price {
                title: "crypto_invoice.rate_trx",
                setting: "arz_trx",
            },
            USD_PRICE,
        ];
        &FACTS
    }
    fn expiry_facts(&self) -> &[Fact] {
        const FACTS: [Fact; 3] = [
            Fact::Amount {
                title: "crypto_invoice.amount_trx",
                unit: "TRX",
            },
            USD_PRICE,
            Fact::Price {
                title: "crypto_invoice.rate_trx",
                setting: "arz_trx",
            },
        ];
        &FACTS
    }

    fn prepare(&self, ctx: &Ctx, wallet: Option<&Wallet>) -> Option<TronApi> {
        let Some(wallet) = wallet else {
            tracing::debug!("TRX wallet not configured — skipping payment check");
            return None;
        };
        match ctx.app.config.trx_testnet_mode.as_deref() {
            Some("nile") => {
                tracing::debug!("🔧 TRX Testnet mode: Nile Testnet - Address: {}", wallet.address)
            }
            Some("shasta") => tracing::debug!(
                "🔧 TRX Testnet mode: Shasta Testnet - Address: {}",
                wallet.address
            ),
            _ => {}
        }
        Some(TronApi::for_wallet(ctx, wallet))
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        api: &TronApi,
        address: &str,
        pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<Value>> {
        let earliest_ms = pending.iter().map(|p| p.createtime).min().unwrap_or(0) * 1000;
        tracing::info!(
            "Fetching TRX txs for {} pending payments from start_ms={earliest_ms} address={address}",
            pending.len()
        );
        fetch_trx_transactions(http, api, address, earliest_ms, "batch").await
    }

    fn tx_time(&self, item: &Value) -> anyhow::Result<Option<i64>> {
        let raw = first_truthy(item, &["timestamp", "block_timestamp"]).unwrap_or(&Value::Null);
        Ok(tx_seconds(raw))
    }

    fn log_candidates(&self, payment: &CryptoPayments, candidates: &[&Value]) {
        if !candidates.is_empty() {
            tracing::debug!(
                "Processing {} TRX txs for payment {}",
                candidates.len(),
                payment.order_id
            );
        }
    }

    fn accepts(&self, item: &Value, payment_amount: &str, address: &str) -> anyhow::Result<bool> {
        let to = first_truthy(item, &["to", "toAddress", "ownerAddress"]);
        if !recipient_matches(to, address)? {
            return Ok(false);
        }
        if !is_native_trx_transfer(item)? {
            return Ok(false);
        }
        let Some(amount) = extract_amount(item, 6)? else {
            return Ok(false);
        };
        amount_matches(payment_amount, amount)
    }

    fn tx_details(&self, item: &Value, address: &str) -> TxDetails {
        Self::details(item, address)
    }

    fn tx_hash(&self, item: &Value) -> Option<String> {
        chain_tx_hash(item)
    }

    fn tx_time_text(&self, timestamp: f64) -> Option<String> {
        // TronScan timestamps are in milliseconds.
        utc_text(timestamp / 1000.0)
    }
}
