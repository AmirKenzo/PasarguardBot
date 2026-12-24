use pgb_core::time::now_secs;
use pgb_domain::models::{Panels, Service};
use pgb_domain::repo::{services, trial_records};
use pgb_telegram::ParseMode;

use super::{LOG_OTHER, notify_user, py_opt};
use crate::Ctx;
use crate::billing::direct_pay::bot_text;
use crate::log_language::LogText;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrialEnd {
    Time,
    Data,
}

impl TrialEnd {
    const fn text_key(self) -> &'static str {
        match self {
            Self::Time => "webhook_notification_trial_expired",
            Self::Data => "webhook_notification_trial_data_exhausted",
        }
    }

    const fn log_key(self) -> &'static str {
        match self {
            Self::Time => "admin_logs.trial_expired",
            Self::Data => "admin_logs.trial_used_up",
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Data => "data",
        }
    }
}

/// A trial whose time is over, or whose owner was already told that it ended (data used up).
pub fn trial_ended(service: &Service, now: i64) -> bool {
    service.is_test == Some(true)
        && (service.warning != 0
            || service
                .expiration_time
                .is_some_and(|expiry| expiry != 0 && expiry <= now))
}

/// Tells the owner once, whoever notices first (panel webhook or a job). The trial itself stays listed as
/// expired until the panel's grace days are over. A message that could not be sent is tried again by the jobs.
pub async fn notify_trial_ended(
    ctx: &Ctx,
    (code, username, owner): (i64, &str, Option<i64>),
    panel: Option<&Panels>,
    end: TrialEnd,
    used_bytes: Option<i64>,
) -> bool {
    let db = &ctx.app.db;
    let now = now_secs();
    match services::claim_ended_notice(db, code, now).await {
        Ok(true) => {}
        Ok(false) => return false,
        Err(err) => {
            tracing::error!("could not mark the ended trial {code}: {err}");
            return false;
        }
    }
    let message = bot_text(ctx, owner.unwrap_or_default(), end.text_key())
        .await
        .replace("{service_code}", &code.to_string())
        .replace("{config_name}", username);
    if !notify_user(ctx, "trial_end", owner, &message, ParseMode::Html).await {
        let values = vec![("warning", 0_i64.into()), ("warning_time", 0_i64.into())];
        services::update_service(db, code, values).await;
        return false;
    }
    if let Err(err) = trial_records::set_ended(db, code, now, end.as_str(), used_bytes).await {
        tracing::error!("could not update the trial record of service {code}: {err}");
    }
    let panel_name = panel.map_or("—", |panel| panel.name.as_str());
    let log = LogText::t(
        end.log_key(),
        &[
            ("code", &code),
            ("name", &username),
            ("user_id", &py_opt(owner)),
            ("panel", &panel_name),
        ],
    );
    ctx.enqueue_log_text(LOG_OTHER, log).await;
    true
}
