use std::collections::HashSet;

use async_trait::async_trait;
use pgb_domain::models::{CryptoPayments, Wallet};
use rust_decimal::Decimal;
use serde_json::Value;

use super::trx::dedupe_key;
use super::{
    CryptoChain, Fact, TxDetails, USD_PRICE, chain_tx_hash, decimal_to_f64, py_decimal, quantize, tx_seconds,
};
use crate::Ctx;
use crate::payments::support::{first_truthy, get, parse_py_int, py_str, truthy};

pub struct TonChain {
    pub testnet: bool,
}

pub struct TonCenter {
    base_url: &'static str,
}

const FACTS: [Fact; 3] = [
    Fact::Amount {
        title: "crypto_invoice.amount_ton",
        unit: "TON",
    },
    Fact::Price {
        title: "crypto_invoice.rate_ton",
        setting: "arz_ton",
    },
    USD_PRICE,
];

async fn fetch_ton_transactions(
    http: &reqwest::Client,
    base_url: &str,
    address: &str,
    order_id: &str,
) -> anyhow::Result<Vec<Value>> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let url = format!("{base_url}/getTransactions");
    let result = async {
        tracing::debug!(
            "TonCenter API request: {url}, params: {{'address': '{address}', 'limit': 50, 'archival': True}}"
        );
        let response = http
            .get(&url)
            .query(&[("address", address), ("limit", "50"), ("archival", "true")])
            .send()
            .await?;
        let status = response.status().as_u16();
        tracing::debug!("TonCenter API response status: {status}");
        anyhow::ensure!(status == 200, "TonCenter answered {status}");
        let data: Value = response.json().await?;
        match &data {
            Value::Object(map) => tracing::info!(
                "TonCenter API response structure: {:?}",
                map.keys().collect::<Vec<_>>()
            ),
            _ => tracing::info!("TonCenter API response structure: not a dict"),
        }
        anyhow::ensure!(data.is_object(), "unexpected TonCenter response");
        if truthy(get(&data, "ok")) {
            let transactions = match data.get("result") {
                Some(Value::Array(rows)) => rows.clone(),
                None => Vec::new(),
                Some(_) => anyhow::bail!("unexpected TonCenter result"),
            };
            tracing::debug!("Found {} transactions in response", transactions.len());
            for tx in transactions {
                let tx_id = get(&tx, "transaction_id");
                let hash = match tx_id {
                    Value::Object(map) => map.get("hash").cloned().unwrap_or(Value::Null),
                    id if truthy(id) => Value::String(py_str(id)),
                    _ => get(&tx, "hash").clone(),
                };
                if truthy(&hash) && seen.insert(dedupe_key(&hash)) {
                    found.push(tx);
                }
            }
            if !found.is_empty() {
                tracing::info!(
                    "✅ Found {} unique transactions from TonCenter for payment {order_id}",
                    found.len()
                );
            }
        } else {
            let error = data
                .get("error")
                .map_or_else(|| "Unknown error".to_string(), py_str);
            anyhow::bail!("TonCenter API returned error: {error}");
        }
        Ok(())
    };
    result.await?;
    Ok(found)
}

fn extract_amount(tx: &Value) -> anyhow::Result<Option<f64>> {
    tracing::debug!("🔍 _extract_transaction_amount called");
    let in_msg = get(tx, "in_msg");
    if truthy(in_msg) {
        let amount = get(in_msg, "value");
        tracing::debug!("in_msg.value: {}", py_str(amount));
        if truthy(amount) {
            let nanos = match amount {
                Value::String(text) => match parse_py_int(text) {
                    Some(value) => Decimal::from(value),
                    None => {
                        tracing::error!("Failed to convert amount string to int: {text}");
                        return Ok(None);
                    }
                },
                Value::Number(number) => match number.as_i64() {
                    Some(value) => Decimal::from(value),
                    None => py_decimal(&py_str(amount))?,
                },
                Value::Bool(flag) => Decimal::from(i64::from(*flag)),
                other => anyhow::bail!("invalid TON amount {other}"),
            };
            if nanos > Decimal::ZERO {
                let ton = nanos / Decimal::from(1_000_000_000i64);
                tracing::debug!("Converted {} nanoTONs to {} TON", py_str(amount), ton);
                return Ok(Some(decimal_to_f64(ton)?));
            }
        }
    }
    tracing::error!("❌ Amount not found in transaction");
    Ok(None)
}

fn tx_id_fields(tx: &Value) -> (Value, Value) {
    let tx_id = get(tx, "transaction_id");
    if let Value::Object(map) = tx_id {
        return (
            map.get("lt").cloned().unwrap_or(Value::Null),
            map.get("hash").cloned().unwrap_or(Value::Null),
        );
    }
    if let Some(hash) = first_truthy(tx, &["hash", "transaction_hash"]) {
        return (Value::Null, hash.clone());
    }
    if truthy(tx_id) {
        return (Value::Null, Value::String(py_str(tx_id)));
    }
    (Value::Null, Value::Null)
}

fn tonscan_url(testnet: bool, lt: &Value, hash: &str, address: &str) -> Option<String> {
    if !truthy(lt) || hash.is_empty() || hash == "N/A" {
        return None;
    }
    let base = if testnet {
        "https://testnet.tonscan.org"
    } else {
        "https://tonscan.org"
    };
    let hash_url = hash.replace('+', "-").replace('/', "_");
    let hash_url = hash_url.trim_end_matches('=');
    Some(format!("{base}/tx/{}:{hash_url}:{address}", py_str(lt)))
}

#[async_trait]
impl CryptoChain for TonChain {
    type Item = Value;
    type Prep = TonCenter;

    fn arz(&self) -> &'static str {
        "TON"
    }
    fn label(&self) -> &'static str {
        "TON"
    }
    fn asset(&self) -> &'static str {
        "TON"
    }
    fn expiry_tag(&self) -> &'static str {
        "ton"
    }
    fn block_label(&self) -> &'static str {
        "crypto_invoice.block"
    }
    fn credit_facts(&self) -> &[Fact] {
        &FACTS
    }
    fn expiry_facts(&self) -> &[Fact] {
        &FACTS
    }

    fn prepare(&self, ctx: &Ctx, wallet: Option<&Wallet>) -> Option<TonCenter> {
        let Some(wallet) = wallet else {
            tracing::debug!("TON wallet not configured — skipping payment check");
            return None;
        };
        let testnet = ctx.app.config.ton_testnet_mode.as_deref() == Some("testnet");
        if testnet {
            tracing::debug!("🔧 TON Testnet mode: Testnet - Address: {}", wallet.address);
            return Some(TonCenter {
                base_url: "https://testnet.toncenter.com/api/v2",
            });
        }
        Some(TonCenter {
            base_url: "https://toncenter.com/api/v2",
        })
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        api: &TonCenter,
        address: &str,
        pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<Value>> {
        let earliest = pending.iter().map(|p| p.createtime).min().unwrap_or(0);
        tracing::info!(
            "Fetching TON txs for {} pending payments, earliest={earliest}",
            pending.len()
        );
        let all = fetch_ton_transactions(http, api.base_url, address, "None").await?;
        tracing::debug!("Fetched {} total transactions from TonCenter", all.len());
        Ok(all)
    }

    fn tx_time(&self, item: &Value) -> anyhow::Result<Option<i64>> {
        Ok(tx_seconds(get(item, "utime")))
    }

    fn log_candidates(&self, payment: &CryptoPayments, candidates: &[&Value]) {
        tracing::debug!(
            "Checking TON payment {} amount={} createtime={}",
            payment.order_id,
            payment.amount,
            payment.createtime
        );
        tracing::debug!(
            "Found {} TON txs after createtime for payment {}",
            candidates.len(),
            payment.order_id
        );
    }

    fn inspect_candidate(&self, item: &Value, payment: &CryptoPayments, address: &str) {
        let destination = match get(item, "in_msg") {
            Value::Object(map) => map.get("destination").map_or_else(String::new, py_str),
            _ => String::new(),
        };
        tracing::debug!(
            "TON tx destination={destination} wallet={address} payment={}",
            payment.order_id
        );
    }

    fn accepts(&self, item: &Value, payment_amount: &str, _address: &str) -> anyhow::Result<bool> {
        tracing::debug!("TON validate payment_amount={payment_amount}");
        let Some(amount) = extract_amount(item)? else {
            tracing::debug!(
                "TON amount extraction failed for tx={}",
                py_str(get(item, "transaction_id"))
            );
            return Ok(false);
        };
        let left = quantize(py_decimal(payment_amount)?, 12);
        let right = quantize(py_decimal(&pgb_domain::pyfmt::float_repr(amount))?, 12);
        tracing::debug!("TON compare payment={left} tx={right}");
        let valid = left == right;
        if !valid {
            tracing::debug!(
                "TON amount mismatch payment={left} tx={right} diff={}",
                (left - right).abs()
            );
        }
        Ok(valid)
    }

    fn tx_details(&self, item: &Value, address: &str) -> TxDetails {
        ton_details(item, address, self.testnet)
    }

    fn tx_hash(&self, item: &Value) -> Option<String> {
        chain_tx_hash(item)
    }
}

fn ton_details(tx: &Value, address: &str, testnet: bool) -> TxDetails {
    let in_msg = match get(tx, "in_msg") {
        value if truthy(value) => value.clone(),
        _ => Value::Object(Default::default()),
    };
    let (lt, hash) = tx_id_fields(tx);
    let hash = if truthy(&hash) {
        py_str(&hash)
    } else {
        "N/A".to_string()
    };
    let explorer = tonscan_url(testnet, &lt, &hash, address);
    let pick = |sources: &[(&Value, &str)], default: &str| {
        sources
            .iter()
            .map(|(source, key)| get(source, key))
            .find(|value| truthy(value))
            .map_or_else(|| default.to_string(), py_str)
    };
    TxDetails {
        from: pick(
            &[(&in_msg, "source"), (&in_msg, "source_address"), (tx, "from")],
            "N/A",
        ),
        to: pick(
            &[
                (&in_msg, "destination"),
                (&in_msg, "destination_address"),
                (tx, "to"),
            ],
            address,
        ),
        timestamp: first_truthy(tx, &["utime", "now", "timestamp"])
            .cloned()
            .unwrap_or(Value::from(0)),
        block: first_truthy(tx, &["block", "block_seqno"]).map_or_else(|| "N/A".into(), py_str),
        confirmed: tx.get("confirmed").is_none_or(truthy),
        explorer: explorer.map(|url| ("admin_logs.crypto_on_ton_explorer", url)),
        hash,
    }
}
