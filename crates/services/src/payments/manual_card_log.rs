use chrono::DateTime;
use pgb_core::Db;
use pgb_core::i18n::{DEFAULT_LANGUAGE, I18n};
use pgb_domain::db::DbResult;
use pgb_domain::models::ManualAutoApproveRule;
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::manual_auto_approve_rules::{
    WEBAPP_RECEIPT_TAG, count_user_transactions_by_method_status, rule_range,
};

use crate::LogText;

#[derive(Debug, Clone, Default)]
pub struct ManualCardCaption<'a> {
    pub user_id: i64,
    pub amount: i64,
    pub header: LogText,
    pub user_amount: Option<i64>,
    pub user_number: Option<&'a str>,
    pub user_exists: bool,
    pub first_name: Option<&'a str>,
    pub last_name: Option<&'a str>,
    pub username: Option<&'a str>,
    pub new_balance: Option<i64>,
    pub bonus: i64,
    pub total: Option<i64>,
    pub bonus_percent: i64,
    pub created_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub from_webapp: bool,
}

fn tehran_time(timestamp: i64) -> String {
    DateTime::from_timestamp(timestamp, 0).map_or_else(String::new, |time| {
        time.with_timezone(&chrono_tz::Asia::Tehran)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
}

fn review_duration(seconds: i64, lang: &str) -> String {
    let t = |key: &str, values: [i64; 2]| {
        let [first, second] = values;
        I18n::global().t(key, Some(lang), &[("count", &first), ("rest", &second)])
    };
    let seconds = seconds.max(0);
    let (minutes, secs) = (seconds / 60, seconds % 60);
    let (hours, rest) = (minutes / 60, minutes % 60);
    match (hours, minutes, secs, rest) {
        (0, 0, _, _) => t("format.seconds", [secs, 0]),
        (0, _, 0, _) => t("format.minutes", [minutes, 0]),
        (0, _, _, _) => t("format.minutes_seconds", [minutes, secs]),
        (_, _, _, 0) => t("format.hours", [hours, 0]),
        _ => t("format.hours_minutes", [hours, rest]),
    }
}

pub fn format_status_line(
    rule: Option<&ManualAutoApproveRule>,
    auto_approve_at: Option<i64>,
    successful_count: i64,
) -> LogText {
    let manual_only = || LogText::t("admin_logs.manual_only", &[("count", &successful_count)]);
    let Some(rule) = rule else {
        return manual_only();
    };
    if !rule.is_active || rule.auto_approve_delay_minutes <= 0 {
        return LogText::t(
            "admin_logs.manual_only_by_rule",
            &[("rule", &rule_range(rule)), ("count", &successful_count)],
        );
    }
    match auto_approve_at.filter(|at| *at != 0) {
        Some(at) => LogText::t(
            "admin_logs.auto_approve_at",
            &[
                ("minutes", &rule.auto_approve_delay_minutes),
                ("time", &tehran_time(at)),
                ("count", &successful_count),
                ("rule", &rule_range(rule)),
            ],
        ),
        None => manual_only(),
    }
}

pub async fn build_manual_card_log_caption(db: &Db, input: &ManualCardCaption<'_>) -> DbResult<LogText> {
    let counts = count_user_transactions_by_method_status(db, input.user_id).await?;
    let count = |method: &str, status: &str| {
        let key = (Some(method.to_string()), Some(status.to_string()));
        fmt_int_commas(counts.get(&key).copied().unwrap_or(0))
    };

    let tag = if input.from_webapp {
        format!(" {WEBAPP_RECEIPT_TAG}")
    } else {
        String::new()
    };
    let mut log = LogText::t("admin_logs.manual_card", &[("tag", &tag)]);
    log.append(&input.header);
    log.append(&LogText::t(
        "admin_logs.manual_card_user",
        &[("user_id", &input.user_id)],
    ));
    let names: Vec<&str> = [input.first_name, input.last_name]
        .into_iter()
        .flatten()
        .filter(|name| !name.is_empty())
        .collect();
    if !names.is_empty() {
        log.append(&LogText::t(
            "admin_logs.manual_card_name",
            &[("name", &names.join(" "))],
        ));
    }
    if let Some(username) = input.username.filter(|name| !name.is_empty()) {
        log.append(&LogText::t(
            "admin_logs.manual_card_username",
            &[("username", &username)],
        ));
    }
    if let (Some(created), Some(completed)) = (input.created_at, input.completed_at) {
        let line = |lang: &str| {
            let duration = review_duration(completed - created, lang);
            I18n::global().t(
                "admin_logs.manual_card_review_time",
                Some(lang),
                &[("duration", &duration)],
            )
        };
        log.push(&line(DEFAULT_LANGUAGE), &line("en"));
    }
    if input.user_exists
        && let Some(number) = input.user_number.filter(|number| !number.is_empty())
    {
        log.append(&LogText::t("admin_logs.manual_card_phone", &[("phone", &number)]));
    }
    let wallet_before = match (input.new_balance, input.total) {
        (Some(new_balance), Some(total)) => new_balance - total,
        _ if input.user_exists => input.user_amount.unwrap_or(0),
        _ => 0,
    };
    log.append(&LogText::t(
        "admin_logs.manual_card_amounts",
        &[
            ("balance", &fmt_int_commas(wallet_before)),
            ("amount", &fmt_int_commas(input.amount)),
        ],
    ));
    if input.bonus > 0 {
        log.append(&LogText::t(
            "admin_logs.manual_card_bonus",
            &[
                ("bonus", &fmt_int_commas(input.bonus)),
                ("percent", &input.bonus_percent),
            ],
        ));
        if let Some(total) = input.total {
            log.append(&LogText::t(
                "admin_logs.manual_card_total",
                &[("total", &fmt_int_commas(total))],
            ));
        }
    }
    if let Some(new_balance) = input.new_balance {
        log.append(&LogText::t(
            "admin_logs.manual_card_new_balance",
            &[("balance", &fmt_int_commas(new_balance))],
        ));
    }
    log.append(&LogText::t(
        "admin_logs.manual_card_counts",
        &[
            ("manual_approved", &count("manual", "approved")),
            ("manual_rejected", &count("manual", "rejected")),
            ("auto_approved", &count("auto", "approved")),
            ("auto_rejected", &count("auto", "rejected")),
        ],
    ));
    Ok(log)
}
