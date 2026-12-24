use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use indexmap::IndexMap;
use pgb_core::time::zone;
use pgb_domain::format::periods::midnight;
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::py_round_ndigits;
use pgb_panel::PanelClient;
use pgb_panel::PanelDateTime;
use pgb_panel::client::UsageParams;
use pgb_panel::models::{Period, UserUsageStatsList};

use super::locations::format_node_name_for_display;
use crate::billing::panel_tools::panel_client;

pub const PERIOD_OPTIONS: [i64; 3] = [7, 14, 30];
pub const CHART_SERIES_COLORS: [&str; 8] = [
    "#eab308", "#a855f7", "#ec4899", "#22d3ee", "#34d399", "#f97316", "#6366f1", "#14b8a6",
];

pub type NodeDaily = IndexMap<String, HashMap<NaiveDate, i64>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trend {
    Up,
    Down,
    Stable,
}

impl Trend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Stable => "stable",
        }
    }
}

pub fn usage_day(stamp: &PanelDateTime) -> NaiveDate {
    match stamp.offset() {
        Some(offset) if offset.local_minus_utc() != 0 => stamp.naive_local().date(),
        _ => stamp.to_utc().with_timezone(&zone()).date_naive(),
    }
}

async fn node_name_map(client: &PanelClient) -> HashMap<String, String> {
    match client.list_nodes().await {
        Ok(nodes) => nodes
            .into_iter()
            .filter(|(_, name)| !name.is_empty())
            .map(|(id, name)| (id.to_string(), name))
            .collect(),
        Err(err) => {
            tracing::warn!("Could not fetch node names for usage chart: {err}");
            HashMap::new()
        }
    }
}

fn node_display_name(key: &str, panel: &Panels, names: &HashMap<String, String>) -> String {
    let mut raw = names.get(key.trim()).cloned();
    if raw.is_none()
        && !key.is_empty()
        && key.chars().all(|c| c.is_ascii_digit())
        && let Ok(number) = key.parse::<i64>()
    {
        raw = names.get(&number.to_string()).cloned();
    }
    format_node_name_for_display(&raw.unwrap_or_else(|| key.to_string()), panel)
}

async fn usage_by_node(
    panel: &Panels,
    panel_userid: i64,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> anyhow::Result<(UserUsageStatsList, HashMap<String, String>)> {
    let client = panel_client(panel);
    let params = UsageParams {
        period: Some(Period::Day),
        node_id: None,
        group_by_node: Some(true),
        start: Some(PanelDateTime::aware(start.with_timezone(&zone()))),
        end: Some(PanelDateTime::aware(end.with_timezone(&zone()))),
    };
    let (usage, names) = tokio::join!(
        client.get_user_usage_by_id(panel_userid, &params),
        node_name_map(&client)
    );
    Ok((usage?, names))
}

pub async fn fetch_usage_chart_series(
    panel: &Panels,
    panel_userid: i64,
    days: i64,
) -> anyhow::Result<(Vec<NaiveDate>, NodeDaily, Vec<(NaiveDate, i64)>)> {
    let now = Utc::now();
    let (usage, names) = usage_by_node(panel, panel_userid, now - TimeDelta::days(days), now).await?;
    let mut node_daily = NodeDaily::new();
    let mut dates: Vec<NaiveDate> = Vec::new();
    for (node_key, stats) in &usage.stats {
        let name = node_display_name(node_key, panel, &names);
        let bucket = node_daily.entry(name).or_default();
        for stat in stats {
            let day = usage_day(&stat.period_start);
            if !dates.contains(&day) {
                dates.push(day);
            }
            *bucket.entry(day).or_insert(0) += stat.total_traffic;
        }
    }
    dates.sort();
    let totals = dates
        .iter()
        .map(|day| {
            let total = node_daily
                .values()
                .map(|days| days.get(day).copied().unwrap_or(0))
                .sum();
            (*day, total)
        })
        .collect();
    Ok((dates, node_daily, totals))
}

pub async fn fetch_day_node_usage(
    panel: &Panels,
    panel_userid: i64,
    day: NaiveDate,
) -> anyhow::Result<Vec<(String, i64)>> {
    let at_midnight = |day: NaiveDate| {
        DateTime::from_timestamp(midnight(day), 0).ok_or_else(|| anyhow::anyhow!("{day} is out of range"))
    };
    let (start, end) = (at_midnight(day)?, at_midnight(day + TimeDelta::days(1))?);
    let (usage, names) = usage_by_node(panel, panel_userid, start, end).await?;
    let mut nodes: IndexMap<String, i64> = IndexMap::new();
    for (node_key, stats) in &usage.stats {
        let name = node_display_name(node_key, panel, &names);
        let total: i64 = stats.iter().map(|stat| stat.total_traffic).sum();
        if total > 0 {
            *nodes.entry(name).or_insert(0) += total;
        }
    }
    let mut points: Vec<(String, i64)> = nodes.into_iter().collect();
    points.sort_by_key(|(_, value)| std::cmp::Reverse(*value));
    Ok(points)
}

pub fn compute_usage_trend(daily_totals: &[(NaiveDate, i64)]) -> (f64, Trend) {
    if daily_totals.len() < 4 {
        return (0.0, Trend::Stable);
    }
    let mut ordered = daily_totals.to_vec();
    ordered.sort_by_key(|(day, _)| *day);
    let mid = ordered.len() / 2;
    let first: i64 = ordered[..mid].iter().map(|(_, value)| value).sum();
    let second: i64 = ordered[mid..].iter().map(|(_, value)| value).sum();
    if first <= 0 {
        return if second > 0 {
            (100.0, Trend::Up)
        } else {
            (0.0, Trend::Stable)
        };
    }
    let change = (second - first) as f64 / first as f64 * 100.0;
    if change > 5.0 {
        (py_round_ndigits(change, 1), Trend::Up)
    } else if change < -5.0 {
        (py_round_ndigits(change.abs(), 1), Trend::Down)
    } else {
        (py_round_ndigits(change.abs(), 1), Trend::Stable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_day_reads_both_kinds_of_panel() {
        let day = NaiveDate::from_ymd_opt(2026, 3, 21).unwrap();
        for stamp in [
            "2026-03-21T00:00:00+03:30",
            "2026-03-21T00:00:00-05:00",
            "2026-03-21T00:00:00Z",
            "2026-03-20T20:30:00Z",
        ] {
            assert_eq!(
                usage_day(&PanelDateTime::parse_str(stamp).unwrap()),
                day,
                "{stamp}"
            );
        }
    }
}
