use std::collections::HashSet;

use async_trait::async_trait;
use pgb_domain::models::{CryptoPayments, Wallet};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use super::trx::{TronApi, dedupe_key, extract_amount, recipient_matches};
use super::{
    CryptoChain, Fact, TxDetails, USD_PRICE, amount_matches, chain_tx_hash, chain_tx_id, check_chain, client,
    decimal_to_f64, load_settings, py_decimal, run_chain, tx_seconds, utc_text, without_url,
};
use crate::Ctx;
use crate::payments::support::{first_truthy, get, py_int, py_str, truthy};

pub const NETWORK_TRC20: &str = "USDT-TRC20";
pub const NETWORK_TON: &str = "USDT-TON";
pub const NETWORK_BEP20: &str = "USDT-BEP20";
const TRC20_CONTRACT: &str = "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t";
const TON_JETTON_MASTER: &str = "EQCxE6mUtQJKFnGfaROTKOt1lZbDiiX1kCixRv7Nw2Id_sDs";
const BEP20_CONTRACT: &str = "0x55d398326f99059fF775485246999027B3197955";
const USDT_DECIMALS: u32 = 6;
const BEP20_DECIMALS: i64 = 18;
const NODEREAL_BSC_RPC: &str = "https://bsc-mainnet.nodereal.io/v1/";

fn network_label(payment: &CryptoPayments) -> String {
    payment.arz.as_deref().unwrap_or_default().to_uppercase()
}

const TRC20_FACTS: [Fact; 2] = [
    Fact::Amount {
        title: "crypto_invoice.amount_usdt",
        unit: "USDT",
    },
    USD_PRICE,
];

const NETWORK_FACTS: [Fact; 3] = [
    Fact::Amount {
        title: "crypto_invoice.amount_usdt",
        unit: "USDT",
    },
    Fact::Network(network_label),
    USD_PRICE,
];

fn usdt_time_text(timestamp: f64) -> Option<String> {
    // TRC20 uses milliseconds; TON and BEP20 use seconds.
    if timestamp > 10_000_000_000.0 {
        utc_text(timestamp / 1000.0)
    } else {
        utc_text(timestamp)
    }
}

macro_rules! usdt_chain_basics {
    ($arz:expr, $tag:expr, $block:expr, $facts:expr, $network:expr) => {
        fn arz(&self) -> &'static str {
            $arz
        }
        fn label(&self) -> &'static str {
            $arz
        }
        fn asset(&self) -> &'static str {
            "USDT"
        }
        fn expiry_tag(&self) -> &'static str {
            $tag
        }
        fn block_label(&self) -> &'static str {
            $block
        }
        fn credit_facts(&self) -> &[Fact] {
            $facts
        }
        fn expiry_facts(&self) -> &[Fact] {
            $facts
        }
        fn expire_without_wallet(&self) -> bool {
            $network
        }
        fn lists_prices(&self) -> bool {
            !$network
        }
        fn tx_time_text(&self, timestamp: f64) -> Option<String> {
            usdt_time_text(timestamp)
        }
    };
}

fn as_lower(value: &Value) -> anyhow::Result<String> {
    match value {
        Value::String(text) => Ok(text.to_lowercase()),
        other => anyhow::bail!("expected a string, got {other}"),
    }
}

pub struct Trc20Chain {
    pub mainnet: bool,
}

pub struct Trc20Api {
    api: TronApi,
    contract: Option<&'static str>,
}

async fn json_rows(request: reqwest::RequestBuilder, keys: &[&str]) -> anyhow::Result<Option<Vec<Value>>> {
    let response = request.send().await?;
    if response.status().as_u16() != 200 {
        return Ok(None);
    }
    let data: Value = response.json().await?;
    anyhow::ensure!(data.is_object(), "unexpected TronScan response");
    match first_truthy(&data, keys) {
        Some(Value::Array(rows)) => Ok(Some(rows.clone())),
        Some(_) => anyhow::bail!("unexpected TronScan rows"),
        None => Ok(Some(Vec::new())),
    }
}

async fn token_rows(
    request: reqwest::RequestBuilder,
    address_lower: &str,
) -> anyhow::Result<Option<Vec<Value>>> {
    let Some(rows) = json_rows(request, &["data"]).await? else {
        return Ok(None);
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for tx in rows {
        let Some(hash) = first_truthy(&tx, &["hash", "transactionHash"]) else {
            continue;
        };
        let key = dedupe_key(hash);
        if seen.contains(&key) || !truthy(get(&tx, "tokenInfo")) {
            continue;
        }
        if let Some(to) = first_truthy(&tx, &["to", "toAddress", "ownerAddress"])
            && as_lower(to)? == address_lower
        {
            seen.insert(key);
            found.push(tx);
        }
    }
    Ok(Some(found))
}

async fn fetch_trc20_transfers(
    http: &reqwest::Client,
    api: &Trc20Api,
    address: &str,
    start_time: i64,
    order_id: &str,
) -> anyhow::Result<Vec<Value>> {
    let mut answered = false;
    let start = start_time.to_string();
    let address_lower = address.to_lowercase();

    let first = api.api.get(http, "/api/new/transfer").query(&[
        ("limit", "50"),
        ("address", address),
        ("start_timestamp", &start),
        ("toAddress", address),
    ]);
    match token_rows(first, &address_lower).await {
        Ok(Some(found)) if !found.is_empty() => return Ok(found),
        Ok(rows) => answered |= rows.is_some(),
        Err(err) => tracing::error!("Failed /api/new/transfer for payment {order_id}: {err}"),
    }

    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut params = vec![
        ("limit", "50".to_string()),
        ("start", "0".to_string()),
        ("start_timestamp", start.clone()),
        ("relatedAddress", address.to_string()),
    ];
    if let Some(contract) = api.contract {
        params.push(("contract_address", contract.to_string()));
    }
    let second = api.api.get(http, "/api/token_trc20/transfers").query(&params);
    let result = async {
        let Some(rows) = json_rows(second, &["token_transfers", "data"]).await? else {
            return anyhow::Ok(false);
        };
        for tx in rows {
            let Some(hash) = first_truthy(&tx, &["transaction_id", "hash", "transactionHash"]) else {
                continue;
            };
            let key = dedupe_key(hash);
            if seen.contains(&key) {
                continue;
            }
            if let Some(to) = first_truthy(&tx, &["to_address", "to", "toAddress", "to_address_base58"])
                && as_lower(to)? == address_lower
            {
                seen.insert(key);
                found.push(tx);
            }
        }
        Ok(true)
    };
    match result.await {
        Ok(ok) => answered |= ok,
        Err(err) => {
            tracing::error!("Failed /api/token_trc20/transfers for payment {order_id}: {err}")
        }
    }
    if !found.is_empty() {
        return Ok(found);
    }

    let third = api.api.get(http, "/api/transaction").query(&[
        ("limit", "50"),
        ("address", address),
        ("start_timestamp", &start),
    ]);
    match token_rows(third, &address_lower).await {
        Ok(Some(rows)) => {
            answered = true;
            found = rows;
        }
        Ok(None) => {}
        Err(err) => tracing::error!("Failed /api/transaction for payment {order_id}: {err}"),
    }
    anyhow::ensure!(answered, "TronScan did not answer");
    Ok(found)
}

fn trc20_tx_time(tx: &Value) -> Option<i64> {
    let raw = first_truthy(tx, &["timestamp", "block_timestamp", "block_ts"]).unwrap_or(&Value::Null);
    tx_seconds(raw)
}

fn trc20_recipient(tx: &Value) -> Option<&Value> {
    first_truthy(tx, &["to", "toAddress", "to_address", "ownerAddress"])
}

fn validate_trc20_tx(tx: &Value, payment_amount: &str, address: &str, mainnet: bool) -> anyhow::Result<bool> {
    let token_info = get(tx, "tokenInfo");
    if !truthy(token_info) {
        return Ok(false);
    }
    if get(tx, "revert") == &Value::Bool(true) {
        return Ok(false);
    }
    for key in ["contractRet", "finalResult"] {
        let status = get(tx, key);
        if !status.is_null() && status.as_str() != Some("SUCCESS") {
            return Ok(false);
        }
    }
    if mainnet {
        let token_address = first_truthy(token_info, &["address", "contract_address"])
            .or_else(|| first_truthy(tx, &["contract_address"]))
            .or_else(|| first_truthy(token_info, &["tokenId"]));
        match token_address {
            Some(value) if py_str(value).to_uppercase() == TRC20_CONTRACT.to_uppercase() => {}
            _ => return Ok(false),
        }
    }
    let Some(amount) = extract_amount(tx, USDT_DECIMALS as i32)? else {
        return Ok(false);
    };
    if !recipient_matches(trc20_recipient(tx), address)? {
        return Ok(false);
    }
    amount_matches(payment_amount, amount)
}

#[async_trait]
impl CryptoChain for Trc20Chain {
    type Item = Value;
    type Prep = Trc20Api;

    usdt_chain_basics!(NETWORK_TRC20, "usdt", "crypto_invoice.block", &TRC20_FACTS, false);

    fn prepare(&self, ctx: &Ctx, wallet: Option<&Wallet>) -> Option<Trc20Api> {
        let Some(wallet) = wallet else {
            tracing::debug!("USDT-TRC20 wallet not configured — skipping");
            return None;
        };
        let contract = ctx
            .app
            .config
            .trx_testnet_mode
            .is_none()
            .then_some(TRC20_CONTRACT);
        Some(Trc20Api {
            api: TronApi::for_wallet(ctx, wallet),
            contract,
        })
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        api: &Trc20Api,
        address: &str,
        pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<Value>> {
        let earliest_ms = pending.iter().map(|p| p.createtime).min().unwrap_or(0) * 1000;
        tracing::info!(
            "Fetching USDT-TRC20 txs for {} pending payments from start_ms={earliest_ms}",
            pending.len()
        );
        fetch_trc20_transfers(http, api, address, earliest_ms, "batch").await
    }

    fn tx_time(&self, item: &Value) -> anyhow::Result<Option<i64>> {
        Ok(trc20_tx_time(item))
    }

    fn accepts(&self, item: &Value, payment_amount: &str, address: &str) -> anyhow::Result<bool> {
        validate_trc20_tx(item, payment_amount, address, self.mainnet)
    }

    fn tx_details(&self, tx: &Value, address: &str) -> TxDetails {
        let hash = chain_tx_id(tx).unwrap_or_else(|| "N/A".to_string());
        TxDetails {
            explorer: Some(("admin_logs.crypto_on_tronscan", hash.clone())),
            hash,
            from: first_truthy(tx, &["from", "fromAddress", "from_address", "ownerAddress"])
                .map_or_else(|| "N/A".to_string(), py_str),
            to: trc20_recipient(tx).map_or_else(|| address.to_string(), py_str),
            timestamp: Value::from(trc20_tx_time(tx).unwrap_or(0) * 1000),
            block: first_truthy(tx, &["block", "blockNumber"]).map_or_else(|| "N/A".to_string(), py_str),
            confirmed: tx.get("confirmed").is_some_and(truthy),
        }
    }

    fn tx_hash(&self, item: &Value) -> Option<String> {
        chain_tx_hash(item)
    }
}

pub struct JettonChain {
    testnet: bool,
}

pub struct JettonTransfer {
    event_time: Value,
    amount_units: Value,
    details: TxDetails,
    details_json: Value,
}

async fn fetch_ton_usdt_events(
    http: &reqwest::Client,
    testnet: bool,
    bearer: Option<&str>,
    address: &str,
    start_time: i64,
    order_id: &str,
) -> anyhow::Result<Vec<Value>> {
    let base = if testnet {
        "https://testnet.tonapi.io"
    } else {
        "https://tonapi.io"
    };
    let url = format!("{base}/v2/accounts/{address}/jettons/{TON_JETTON_MASTER}/history");
    let mut params = vec![("limit", "100".to_string())];
    if start_time != 0 {
        params.push(("start_date", start_time.to_string()));
    }
    let mut request = http.get(&url).query(&params);
    if let Some(key) = bearer {
        request = request.header("Authorization", format!("Bearer {key}"));
    }
    let result = async {
        let response = request.send().await?;
        let status = response.status().as_u16();
        anyhow::ensure!(status == 200, "TonAPI answered {status}");
        let data: Value = response.json().await?;
        anyhow::ensure!(data.is_object(), "unexpected TonAPI response");
        anyhow::Ok(match first_truthy(&data, &["events", "operations"]) {
            Some(Value::Array(rows)) => rows.clone(),
            Some(_) => anyhow::bail!("unexpected TonAPI events"),
            None => Vec::new(),
        })
    };
    result
        .await
        .map_err(|err| err.context(format!("TonAPI USDT history for {order_id}")))
}

fn iter_ton_incoming(event: &Value, account_raw: &Value) -> Vec<(Value, Value)> {
    let mut out = Vec::new();
    if !event.is_object() {
        return out;
    }
    let actions = match get(event, "actions") {
        Value::Array(items) => items.clone(),
        _ => Vec::new(),
    };
    let target = if truthy(account_raw) {
        account_raw.clone()
    } else {
        get(get(event, "account"), "address").clone()
    };
    for action in &actions {
        if get(action, "type").as_str() != Some("JettonTransfer") {
            continue;
        }
        let status = get(action, "status");
        let status = if truthy(status) {
            py_str(status)
        } else {
            String::new()
        };
        if status.to_lowercase() == "failed" {
            continue;
        }
        let transfer = get(action, "JettonTransfer");
        let recipient = get(transfer, "recipient");
        let recipient_addr = match recipient {
            Value::Object(map) => map.get("address").cloned().unwrap_or(Value::Null),
            other => other.clone(),
        };
        if truthy(&target) && truthy(&recipient_addr) && recipient_addr != target {
            continue;
        }
        let amount = get(transfer, "amount");
        if !truthy(amount) {
            continue;
        }
        let mut tx_hash = first_truthy(event, &["event_id"])
            .cloned()
            .unwrap_or(Value::from("N/A"));
        if let Value::Array(base) = get(action, "base_transactions")
            && let Some(last) = base.last()
        {
            tx_hash = last.clone();
        }
        let from = match get(transfer, "sender") {
            Value::Object(map) => map.get("address").cloned().unwrap_or(Value::Null),
            _ => Value::from("N/A"),
        };
        let to = if truthy(&recipient_addr) {
            recipient_addr.clone()
        } else if truthy(&target) {
            target.clone()
        } else {
            Value::from("N/A")
        };
        let mut details = Map::new();
        details.insert("hash".into(), tx_hash);
        details.insert("from".into(), from);
        details.insert("to".into(), to);
        details.insert(
            "timestamp".into(),
            first_truthy(event, &["timestamp"])
                .cloned()
                .unwrap_or(Value::from(0)),
        );
        details.insert(
            "block".into(),
            first_truthy(event, &["lt"])
                .cloned()
                .unwrap_or(Value::from("N/A")),
        );
        details.insert(
            "confirmed".into(),
            Value::Bool(!event.get("in_progress").is_some_and(truthy)),
        );
        out.push((amount.clone(), Value::Object(details)));
    }
    out
}

fn jetton_details(details: &Value) -> TxDetails {
    let hash = get(details, "hash");
    let explorer = (hash.as_str() != Some("N/A")).then(|| ("admin_logs.crypto_on_tonviewer", py_str(hash)));
    TxDetails {
        hash: py_str(hash),
        from: py_str(get(details, "from")),
        to: py_str(get(details, "to")),
        timestamp: get(details, "timestamp").clone(),
        block: py_str(get(details, "block")),
        confirmed: truthy(get(details, "confirmed")),
        explorer,
    }
}

#[async_trait]
impl CryptoChain for JettonChain {
    type Item = JettonTransfer;
    type Prep = Option<String>;

    usdt_chain_basics!(
        NETWORK_TON,
        "usdt_ton",
        "crypto_invoice.block_lt",
        &NETWORK_FACTS,
        true
    );

    // TonAPI events may lack a timestamp; such transfers may only pay an invoice inside its TTL.
    fn allow_untimed(&self) -> bool {
        true
    }

    fn prepare(&self, _ctx: &Ctx, wallet: Option<&Wallet>) -> Option<Option<String>> {
        let Some(wallet) = wallet else {
            tracing::debug!("USDT-TON wallet not configured — skipping");
            return None;
        };
        Some(
            wallet
                .api_key
                .as_deref()
                .map(|key| key.trim().to_string())
                .filter(|key| !key.is_empty()),
        )
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        bearer: &Option<String>,
        address: &str,
        pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<JettonTransfer>> {
        let earliest = pending.iter().map(|p| p.createtime).min().unwrap_or(0);
        let events =
            fetch_ton_usdt_events(http, self.testnet, bearer.as_deref(), address, earliest, "None").await?;
        let account_raw = match events.first() {
            Some(first) => {
                anyhow::ensure!(first.is_object(), "unexpected TonAPI event");
                get(get(first, "account"), "address").clone()
            }
            None => Value::Null,
        };
        let mut out = Vec::new();
        for event in &events {
            for (amount_units, details_json) in iter_ton_incoming(event, &account_raw) {
                out.push(JettonTransfer {
                    event_time: first_truthy(event, &["timestamp", "utime"])
                        .cloned()
                        .unwrap_or(Value::Null),
                    amount_units,
                    details: jetton_details(&details_json),
                    details_json,
                });
            }
        }
        Ok(out)
    }

    fn tx_hash(&self, item: &JettonTransfer) -> Option<String> {
        chain_tx_hash(&item.details_json)
    }

    fn tx_time(&self, item: &JettonTransfer) -> anyhow::Result<Option<i64>> {
        Ok(tx_seconds(&item.event_time))
    }

    fn accepts(&self, item: &JettonTransfer, payment_amount: &str, _address: &str) -> anyhow::Result<bool> {
        let units = py_decimal(&py_str(&item.amount_units))?;
        let amount = decimal_to_f64(units / Decimal::from(10u64.pow(USDT_DECIMALS)))?;
        amount_matches(payment_amount, amount)
    }

    fn tx_details(&self, item: &JettonTransfer, _address: &str) -> TxDetails {
        TxDetails {
            hash: item.details.hash.clone(),
            from: item.details.from.clone(),
            to: item.details.to.clone(),
            timestamp: item.details.timestamp.clone(),
            block: item.details.block.clone(),
            confirmed: item.details.confirmed,
            explorer: item.details.explorer.clone(),
        }
    }
}

pub struct Bep20Chain;

fn parse_hex_or_int(value: &Value) -> anyhow::Result<i64> {
    match value {
        Value::Null => Ok(0),
        Value::Number(_) | Value::Bool(_) => {
            py_int(value).ok_or_else(|| anyhow::anyhow!("invalid integer {value}"))
        }
        other => {
            let text = py_str(other);
            let text = text.trim();
            if text.is_empty() {
                return Ok(0);
            }
            match text.strip_prefix("0x") {
                Some(hex) => Ok(i64::from_str_radix(hex, 16)?),
                None => crate::payments::support::parse_py_int(text)
                    .ok_or_else(|| anyhow::anyhow!("invalid integer {text:?}")),
            }
        }
    }
}

fn parse_hex_or_int_wide(value: &Value) -> anyhow::Result<i128> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return Ok(0);
            }
            match text.strip_prefix("0x") {
                Some(hex) => Ok(i128::from_str_radix(hex, 16)?),
                None => Ok(text.replace('_', "").parse()?),
            }
        }
        Value::Number(number) => match number.as_i64() {
            Some(int) => Ok(i128::from(int)),
            None => Ok(number
                .as_u64()
                .map(i128::from)
                .ok_or_else(|| anyhow::anyhow!("invalid integer {number}"))?),
        },
        other => Ok(i128::from(parse_hex_or_int(other)?)),
    }
}

async fn fetch_bep20_transfers(
    http: &reqwest::Client,
    address: &str,
    api_key: &str,
    start_time: i64,
    order_id: &str,
) -> anyhow::Result<Vec<Value>> {
    if api_key.is_empty() {
        tracing::warn!("USDT-BEP20 skipped for {order_id}: MegaNode API key required");
        return Ok(Vec::new());
    }
    let url = format!("{NODEREAL_BSC_RPC}{}", api_key.trim());
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "nr_getAssetTransfers",
        "params": [{
            "category": ["20"],
            "contractAddresses": [BEP20_CONTRACT],
            "toAddress": address,
            "order": "desc",
            "excludeZeroValue": true,
            "maxCount": "0x64",
        }],
    });
    let result = async {
        let response = http.post(&url).json(&body).send().await?.error_for_status()?;
        let data: Value = response.json().await?;
        let error = get(&data, "error");
        anyhow::ensure!(!truthy(error), "{}", py_str(error));
        let result = get(&data, "result");
        let transfers = match result {
            Value::Object(map) => map.get("transfers").cloned().unwrap_or(Value::Null),
            other => other.clone(),
        };
        let transfers = match transfers {
            Value::Array(rows) => rows,
            _ => Vec::new(),
        };
        let mut out = Vec::new();
        for item in transfers {
            anyhow::ensure!(item.is_object(), "unexpected MegaNode transfer");
            let ts = parse_hex_or_int(
                first_truthy(&item, &["blockTimeStamp", "timestamp"]).unwrap_or(&Value::from(0)),
            )?;
            if ts != 0 && ts < start_time {
                continue;
            }
            let value_raw =
                parse_hex_or_int_wide(first_truthy(&item, &["value"]).unwrap_or(&Value::from(0)))?;
            let mut decimals =
                parse_hex_or_int(first_truthy(&item, &["decimal"]).unwrap_or(&Value::from(BEP20_DECIMALS)))?;
            if decimals <= 0 {
                decimals = BEP20_DECIMALS;
            }
            let block = first_truthy(&item, &["blockNum", "blockNumber"])
                .cloned()
                .unwrap_or(Value::from(0));
            let block_number = parse_hex_or_int_wide(&block)?;
            let mut row = Map::new();
            row.insert(
                "hash".into(),
                first_truthy(&item, &["hash"])
                    .cloned()
                    .unwrap_or(Value::from("N/A")),
            );
            row.insert(
                "from".into(),
                first_truthy(&item, &["from"])
                    .cloned()
                    .unwrap_or(Value::from("N/A")),
            );
            row.insert(
                "to".into(),
                first_truthy(&item, &["to"])
                    .cloned()
                    .unwrap_or(Value::from(address)),
            );
            row.insert(
                "contractAddress".into(),
                first_truthy(&item, &["contractAddress"])
                    .cloned()
                    .unwrap_or(Value::from(BEP20_CONTRACT)),
            );
            row.insert("value".into(), Value::from(value_raw.to_string()));
            row.insert("tokenDecimal".into(), Value::from(decimals.to_string()));
            row.insert("timeStamp".into(), Value::from(ts.to_string()));
            row.insert("blockNumber".into(), Value::from(block_number.to_string()));
            out.push(Value::Object(row));
        }
        tracing::info!("USDT-BEP20 {order_id} via MegaNode: {} tx(s)", out.len());
        anyhow::Ok(out)
    };
    // The URL holds the API key and must stay out of the logs.
    result.await.map_err(without_url)
}

fn validate_bep20_tx(tx: &Value, payment_amount: &str, address: &str) -> anyhow::Result<bool> {
    let to = first_truthy(tx, &["to"])
        .map(as_lower)
        .transpose()?
        .unwrap_or_default();
    if to != address.to_lowercase() {
        return Ok(false);
    }
    let contract = first_truthy(tx, &["contractAddress"])
        .map(as_lower)
        .transpose()?
        .unwrap_or_default();
    if contract != BEP20_CONTRACT.to_lowercase() {
        return Ok(false);
    }
    let amount = (|| -> anyhow::Result<f64> {
        let decimals = match first_truthy(tx, &["tokenDecimal"]) {
            Some(value) => py_int(value).ok_or_else(|| anyhow::anyhow!("invalid decimals"))?,
            None => BEP20_DECIMALS,
        };
        let raw = first_truthy(tx, &["value"]).map_or_else(|| "0".to_string(), py_str);
        let value = py_decimal(&raw)?;
        let scale = u32::try_from(decimals)?;
        anyhow::ensure!(scale <= 28, "decimals out of range");
        let divisor = Decimal::from_i128_with_scale(10i128.pow(scale), 0);
        decimal_to_f64(
            value
                .checked_div(divisor)
                .ok_or_else(|| anyhow::anyhow!("overflow"))?,
        )
    })();
    let Ok(amount) = amount else {
        return Ok(false);
    };
    amount_matches(payment_amount, amount)
}

#[async_trait]
impl CryptoChain for Bep20Chain {
    type Item = Value;
    type Prep = String;

    usdt_chain_basics!(
        NETWORK_BEP20,
        "usdt_bep20",
        "crypto_invoice.block_lt",
        &NETWORK_FACTS,
        true
    );

    // MegaNode may omit the block time; such transfers may only pay an invoice inside its TTL.
    fn allow_untimed(&self) -> bool {
        true
    }

    fn prepare(&self, _ctx: &Ctx, wallet: Option<&Wallet>) -> Option<String> {
        let Some(wallet) = wallet else {
            tracing::debug!("USDT-BEP20 wallet not configured — skipping");
            return None;
        };
        let key = wallet.api_key.as_deref().unwrap_or("").trim().to_string();
        if key.is_empty() {
            tracing::warn!("USDT-BEP20 MegaNode API key missing — skipping");
            return None;
        }
        Some(key)
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        api_key: &String,
        address: &str,
        pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<Value>> {
        let earliest = pending.iter().map(|p| p.createtime).min().unwrap_or(0);
        fetch_bep20_transfers(http, address, api_key, earliest, "batch").await
    }

    fn tx_time(&self, item: &Value) -> anyhow::Result<Option<i64>> {
        Ok(tx_seconds(get(item, "timeStamp")))
    }

    fn accepts(&self, item: &Value, payment_amount: &str, address: &str) -> anyhow::Result<bool> {
        validate_bep20_tx(item, payment_amount, address)
    }

    fn tx_details(&self, tx: &Value, address: &str) -> TxDetails {
        let hash = first_truthy(tx, &["hash"]).map_or_else(|| "N/A".to_string(), py_str);
        let timestamp = first_truthy(tx, &["timeStamp"]).and_then(py_int).unwrap_or(0);
        TxDetails {
            from: first_truthy(tx, &["from"]).map_or_else(|| "N/A".to_string(), py_str),
            to: first_truthy(tx, &["to"]).map_or_else(|| address.to_string(), py_str),
            timestamp: Value::from(timestamp),
            block: first_truthy(tx, &["blockNumber"]).map_or_else(|| "N/A".to_string(), py_str),
            confirmed: true,
            explorer: (hash != "N/A").then(|| ("admin_logs.crypto_on_bscscan", hash.clone())),
            hash,
        }
    }

    fn tx_hash(&self, item: &Value) -> Option<String> {
        chain_tx_hash(item)
    }
}

pub async fn check_trc20(ctx: &Ctx) -> anyhow::Result<()> {
    let mainnet = ctx
        .app
        .config
        .trx_testnet_mode
        .as_deref()
        .is_none_or(str::is_empty);
    check_chain(ctx, &Trc20Chain { mainnet }).await
}

pub async fn check_networks(ctx: &Ctx) -> anyhow::Result<()> {
    let settings = load_settings(ctx).await?;
    let http = client();
    let testnet = ctx.app.config.ton_testnet_mode.as_deref() == Some("testnet");
    if let Err(err) = run_chain(ctx, &JettonChain { testnet }, &http, &settings).await {
        tracing::error!("USDT networks checker _check_ton failed: {err:#}");
    }
    if let Err(err) = run_chain(ctx, &Bep20Chain, &http, &settings).await {
        tracing::error!("USDT networks checker _check_bep20 failed: {err:#}");
    }
    Ok(())
}
