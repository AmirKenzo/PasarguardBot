use async_trait::async_trait;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use pgb_domain::models::{CryptoPayments, Wallet};
use serde_json::{Value, json};

use super::{CryptoChain, Fact, TxDetails, amount_matches, chain_tx_hash, tx_seconds, without_url};
use crate::Ctx;
use crate::payments::support::{first_truthy, get, parse_py_float, py_int, py_str, truthy};

const ALCHEMY_POLYGON_RPC: &str = "https://polygon-mainnet.g.alchemy.com/v2/";

pub struct PolChain;

fn network(_: &CryptoPayments) -> String {
    "POL".to_string()
}

fn parse_iso_timestamp(text: &str) -> Option<i64> {
    let cleaned = text.replace('Z', "+00:00");
    if let Ok(at) = DateTime::parse_from_rfc3339(&cleaned) {
        return Some(at.timestamp());
    }
    let naive = NaiveDateTime::parse_from_str(&cleaned, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(&cleaned, "%Y-%m-%d %H:%M:%S%.f"))
        .ok()?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|at| at.timestamp())
}

fn transfer_timestamp(item: &Value) -> anyhow::Result<i64> {
    if let Value::String(block_ts) = get(get(item, "metadata"), "blockTimestamp")
        && !block_ts.is_empty()
        && let Some(seconds) = parse_iso_timestamp(block_ts)
    {
        return Ok(seconds);
    }
    let raw = get(item, "timestamp");
    if !truthy(raw) {
        return Ok(0);
    }
    py_int(raw).ok_or_else(|| anyhow::anyhow!("invalid transfer timestamp {raw}"))
}

async fn fetch_pol_transfers(
    http: &reqwest::Client,
    api_key: &str,
    address: &str,
    order_id: &str,
) -> anyhow::Result<Vec<Value>> {
    let url = format!("{ALCHEMY_POLYGON_RPC}{}", api_key.trim());
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "alchemy_getAssetTransfers",
        "params": [{
            "toAddress": address,
            "category": ["external"],
            "order": "desc",
            "withMetadata": true,
            "excludeZeroValue": true,
            "maxCount": "0x64",
        }],
    });
    let result = async {
        let response = http.post(&url).json(&body).send().await?.error_for_status()?;
        let data: Value = response.json().await?;
        let error = get(&data, "error");
        anyhow::ensure!(!truthy(error), "{}", py_str(error));
        let transfers = first_truthy(get(&data, "result"), &["transfers"]).cloned();
        let count = match &transfers {
            Some(Value::Array(rows)) => rows.len(),
            Some(Value::Object(map)) => map.len(),
            Some(Value::String(text)) => text.chars().count(),
            _ => 0,
        };
        tracing::info!("POL {order_id} via Alchemy: {count} tx(s)");
        Ok(match transfers {
            Some(Value::Array(rows)) => rows,
            _ => Vec::new(),
        })
    };
    // The URL holds the API key and must stay out of the logs.
    result.await.map_err(without_url)
}

#[async_trait]
impl CryptoChain for PolChain {
    type Item = Value;
    type Prep = String;

    fn arz(&self) -> &'static str {
        "POL"
    }
    fn label(&self) -> &'static str {
        "POL"
    }
    fn asset(&self) -> &'static str {
        "POL"
    }
    fn expiry_tag(&self) -> &'static str {
        "pol"
    }
    fn block_label(&self) -> &'static str {
        "crypto_invoice.block_lt"
    }
    fn credit_facts(&self) -> &[Fact] {
        const FACTS: [Fact; 3] = [
            Fact::Amount {
                title: "crypto_invoice.amount_pol",
                unit: "POL",
            },
            Fact::Network(network),
            Fact::Price {
                title: "crypto_invoice.rate_pol",
                setting: "arz_pol",
            },
        ];
        &FACTS
    }
    fn expiry_facts(&self) -> &[Fact] {
        const FACTS: [Fact; 3] = [
            Fact::Amount {
                title: "crypto_invoice.amount_pol",
                unit: "POL",
            },
            Fact::Network(network),
            Fact::Price {
                title: "crypto_invoice.rate_pol",
                setting: "arz_pol",
            },
        ];
        &FACTS
    }
    // Alchemy may omit block metadata; such transfers may only pay an invoice inside its TTL.
    fn allow_untimed(&self) -> bool {
        true
    }
    fn expire_without_wallet(&self) -> bool {
        true
    }
    fn lists_prices(&self) -> bool {
        false
    }

    fn prepare(&self, _ctx: &Ctx, wallet: Option<&Wallet>) -> Option<String> {
        let Some(wallet) = wallet else {
            tracing::debug!("POL wallet not configured — skipping");
            return None;
        };
        let api_key = wallet.api_key.as_deref().unwrap_or("").trim().to_string();
        if api_key.is_empty() {
            tracing::warn!("POL Alchemy API key missing — skipping");
            return None;
        }
        Some(api_key)
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        api_key: &String,
        address: &str,
        _pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<Value>> {
        fetch_pol_transfers(http, api_key, address, "batch").await
    }

    fn tx_time(&self, item: &Value) -> anyhow::Result<Option<i64>> {
        Ok(tx_seconds(&Value::from(transfer_timestamp(item)?)))
    }

    fn accepts(&self, item: &Value, payment_amount: &str, address: &str) -> anyhow::Result<bool> {
        let to = match first_truthy(item, &["to"]) {
            Some(Value::String(text)) => text.to_lowercase(),
            Some(other) => anyhow::bail!("invalid recipient {other}"),
            None => String::new(),
        };
        if to != address.to_lowercase() {
            return Ok(false);
        }
        let amount = match first_truthy(item, &["value"]) {
            None => 0.0,
            Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
            Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
            Some(Value::String(text)) => match parse_py_float(text) {
                Some(value) => value,
                None => return Ok(false),
            },
            Some(_) => return Ok(false),
        };
        if amount <= 0.0 {
            return Ok(false);
        }
        amount_matches(payment_amount, amount)
    }

    fn tx_details(&self, item: &Value, address: &str) -> TxDetails {
        let hash = first_truthy(item, &["hash"]).map_or_else(|| "N/A".to_string(), py_str);
        TxDetails {
            from: first_truthy(item, &["from"]).map_or_else(|| "N/A".to_string(), py_str),
            to: first_truthy(item, &["to"]).map_or_else(|| address.to_string(), py_str),
            timestamp: Value::from(transfer_timestamp(item).unwrap_or(0)),
            block: first_truthy(item, &["blockNum", "blockNumber"]).map_or_else(|| "N/A".to_string(), py_str),
            confirmed: true,
            explorer: (hash != "N/A").then(|| ("admin_logs.crypto_on_polygonscan", hash.clone())),
            hash,
        }
    }

    fn tx_hash(&self, item: &Value) -> Option<String> {
        chain_tx_hash(item)
    }
}
