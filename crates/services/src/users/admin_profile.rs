use chrono::{Local, TimeZone};
use pgb_core::i18n::{fa, tr};
use pgb_core::send_queue::Button;
use pgb_domain::pyfmt::fmt_int_commas as format_number;
use pgb_domain::repo::{services, user as users};
use pgb_telegram::InlineKeyboard;
use pgb_telegram::buttons::from_buttons;

use crate::Ctx;
use crate::billing::user_state::get_step;
use crate::payments::stats::{PaidWindow, Totals, gateway_totals};

const STEP_FIELD: &str = "_current";

const PAYMENT_METHODS: [&str; 6] = ["manual", "crypto", "stars", "tonpays", "zarinpal", "zibal"];

fn payment_lines(totals: &Totals) -> String {
    let mut out = String::new();
    for method in PAYMENT_METHODS {
        let item = totals.get(method);
        if item.count > 0 {
            out.push_str(&tr(
                "user_profile.payment_line",
                &[
                    ("label", &tr(&format!("user_profile.method_{method}"), &[])),
                    ("count", &item.count),
                    ("amount", &format_number(item.total_amount)),
                ],
            ));
        }
    }
    out
}

async fn user_state(ctx: &Ctx, user_id: i64) -> Vec<(String, String)> {
    let Some(mut conn) = ctx.app.redis.get().await else {
        return Vec::new();
    };
    let result: redis::RedisResult<Vec<(String, String)>> = redis::cmd("HGETALL")
        .arg(ctx.app.redis.key(&format!("user:{user_id}")))
        .query_async(&mut conn)
        .await;
    result.unwrap_or_else(|err| {
        tracing::warn!("Redis get_user_state({user_id}): {err}");
        Vec::new()
    })
}

async fn db_status(ctx: &Ctx, user_id: i64) -> Option<String> {
    users::get_user_status(&ctx.app.db, user_id)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!("Could not read status of user {user_id}: {err}");
            None
        })
}

fn safe_mode_admin_label(value: Option<bool>) -> &'static str {
    if value == Some(true) {
        fa("manage_user.safe_mode_on")
    } else {
        fa("manage_user.safe_mode_off")
    }
}

async fn build_user_step_admin_lines(ctx: &Ctx, user_id: i64) -> String {
    let (status, state) = tokio::join!(db_status(ctx, user_id), user_state(ctx, user_id));
    let step = state
        .iter()
        .find(|(field, _)| field == STEP_FIELD)
        .map(|(_, value)| value.as_str())
        .filter(|value| !value.is_empty());
    let mut lines = vec![
        tr("user_profile.current_step", &[("step", &step.unwrap_or("—"))]),
        tr(
            "user_profile.account_status",
            &[(
                "status",
                &status
                    .as_deref()
                    .filter(|status| !status.is_empty())
                    .unwrap_or("—"),
            )],
        ),
    ];
    let temp_keys: Vec<&str> = state
        .iter()
        .map(|(field, _)| field.as_str())
        .filter(|field| *field != STEP_FIELD)
        .collect();
    if !temp_keys.is_empty() {
        let mut preview = temp_keys
            .iter()
            .take(10)
            .map(|key| format!("`{key}`"))
            .collect::<Vec<_>>()
            .join(", ");
        if temp_keys.len() > 10 {
            preview.push_str(&format!(" … (+{})", temp_keys.len() - 10));
        }
        lines.push(tr("user_profile.redis_keys", &[("keys", &preview)]));
    }
    lines.join("\n") + "\n"
}

pub async fn build_manage_user_menu_text(ctx: &Ctx, user_id: i64, header: &str) -> String {
    let step = get_step(ctx, user_id).await;
    tr(
        "user_profile.manage_menu",
        &[("header", &header), ("step", &step.as_deref().unwrap_or("None"))],
    )
}

pub async fn display_user_info_admin(
    ctx: &Ctx,
    user_id: i64,
) -> anyhow::Result<Option<(String, Option<InlineKeyboard>)>> {
    let db = &ctx.app.db;
    let (user, payments, user_services, step_lines) = tokio::join!(
        users::read_user(db, user_id),
        gateway_totals(
            db,
            PaidWindow {
                user_id: Some(user_id),
                ..PaidWindow::default()
            }
        ),
        services::get_services_reverse(db, user_id),
        build_user_step_admin_lines(ctx, user_id),
    );
    let Some(user) = user? else {
        return Ok(None);
    };
    let payments = payments?;
    let active_services = user_services.iter().filter(|service| service.enable).count();
    let total_volume: i64 = user_services
        .iter()
        .map(|service| service.package_size.unwrap_or(0))
        .sum();

    let ref_user = match user.r#ref.filter(|referrer| *referrer != 0) {
        Some(referrer) => users::read_user(db, referrer).await?,
        None => None,
    };
    let join_date = user
        .time_s
        .filter(|time| *time != 0)
        .and_then(|time| Local.timestamp_opt(time, 0).single())
        .map_or_else(
            || fa("format.unknown").to_string(),
            |time| time.format("%Y/%m/%d %H:%M").to_string(),
        );
    let total_volume_gb = total_volume as f64 / 1024f64.powi(3);
    let safe_label = safe_mode_admin_label(user.safe_mode);
    let tested = user.tested.unwrap_or(false);

    let mut buttons = vec![
        vec![Button::callback(
            tr("user_profile.safe_mode_button", &[("state", &safe_label)]),
            format!("ToggleSafeMode:{user_id}").as_bytes(),
        )],
        vec![Button::callback(
            fa("common.back_plain"),
            format!("BackToUserManagement:{user_id}").as_bytes(),
        )],
    ];
    if tested {
        buttons.insert(
            1,
            vec![Button::callback(
                fa("user_profile.reset_trial_button"),
                format!("ResetTest:{user_id}").as_bytes(),
            )],
        );
    }

    let mut transaction_details = payment_lines(&payments);
    if transaction_details.is_empty() {
        transaction_details = tr("user_profile.no_payments", &[]);
    }
    let phone = user
        .number
        .as_deref()
        .filter(|number| !number.is_empty())
        .unwrap_or(fa("business.number_missing"));
    let referrer = ref_user.map_or_else(|| fa("common.none").to_string(), |r| format!("`{}`", r.id));
    let language = if user.language == "fa" {
        fa("business.language_fa")
    } else {
        fa("business.language_en")
    };
    let trial = if tested {
        fa("user_profile.trial_used")
    } else {
        fa("user_profile.trial_unused")
    };
    let text = tr(
        "user_profile.details",
        &[
            ("id", &user.id),
            ("step_lines", &step_lines),
            ("join_date", &join_date),
            ("phone", &phone),
            ("amount", &format_number(user.amount.unwrap_or(0))),
            (
                "invite",
                &user.invite.map_or_else(|| "None".to_string(), |v| v.to_string()),
            ),
            ("payments", &transaction_details),
            ("purchases", &payments.get("total").count),
            ("spent", &format_number(payments.get("total").total_amount)),
            ("services", &user_services.len()),
            ("active_services", &active_services),
            ("volume", &format!("{total_volume_gb:.2}")),
            ("referrer", &referrer),
            ("language", &language),
            ("safe_mode", &safe_label),
            ("trial", &trial),
        ],
    );
    let keyboard = from_buttons(&buttons)?;
    Ok(Some((text, keyboard)))
}
