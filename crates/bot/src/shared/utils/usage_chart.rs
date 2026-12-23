use chrono::{FixedOffset, NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc};
use chrono_tz::Asia::Tehran;
use pgb_core::i18n::tr;
use pgb_domain::format::{DateInput, PyNum, format_size, time_date};
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::{fmt_fixed, py_round};
use pgb_panel::PanelDateTime;
use pgb_panel::client::UsageParams;
use pgb_panel::models::Period;
use pgb_services::billing::panel_tools::panel_client;

use crate::keyboards::markup::{InlineButton, InlineRows};

pub use pgb_services::webapp::usage_chart::{
    CHART_SERIES_COLORS, NodeDaily, PERIOD_OPTIONS, Trend, compute_usage_trend, fetch_day_node_usage,
    fetch_usage_chart_series,
};

pub const DAYS_PER_PAGE: usize = 7;
pub const BAR_WIDTH: usize = 12;
pub const NODE_NAME_WIDTH: usize = 22;

const TEHRAN_LMT_SECONDS: i32 = 3 * 3600 + 25 * 60 + 44;

pub fn tehran_today() -> NaiveDate {
    Utc::now().with_timezone(&Tehran).date_naive()
}

fn jalali_of(day: NaiveDate) -> String {
    let offset = FixedOffset::east_opt(TEHRAN_LMT_SECONDS).expect("valid offset");
    let midnight = offset
        .from_local_datetime(&day.and_time(NaiveTime::MIN))
        .single()
        .expect("fixed offsets are unambiguous");
    time_date(Some(DateInput::Aware(midnight)))
        .map(|date| date.j)
        .unwrap_or_default()
}

pub fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => tr("usage_chart.today", &[]),
        1 => tr("usage_chart.yesterday", &[]),
        delta @ 2..=6 => tr("format.ago_days", &[("count", &delta)]),
        _ => jalali_of(day),
    }
}

pub fn render_bar(value: i64, max_value: i64, width: usize) -> String {
    if max_value <= 0 || value <= 0 {
        return "░".repeat(width);
    }
    let filled = py_round(value as f64 / max_value as f64 * width as f64).max(1) as usize;
    let filled = filled.min(width);
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

pub fn format_compact_size(value: i64) -> String {
    if value >= 1_073_741_824 {
        return format!("{} GB", fmt_fixed(value as f64 / 1_073_741_824.0, 1));
    }
    if value >= 1_048_576 {
        return format!("{} MB", fmt_fixed(value as f64 / 1_048_576.0, 0));
    }
    if value >= 1024 {
        return format!("{} KB", fmt_fixed(value as f64 / 1024.0, 0));
    }
    format!("{value} B")
}

fn period_label(days: i64) -> String {
    match days {
        7 => tr("usage_chart.period_7", &[]),
        14 => tr("usage_chart.period_14", &[]),
        30 => tr("usage_chart.period_30", &[]),
        other => tr("format.days", &[("count", &other)]),
    }
}

fn size_label(value: i64) -> String {
    format_size(Some(PyNum::Int(value)), 1)
}

fn ljust(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        return text.to_string();
    }
    format!("{text}{}", " ".repeat(width - len))
}

fn rjust(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        return text.to_string();
    }
    format!("{}{text}", " ".repeat(width - len))
}

pub async fn fetch_daily_usage(
    panel: &Panels,
    panel_userid: i64,
    days: i64,
) -> anyhow::Result<Vec<(NaiveDate, i64)>> {
    let now = Utc::now();
    let params = UsageParams {
        period: Some(Period::Day),
        node_id: None,
        group_by_node: Some(false),
        start: Some(PanelDateTime::aware(now - TimeDelta::days(days))),
        end: Some(PanelDateTime::aware(now)),
    };
    let usage = panel_client(panel)
        .get_user_usage_by_id(panel_userid, &params)
        .await?;
    let mut daily: Vec<(NaiveDate, i64)> = Vec::new();
    for (_, stats) in &usage.stats {
        for stat in stats {
            let day = stat.period_start.to_utc().with_timezone(&Tehran).date_naive();
            match daily.iter_mut().find(|(existing, _)| *existing == day) {
                Some(entry) => entry.1 += stat.total_traffic,
                None => daily.push((day, stat.total_traffic)),
            }
        }
    }
    daily.sort_by_key(|(day, _)| std::cmp::Reverse(*day));
    Ok(daily)
}

fn page_slice<T>(points: &[T], page: usize) -> &[T] {
    let start = (page * DAYS_PER_PAGE).min(points.len());
    let end = ((page + 1) * DAYS_PER_PAGE).min(points.len());
    &points[start..end]
}

fn total_pages(points: usize) -> usize {
    points.div_ceil(DAYS_PER_PAGE).max(1)
}

fn peak_point(points: &[(NaiveDate, i64)]) -> Option<(NaiveDate, i64)> {
    let mut peak: Option<(NaiveDate, i64)> = None;
    for &(day, value) in points {
        if peak.is_none_or(|(_, best)| value > best) {
            peak = Some((day, value));
        }
    }
    peak
}

pub fn build_usage_chart_message(
    username: &str,
    service_code: &str,
    daily_points: &[(NaiveDate, i64)],
    days: i64,
    page: usize,
) -> String {
    let today = tehran_today();
    let page_points = page_slice(daily_points, page);
    let pages = total_pages(daily_points.len());

    if page_points.is_empty() {
        return tr(
            "usage_chart.empty",
            &[("username", &username), ("service_code", &service_code)],
        );
    }

    let page_total: i64 = page_points.iter().map(|(_, value)| value).sum();
    let period_total: i64 = daily_points.iter().map(|(_, value)| value).sum();
    let max_value = page_points
        .iter()
        .map(|(_, value)| *value)
        .max()
        .filter(|max| *max != 0)
        .unwrap_or(1);
    let avg_value = period_total.div_euclid(daily_points.len() as i64);
    let (peak_day, peak_value) = peak_point(daily_points).unwrap_or((today, 0));

    let chart_block = page_points
        .iter()
        .map(|(day, value)| {
            let label: String = ljust(&day_label(*day, today), 10).chars().take(10).collect();
            let bar = render_bar(*value, max_value, BAR_WIDTH);
            let size = rjust(&format_compact_size(*value), 8);
            format!("{label} {bar} {size}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let period_label = period_label(days);

    tr(
        "usage_chart.chart",
        &[
            ("period", &period_label),
            ("username", &username),
            ("code", &service_code),
            ("page", &(page + 1)),
            ("pages", &pages),
            ("chart", &chart_block),
            ("total", &size_label(period_total)),
            ("average", &size_label(avg_value)),
            ("peak_day", &day_label(peak_day, today)),
            ("peak", &size_label(peak_value)),
            ("page_total", &size_label(page_total)),
        ],
    )
}

pub fn build_day_detail_message(
    username: &str,
    service_code: &str,
    day: NaiveDate,
    node_points: &[(String, i64)],
) -> String {
    let today = tehran_today();
    let day_title = day_label(day, today);
    let jalali = jalali_of(day);

    if node_points.is_empty() {
        return tr(
            "usage_chart.day_empty",
            &[("day", &day_title), ("date", &jalali), ("username", &username)],
        );
    }

    let day_total: i64 = node_points.iter().map(|(_, value)| value).sum();
    let max_value = node_points
        .iter()
        .map(|(_, value)| *value)
        .max()
        .filter(|max| *max != 0)
        .unwrap_or(1);
    let chart_block = node_points
        .iter()
        .enumerate()
        .map(|(index, (node_name, value))| {
            let pct = if day_total != 0 {
                py_round(*value as f64 / day_total as f64 * 100.0)
            } else {
                0
            };
            let bar = render_bar(*value, max_value, 10);
            let name = if node_name.chars().count() <= NODE_NAME_WIDTH {
                node_name.clone()
            } else {
                let head: String = node_name.chars().take(NODE_NAME_WIDTH - 1).collect();
                format!("{head}…")
            };
            format!(
                "{:>2}. 📍 {} {bar} {} ({pct}%)",
                index + 1,
                ljust(&name, NODE_NAME_WIDTH),
                format_compact_size(*value)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    tr(
        "usage_chart.day_detail",
        &[
            ("day", &day_title),
            ("date", &jalali),
            ("username", &username),
            ("code", &service_code),
            ("chart", &chart_block),
            ("total", &size_label(day_total)),
            ("locations", &node_points.len()),
        ],
    )
}

pub fn build_usage_chart_buttons(
    service_code: &str,
    days: i64,
    page: usize,
    daily_points: &[(NaiveDate, i64)],
    back_data: &str,
) -> InlineRows {
    let pages = total_pages(daily_points.len());
    let page_points = page_slice(daily_points, page);

    let mut rows = InlineRows::new();
    let period_row = PERIOD_OPTIONS
        .iter()
        .map(|option| {
            let marker = if *option == days { "• " } else { "" };
            InlineButton::inline(
                tr(
                    "usage_chart.period_button",
                    &[("marker", &marker), ("option", &option)],
                ),
                format!("UsageChart:{service_code}:{option}:0"),
            )
        })
        .collect();
    rows.push(period_row);

    let mut nav_row = Vec::new();
    if page > 0 {
        nav_row.push(InlineButton::inline(
            tr("usage_chart.prev_button", &[]),
            format!("UsageChart:{service_code}:{days}:{}", page - 1),
        ));
    }
    if page + 1 < pages {
        nav_row.push(InlineButton::inline(
            tr("usage_chart.next_button", &[]),
            format!("UsageChart:{service_code}:{days}:{}", page + 1),
        ));
    }
    if !nav_row.is_empty() {
        rows.push(nav_row);
    }

    for (day, value) in page_points {
        if *value <= 0 {
            continue;
        }
        let label = format!(
            "📍 {} — {}",
            day_label(*day, tehran_today()),
            format_compact_size(*value)
        );
        rows.push(vec![InlineButton::inline(
            label,
            format!("UsageChartDay:{service_code}:{day}:{days}:{page}"),
        )]);
    }

    rows.push(vec![InlineButton::inline(
        tr("usage_chart.back_to_service", &[]),
        back_data,
    )]);
    rows
}

pub fn build_day_detail_buttons(service_code: &str, days: i64, page: usize, back_data: &str) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("usage_chart.back_to_chart", &[]),
            format!("UsageChart:{service_code}:{days}:{page}"),
        )],
        vec![InlineButton::inline(
            tr("usage_chart.back_to_service", &[]),
            back_data,
        )],
    ]
}
