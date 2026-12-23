use std::collections::HashSet;

use async_trait::async_trait;
use pgb_domain::models::{CryptoPayments, Wallet};
use serde_json::{Value, json};

use super::{CRYPTO_TX_TIME_TOLERANCE_SECONDS, CryptoChain, Fact, TxDetails, amount_matches, tx_seconds};
use crate::Ctx;
use crate::payments::support::{get, py_str, truthy};

// A public, keyless Nano node RPC (https://docs.nano.org/commands/rpc-protocol/).
const NANO_RPC: &str = "https://node.somenano.com/proxy";
// One request each, no paging: an offset page can skip a send when another one is pocketed
// between two requests. A list that fills the request fails the check instead.
const HISTORY_COUNT: usize = 1000;
const RECEIVABLE_COUNT: usize = 1000;
// Send-block times are asked for in chunks of this many hashes.
const BLOCKS_INFO_CHUNK: usize = 100;
// 1 XNO = 10^30 raw; invoices carry 6 decimals, so amounts are compared in micro-XNO (10^24 raw).
const RAW_PER_MICRO_XNO: u128 = 1_000_000_000_000_000_000_000_000;

pub struct NanoChain;

/// One incoming payment, keyed by the hash of the sender's send block. That hash is the same
/// whether the payment is still receivable or already pocketed, so one payment pays one invoice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NanoTransfer {
    pub send_hash: String,
    pub from: String,
    pub amount_raw: String,
    pub timestamp: Option<i64>,
    /// When this node saw the receive block that pocketed the payment (history only). The send
    /// came before it, so a receive older than every open invoice cannot pay one.
    pub received_at: Option<i64>,
    pub height: Option<String>,
}

fn network(_: &CryptoPayments) -> String {
    "Nano".to_string()
}

/// Raw amount (decimal string, up to 39 digits) to XNO with 6 decimals. `rust_decimal` keeps
/// only ~28 significant digits, so the division happens in `u128`.
pub fn raw_to_xno(raw: &str) -> Option<f64> {
    let raw: u128 = raw.trim().parse().ok()?;
    let micros = raw / RAW_PER_MICRO_XNO;
    Some(micros as f64 / 1_000_000.0)
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// Receive blocks from `account_history` with `raw: true`. A state block names the send block
/// it pockets in `link`; a legacy receive or open block names it in `source`.
pub fn parse_history(data: &Value) -> Vec<NanoTransfer> {
    let Value::Array(rows) = get(data, "history") else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let kind = get(row, "type").as_str().unwrap_or("");
            let subtype = get(row, "subtype").as_str().unwrap_or("");
            let send_hash = match (kind, subtype) {
                ("state", "receive" | "open") => text(get(row, "link"))?,
                ("receive" | "open", _) => text(get(row, "source"))?,
                _ => return None,
            };
            if get(row, "confirmed").as_str() == Some("false") || !is_hash(&send_hash) {
                return None;
            }
            Some(NanoTransfer {
                send_hash: send_hash.to_uppercase(),
                from: text(get(row, "account")).unwrap_or_else(|| "N/A".to_string()),
                amount_raw: text(get(row, "amount"))?,
                // The receive block's own time is not the payment time; the send block's time
                // comes from `blocks_info` (apply_send_times).
                timestamp: None,
                received_at: received_time(get(row, "local_timestamp")),
                height: text(get(row, "height")),
            })
        })
        .collect()
}

/// A receive block's time. An explicit 0 is a block from before the node kept times, older than
/// any invoice here (see `history_cut_short`), so it reads as time 0 rather than unknown.
fn received_time(stamp: &Value) -> Option<i64> {
    if text(stamp).as_deref() == Some("0") {
        return Some(0);
    }
    tx_seconds(stamp)
}

/// Sends still waiting to be pocketed, from `receivable` with `source: true`. The node answers
/// an empty string, not an empty object, when there are none.
pub fn parse_receivable(data: &Value) -> Vec<NanoTransfer> {
    let Value::Object(blocks) = get(data, "blocks") else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter(|(hash, _)| is_hash(hash))
        .filter_map(|(hash, entry)| {
            let (amount_raw, from) = match entry {
                Value::Object(_) => (text(get(entry, "amount"))?, text(get(entry, "source"))),
                other => (text(other)?, None),
            };
            Some(NanoTransfer {
                send_hash: hash.to_uppercase(),
                from: from.unwrap_or_else(|| "N/A".to_string()),
                amount_raw,
                timestamp: None,
                received_at: None,
                height: None,
            })
        })
        .collect()
}

/// Send-block times from `blocks_info`, so every payment, pocketed or not, is held to the
/// invoice window by the time it was sent.
pub fn apply_send_times(transfers: &mut [NanoTransfer], data: &Value) {
    for transfer in transfers.iter_mut() {
        let info = get(get(data, "blocks"), &transfer.send_hash);
        if truthy(info) {
            transfer.timestamp = tx_seconds(get(info, "local_timestamp"));
        }
    }
}

async fn rpc(http: &reqwest::Client, body: Value) -> anyhow::Result<Value> {
    let data: Value = http
        .post(NANO_RPC)
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let error = get(&data, "error");
    anyhow::ensure!(!truthy(error), "Nano RPC: {}", py_str(error));
    Ok(data)
}

/// True when the history page may hold more receives that matter: it is full and its oldest
/// block is not older than the oldest open invoice. A block with no known time (`local_timestamp`
/// 0) counts as old: nodes record a time for every block they process, and only blocks from
/// before they kept one, i.e. older than any invoice here, have none. Blocks are newest first.
pub fn history_cut_short(history: &Value, oldest_invoice: Option<i64>) -> bool {
    let Value::Array(rows) = get(history, "history") else {
        return false;
    };
    if rows.len() < HISTORY_COUNT {
        return false;
    }
    let Some(oldest_invoice) = oldest_invoice else {
        return false;
    };
    let Some(last) = rows.last() else {
        return false;
    };
    let stamp = get(last, "local_timestamp");
    // Only an explicit 0 means "no time recorded"; a missing or malformed value proves nothing.
    if text(stamp).as_deref() == Some("0") {
        return false;
    }
    tx_seconds(stamp).is_none_or(|time| time >= oldest_invoice - CRYPTO_TX_TIME_TOLERANCE_SECONDS)
}

/// Send hashes of transfers that could pay an open invoice but still have no send time after
/// `blocks_info`. Strict time matching would skip them and let a paid invoice expire, so any
/// left over makes the check incomplete. A transfer whose receive block is older than the
/// oldest open invoice (with the time tolerance) is left out: its send came earlier still.
pub fn untimed_candidates(
    found: &[NanoTransfer],
    wanted: &HashSet<String>,
    oldest_invoice: Option<i64>,
) -> Vec<String> {
    let Some(oldest_invoice) = oldest_invoice else {
        return Vec::new();
    };
    found
        .iter()
        .filter(|transfer| wanted.contains(&transfer.send_hash) && transfer.timestamp.is_none())
        .filter(|transfer| {
            transfer
                .received_at
                .is_none_or(|time| time >= oldest_invoice - CRYPTO_TX_TIME_TOLERANCE_SECONDS)
        })
        .map(|transfer| transfer.send_hash.clone())
        .collect()
}

async fn fetch_nano_transfers(
    http: &reqwest::Client,
    address: &str,
    pending: &[CryptoPayments],
) -> anyhow::Result<Vec<NanoTransfer>> {
    // Receivable first, then history: a send pocketed between the two reads is then in history,
    // never in neither.
    let receivable = rpc(
        http,
        json!({"action": "receivable", "account": address,
               "count": RECEIVABLE_COUNT.to_string(), "source": "true"}),
    )
    .await?;
    let waiting = parse_receivable(&receivable);
    anyhow::ensure!(
        waiting.len() < RECEIVABLE_COUNT,
        "Nano receivable list has {RECEIVABLE_COUNT}+ entries, check incomplete"
    );

    let history = rpc(
        http,
        json!({"action": "account_history", "account": address,
               "count": HISTORY_COUNT.to_string(), "raw": "true"}),
    )
    .await?;
    let oldest_invoice = pending.iter().map(|payment| payment.createtime).min();
    anyhow::ensure!(
        !history_cut_short(&history, oldest_invoice),
        "Nano history: more than {HISTORY_COUNT} blocks since the oldest open invoice, check incomplete"
    );
    let mut found = parse_history(&history);
    let seen: HashSet<String> = found.iter().map(|transfer| transfer.send_hash.clone()).collect();
    found.extend(
        waiting
            .into_iter()
            .filter(|transfer| !seen.contains(&transfer.send_hash)),
    );

    // Only transfers whose amount pays an open invoice need their send time.
    let wanted: Vec<String> = found
        .iter()
        .filter(|transfer| {
            raw_to_xno(&transfer.amount_raw).is_some_and(|amount| {
                amount > 0.0
                    && pending
                        .iter()
                        .any(|payment| amount_matches(&payment.amount, amount).unwrap_or(false))
            })
        })
        .map(|transfer| transfer.send_hash.clone())
        .collect();
    for chunk in wanted.chunks(BLOCKS_INFO_CHUNK) {
        // include_not_found: a pruned or unknown hash stays untimed instead of failing the call
        let info = rpc(
            http,
            json!({"action": "blocks_info", "hashes": chunk, "include_not_found": "true"}),
        )
        .await?;
        apply_send_times(&mut found, &info);
    }
    let wanted_set: HashSet<String> = wanted.iter().cloned().collect();
    let untimed = untimed_candidates(&found, &wanted_set, oldest_invoice);
    anyhow::ensure!(
        untimed.is_empty(),
        "Nano node gave no send time for {} matching payment(s), check incomplete",
        untimed.len()
    );
    tracing::info!(
        "Nano via {NANO_RPC}: {} transfers, {} timed for open invoices",
        found.len(),
        wanted.len()
    );
    Ok(found)
}

#[async_trait]
impl CryptoChain for NanoChain {
    type Item = NanoTransfer;
    type Prep = ();

    fn arz(&self) -> &'static str {
        "NANO"
    }
    fn label(&self) -> &'static str {
        "NANO"
    }
    fn asset(&self) -> &'static str {
        "XNO"
    }
    fn expiry_tag(&self) -> &'static str {
        "nano"
    }
    fn block_label(&self) -> &'static str {
        "crypto_invoice.block"
    }
    fn credit_facts(&self) -> &[Fact] {
        const FACTS: [Fact; 3] = [
            Fact::Amount {
                title: "crypto_invoice.amount_nano",
                unit: "XNO",
            },
            Fact::Network(network),
            Fact::Price {
                title: "crypto_invoice.rate_nano",
                setting: "arz_nano",
            },
        ];
        &FACTS
    }
    fn expiry_facts(&self) -> &[Fact] {
        self.credit_facts()
    }
    fn expire_without_wallet(&self) -> bool {
        true
    }
    fn lists_prices(&self) -> bool {
        false
    }

    fn prepare(&self, _ctx: &Ctx, wallet: Option<&Wallet>) -> Option<()> {
        if wallet.is_none() {
            tracing::debug!("NANO wallet not configured — skipping");
            return None;
        }
        Some(())
    }

    async fn fetch(
        &self,
        http: &reqwest::Client,
        _prep: &(),
        address: &str,
        pending: &[CryptoPayments],
    ) -> anyhow::Result<Vec<NanoTransfer>> {
        fetch_nano_transfers(http, address.trim(), pending).await
    }

    fn tx_time(&self, item: &NanoTransfer) -> anyhow::Result<Option<i64>> {
        Ok(item.timestamp)
    }

    fn accepts(&self, item: &NanoTransfer, payment_amount: &str, _address: &str) -> anyhow::Result<bool> {
        // Every transfer was read from the wallet's own account, so only the amount is left to check.
        match raw_to_xno(&item.amount_raw) {
            Some(amount) if amount > 0.0 => amount_matches(payment_amount, amount),
            _ => Ok(false),
        }
    }

    fn tx_details(&self, item: &NanoTransfer, address: &str) -> TxDetails {
        TxDetails {
            hash: item.send_hash.clone(),
            from: item.from.clone(),
            to: address.to_string(),
            timestamp: item.timestamp.map_or(Value::from(0), Value::from),
            block: item.height.clone().unwrap_or_else(|| "N/A".to_string()),
            confirmed: true,
            explorer: Some(("admin_logs.crypto_on_nanexplorer", item.send_hash.clone())),
        }
    }

    fn tx_hash(&self, item: &NanoTransfer) -> Option<String> {
        Some(item.send_hash.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEND: &str = "000004B570F61776C7F35DCCD67F2C6FB72316BC6786876E8139B5DEE2905B12";

    fn transfer(raw: &str) -> NanoTransfer {
        NanoTransfer {
            send_hash: SEND.to_string(),
            from: "nano_3t6k35gi95xu6tergt6p69ck76ogmitsa8mnijtpxm9fkcm736xtoncuohr3".to_string(),
            amount_raw: raw.to_string(),
            timestamp: Some(1_700_000_000),
            received_at: None,
            height: Some("12".to_string()),
        }
    }

    #[test]
    fn raw_converts_to_six_decimal_xno() {
        assert_eq!(raw_to_xno("1000000000000000000000000000000"), Some(1.0));
        assert_eq!(raw_to_xno("1234567000000000000000000000000"), Some(1.234567));
        // Dust below a micro-XNO is dropped, never rounded up.
        assert_eq!(raw_to_xno("1234567999999999999999999999999"), Some(1.234567));
        // 39 digits: the whole 133,248,297 XNO supply fits in u128.
        assert_eq!(
            raw_to_xno("133248297000000000000000000000000000000"),
            Some(133_248_297.0)
        );
        assert_eq!(raw_to_xno("not a number"), None);
        assert_eq!(raw_to_xno("-1"), None);
    }

    #[test]
    fn accepts_only_the_invoice_amount() {
        let chain = NanoChain;
        let paid = transfer("2500001000000000000000000000000");
        assert!(chain.accepts(&paid, "2.500001", "nano_x").unwrap());
        assert!(!chain.accepts(&paid, "2.500003", "nano_x").unwrap());
        assert!(!chain.accepts(&transfer("0"), "0.000000", "nano_x").unwrap());
        assert!(!chain.accepts(&transfer("junk"), "2.500001", "nano_x").unwrap());
    }

    #[test]
    fn history_keeps_receives_keyed_by_the_send_block() {
        let data = json!({"history": [
            {"type": "state", "subtype": "receive", "link": SEND.to_lowercase(),
             "account": "nano_sender", "amount": "1000000000000000000000000000000",
             "local_timestamp": "1700000000", "height": "7", "confirmed": "true"},
            {"type": "state", "subtype": "send", "link": SEND, "amount": "5",
             "local_timestamp": "1700000001", "confirmed": "true"},
            {"type": "state", "subtype": "receive", "link": SEND, "amount": "5", "confirmed": "false"},
            {"type": "receive", "source": "AB".repeat(32), "account": "nano_old", "amount": "9"}
        ]});
        let found = parse_history(&data);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].send_hash, SEND);
        assert_eq!(found[0].from, "nano_sender");
        // The receive block's time is not the payment time; it comes from blocks_info.
        assert_eq!(found[0].timestamp, None);
        assert_eq!(found[0].received_at, Some(1_700_000_000));
        assert_eq!(found[0].height.as_deref(), Some("7"));
        assert_eq!(found[1].send_hash, "AB".repeat(32));
        assert_eq!(found[1].timestamp, None);
        assert!(parse_history(&json!({"history": ""})).is_empty());
    }

    #[test]
    fn receivable_takes_its_time_from_blocks_info() {
        let data = json!({"blocks": {
            SEND: {"amount": "3000000000000000000000000000000", "source": "nano_sender"},
            "not-a-hash": {"amount": "1", "source": "nano_x"}
        }});
        let mut found = parse_receivable(&data);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].from, "nano_sender");
        assert_eq!(found[0].timestamp, None);
        apply_send_times(
            &mut found,
            &json!({"blocks": {SEND: {"local_timestamp": "1700000500"}}}),
        );
        assert_eq!(found[0].timestamp, Some(1_700_000_500));
        assert!(parse_receivable(&json!({"blocks": ""})).is_empty());
        // Without `source`, the node maps each hash straight to its amount.
        let bare = parse_receivable(&json!({"blocks": {SEND: "42"}}));
        assert_eq!(bare[0].amount_raw, "42");
    }

    #[test]
    fn a_full_history_page_still_inside_the_window_is_incomplete() {
        let page = |time: &str| {
            let rows: Vec<Value> = (0..HISTORY_COUNT)
                .map(|_| json!({"type": "state", "subtype": "send", "local_timestamp": time}))
                .collect();
            json!({ "history": rows })
        };
        let invoice = Some(1_700_000_000);
        // Oldest block on the page is newer than the invoice: older receives may be missing.
        assert!(history_cut_short(&page("1700000100"), invoice));
        // The page already reaches back past the invoice (with the time tolerance).
        assert!(!history_cut_short(&page("1699990000"), invoice));
        // A block with no recorded time (explicit 0) is old.
        assert!(!history_cut_short(&page("0"), invoice));
        // A missing or malformed time proves nothing: incomplete.
        assert!(history_cut_short(&page("soon"), invoice));
        let rows: Vec<Value> = (0..HISTORY_COUNT)
            .map(|_| json!({"type": "state", "subtype": "send"}))
            .collect();
        assert!(history_cut_short(&json!({ "history": rows }), invoice));
        // No open invoice, or a short page: nothing is missing.
        assert!(!history_cut_short(&page("1700000100"), None));
        let short = json!({"history": [{"type": "state", "local_timestamp": "1700000100"}]});
        assert!(!history_cut_short(&short, invoice));
    }

    #[test]
    fn a_matching_payment_with_no_send_time_makes_the_check_incomplete() {
        let invoice = Some(1_700_000_000);
        let wanted: HashSet<String> = [SEND.to_string()].into();
        let mut untimed = transfer("1");
        untimed.timestamp = None;
        // blocks_info gave no time and the payment is still receivable (no receive block yet).
        assert_eq!(
            untimed_candidates(&[untimed.clone()], &wanted, invoice),
            vec![SEND.to_string()]
        );
        // Pocketed after the invoice was opened: it may have paid it.
        untimed.received_at = Some(1_700_000_050);
        assert_eq!(untimed_candidates(&[untimed.clone()], &wanted, invoice).len(), 1);
        // Pocketed before the oldest open invoice: its send is older still, it cannot pay one.
        untimed.received_at = Some(1_699_990_000);
        assert!(untimed_candidates(&[untimed.clone()], &wanted, invoice).is_empty());
        assert_eq!(received_time(&json!("0")), Some(0));
        assert_eq!(received_time(&json!("1699990000")), Some(1_699_990_000));
        assert_eq!(received_time(&json!("soon")), None);
        // A timed transfer, a transfer whose amount pays nothing, or no open invoice: nothing missing.
        assert!(untimed_candidates(&[transfer("1")], &wanted, invoice).is_empty());
        untimed.received_at = None;
        assert!(untimed_candidates(&[untimed.clone()], &HashSet::new(), invoice).is_empty());
        assert!(untimed_candidates(&[untimed], &wanted, None).is_empty());
    }

    #[test]
    fn untimed_transfers_never_pay_an_invoice() {
        assert!(!NanoChain.allow_untimed());
    }

    #[test]
    fn details_link_the_send_block_on_nanexplorer() {
        let details = NanoChain.tx_details(&transfer("1"), "nano_wallet");
        assert_eq!(details.hash, SEND);
        assert_eq!(details.to, "nano_wallet");
        assert_eq!(
            details.explorer,
            Some(("admin_logs.crypto_on_nanexplorer", SEND.to_string()))
        );
        assert_eq!(NanoChain.tx_hash(&transfer("1")).as_deref(), Some(SEND));
    }
}
