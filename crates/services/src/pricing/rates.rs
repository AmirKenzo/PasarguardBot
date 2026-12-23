use std::sync::OnceLock;
use std::time::{Duration, Instant};

use pgb_domain::repo::settings as settings_repo;
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONNECTION, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::{Value, json};

use crate::Ctx;

const NOBITEX_STATS_URL: &str = "https://apiv2.nobitex.ir/market/stats";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

const MARKETS: [(&str, &str); 3] = [("usdt", "arz_usd"), ("trx", "arz_trx"), ("gram", "arz_ton")];

fn http_client() -> Option<reqwest::Client> {
    static HTTP: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    HTTP.get_or_init(|| {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip, deflate"));
        headers.insert(CONNECTION, HeaderValue::from_static("keep-alive"));
        headers.insert(USER_AGENT, HeaderValue::from_static(pgb_core::HTTP_USER_AGENT));
        reqwest::Client::builder()
            .default_headers(headers)
            .connect_timeout(REQUEST_TIMEOUT)
            .read_timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .inspect_err(|err| tracing::error!("price http client setup failed: {err}"))
            .ok()
    })
    .clone()
}

// Nobitex quotes rials; dropping the last digit gives tomans.
fn toman_price(data: &Value, currency: &str) -> Option<i64> {
    if data.get("status").and_then(Value::as_str) != Some("ok") {
        return None;
    }
    let rial = data
        .get("stats")?
        .get(format!("{currency}-rls"))?
        .get("bestSell")?
        .as_str()?;
    let end = rial.char_indices().next_back()?.0;
    rial[..end].trim().parse().ok().filter(|price| *price > 0)
}

async fn fetch_toman_price(currency: &str) -> anyhow::Result<i64> {
    let client = http_client().ok_or_else(|| anyhow::anyhow!("http client is not available"))?;
    let response = client
        .get(format!(
            "{NOBITEX_STATS_URL}?srcCurrency={currency}&dstCurrency=rls"
        ))
        .send()
        .await?;
    let status = response.status().as_u16();
    anyhow::ensure!(status == 200, "status {status}");
    let data: Value = serde_json::from_slice(&response.bytes().await?)?;
    toman_price(&data, currency).ok_or_else(|| anyhow::anyhow!("the answer holds no price"))
}

pub async fn get_prices_and_update(ctx: &Ctx) -> anyhow::Result<()> {
    let started = Instant::now();
    tracing::debug!("[JOB] get_prices_and_update started");

    let mut results = Vec::new();
    for (currency, key) in MARKETS {
        let price = match fetch_toman_price(currency).await {
            Ok(price) => Some(price),
            Err(err) => {
                tracing::error!("Error fetching {currency} price: {err:#}");
                None
            }
        };
        results.push((key, price));
    }
    let updates: Vec<(&str, Value)> = results
        .iter()
        .filter_map(|(key, price)| price.map(|price| (*key, json!(price))))
        .collect();
    if !updates.is_empty() {
        match settings_repo::get_settings(&ctx.app.db).await {
            Some(settings) => {
                settings_repo::update_setting(&ctx.app.db, settings.id, &updates).await;
            }
            None => tracing::warn!("Settings not found; prices fetched but not saved."),
        }
    }

    let summary: Vec<String> = results
        .iter()
        .map(|(key, price)| {
            let state = if price.is_some() { "updated" } else { "failed" };
            format!("{key}={state}")
        })
        .collect();
    tracing::info!(
        "[JOB] get_prices_and_update | duration={:.2}s, {}",
        started.elapsed().as_secs_f64(),
        summary.join(", ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobitex_rials_become_tomans() {
        let data = json!({"status": "ok", "stats": {"usdt-rls": {"bestSell": "1234567"}}});
        assert_eq!(toman_price(&data, "usdt"), Some(123_456));
        assert_eq!(toman_price(&data, "trx"), None);
        let failed = json!({"status": "failed", "stats": {"usdt-rls": {"bestSell": "1234567"}}});
        assert_eq!(toman_price(&failed, "usdt"), None);
        let decimal = json!({"status": "ok", "stats": {"usdt-rls": {"bestSell": "1234567.0"}}});
        assert_eq!(toman_price(&decimal, "usdt"), None);
    }
}
