use axum::extract::State;
use pgb_core::i18n::fa;
use pgb_domain::models::{ReferralPayout, ReferralSettings};
use pgb_domain::pyfmt::py_strip;
use pgb_domain::repo::{referral, referral_payouts};
use pgb_services::billing::referral_payouts::notify_user_of_settlement;
use serde_json::json;

use crate::auth::panel;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, page_meta};
use crate::models::panel::marketing::{
    PanelReferralPayoutRow, PanelReferralPayoutSettleRequest, PanelReferralPayoutsRequest,
    PanelReferralPayoutsResponse, PanelReferralRequest, PanelReferralResponse, PanelReferralRewardRow,
    PanelReferralSaveRequest, PanelReferralSettings,
};
use crate::panel_ops::resellers::{audit, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

const PAYOUT_PENDING: &str = "pending";

pub fn router() -> Router {
    Router::new()
        .post("/panel/referral", referral_overview)
        .post("/panel/referral/save", save_referral)
        .post("/panel/referral/payouts", referral_payouts_list)
        .post("/panel/referral/payouts/settle", settle_referral_payout)
}

fn side_mode(mode: &str) -> String {
    if mode == "percent" { "percent" } else { "fixed" }.to_string()
}

fn or_default(value: i64, default: i64) -> i64 {
    if value != 0 { value } else { default }
}

fn settings_view(settings: Option<&ReferralSettings>) -> PanelReferralSettings {
    let Some(s) = settings else {
        return PanelReferralSettings {
            referral_reward_percent: 10,
            referral_bonus_percent: 5,
            referral_withdraw_min: 0,
            ..PanelReferralSettings::default()
        };
    };
    PanelReferralSettings {
        referral_enabled: s.referral_enabled,
        referral_reward_amount: s.referral_reward_amount,
        referral_reward_mode: side_mode(&s.referral_reward_mode),
        referral_reward_percent: or_default(s.referral_reward_percent, 10),
        referral_reward_max: s.referral_reward_max,
        referral_bonus_amount: s.referral_bonus_amount,
        referral_bonus_mode: side_mode(&s.referral_bonus_mode),
        referral_bonus_percent: or_default(s.referral_bonus_percent, 5),
        referral_bonus_max: s.referral_bonus_max,
        referral_reward_destination: if s.referral_reward_destination == "earnings" {
            "earnings"
        } else {
            "wallet"
        }
        .into(),
        referral_withdraw_enabled: s.referral_withdraw_enabled,
        referral_withdraw_min: s.referral_withdraw_min,
        referral_transfer_enabled: s.referral_transfer_enabled,
        referral_banner_text: s.referral_banner_text.clone(),
    }
}

async fn referral_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelReferralRequest>,
) -> ApiResult<Json<PanelReferralResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let db = &state.app.db;
        let settings = referral::get_settings(db).await;
        let rewards = queries::referral_rewards(db, payload.page, payload.limit).await?;
        Ok(PanelReferralResponse {
            settings: settings_view(settings.as_ref()),
            rewards: rewards
                .rows
                .iter()
                .map(|item| PanelReferralRewardRow {
                    id: item.id,
                    referrer_id: Some(item.referrer_id),
                    referred_id: Some(item.referred_id),
                    reward_amount: item.reward_amount,
                    bonus_amount: item.bonus_amount,
                    base_amount: item.base_amount,
                    reward_percent: item.reward_percent,
                    bonus_percent: item.bonus_percent,
                    status: Some(item.status.clone()),
                    created_at: Some(item.created_at),
                })
                .collect(),
            meta: page_meta(rewards.total, payload.page, payload.limit),
            total_rewarded: rewards.total,
            total_paid: rewards.paid,
            total_bonus: rewards.bonus,
            ..PanelReferralResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn save_referral(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelReferralSaveRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let auth = payload.auth.clone();
    panel::run(state, &caller, &auth, |actor| async move {
        let db = &state.app.db;
        if referral::get_settings(db).await.is_none() {
            referral::create_default_settings(db).await;
        }
        let banner = py_strip(&payload.referral_banner_text);
        let banner = (!banner.is_empty()).then(|| banner.to_string());
        let p = &payload;
        let updated = referral::update_settings(
            db,
            vec![
                ("referral_enabled", p.referral_enabled.into()),
                ("referral_reward_amount", p.referral_reward_amount.into()),
                ("referral_reward_mode", p.referral_reward_mode.clone().into()),
                ("referral_reward_percent", p.referral_reward_percent.into()),
                ("referral_reward_max", p.referral_reward_max.into()),
                ("referral_bonus_mode", p.referral_bonus_mode.clone().into()),
                ("referral_bonus_percent", p.referral_bonus_percent.into()),
                ("referral_bonus_max", p.referral_bonus_max.into()),
                (
                    "referral_reward_destination",
                    p.referral_reward_destination.clone().into(),
                ),
                ("referral_withdraw_enabled", p.referral_withdraw_enabled.into()),
                ("referral_withdraw_min", p.referral_withdraw_min.into()),
                ("referral_transfer_enabled", p.referral_transfer_enabled.into()),
                ("referral_bonus_amount", p.referral_bonus_amount.into()),
                ("referral_banner_text", banner.into()),
            ],
        )
        .await;
        if updated.is_none() {
            return Ok(ActionResponse::failure(fa("api_referral.settings_not_saved")));
        }
        let detail = json!({
            "enabled": p.referral_enabled,
            "reward": p.referral_reward_amount,
            "mode": p.referral_reward_mode,
            "percent": p.referral_reward_percent,
            "max": p.referral_reward_max,
            "bonus_mode": p.referral_bonus_mode,
            "bonus_percent": p.referral_bonus_percent,
            "bonus_max": p.referral_bonus_max,
            "destination": p.referral_reward_destination,
            "withdraw": p.referral_withdraw_enabled,
            "withdraw_min": p.referral_withdraw_min,
            "transfer": p.referral_transfer_enabled,
            "bonus": p.referral_bonus_amount,
        });
        audit::record(
            db,
            &actor,
            "referral_settings_update",
            Some("referral"),
            None,
            detail.as_object().cloned(),
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa("api_referral.settings_saved").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}

fn payout_row(row: &ReferralPayout) -> PanelReferralPayoutRow {
    PanelReferralPayoutRow {
        id: row.id,
        user_id: row.user_id,
        amount: row.amount,
        method: row.method.clone(),
        status: row.status.clone(),
        card_number: row.card_number.clone(),
        card_holder: row.card_holder.clone(),
        admin_id: row.admin_id,
        admin_note: row.admin_note.clone(),
        created_at: Some(row.created_at),
        reviewed_at: row.reviewed_at,
    }
}

async fn referral_payouts_list(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelReferralPayoutsRequest>,
) -> ApiResult<Json<PanelReferralPayoutsResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |_| async move {
        let db = &state.app.db;
        let status = (!payload.status.is_empty()).then_some(payload.status.as_str());
        let (rows, total) = referral_payouts::list_payouts(db, status, payload.page, payload.limit).await;
        let (_, pending_count) = referral_payouts::list_payouts(db, Some(PAYOUT_PENDING), 1, 1).await;
        Ok(PanelReferralPayoutsResponse {
            payouts: rows.iter().map(payout_row).collect(),
            meta: page_meta(total, payload.page, payload.limit),
            pending_count,
            ..PanelReferralPayoutsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn settle_referral_payout(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelReferralPayoutSettleRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    panel::run(state, &caller, &payload.auth, |actor| async move {
        let db = &state.app.db;
        let note = py_strip(&payload.note);
        let note = (!note.is_empty()).then_some(note);
        let (payout, error) =
            referral_payouts::settle(db, payload.id, actor.user_id, payload.paid, note).await;
        let payout = match payout {
            Some(payout) if error.is_empty() => payout,
            _ => {
                let error = if error.is_empty() {
                    fa("errors.payout_not_found").to_string()
                } else {
                    error
                };
                return Ok(ActionResponse::failure(error));
            }
        };
        notify_user_of_settlement(state, &payout).await;
        audit::record(
            db,
            &actor,
            if payload.paid {
                "referral_payout_paid"
            } else {
                "referral_payout_rejected"
            },
            Some("referral_payout"),
            Some(payout.id.to_string()),
            json!({ "user_id": payout.user_id, "amount": payout.amount })
                .as_object()
                .cloned(),
        )
        .await;
        Ok(ActionResponse {
            message: Some(
                if payload.paid {
                    fa("api_referral.payout_paid")
                } else {
                    fa("api_referral.payout_rejected")
                }
                .into(),
            ),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}
