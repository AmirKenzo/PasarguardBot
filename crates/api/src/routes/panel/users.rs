use axum::extract::State;
use indexmap::IndexMap;
use pgb_core::i18n::fa;
use pgb_domain::format::conversions::normalise_phone_number;
use pgb_domain::models::{Panels, User};
use pgb_domain::repo::wallet_ledger::{self, LedgerKind};

use crate::auth::panel::{self, PanelActor};
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest, page_meta};
use crate::models::panel::users::{
    PanelTransferAdminRow, PanelTransferAdminsRequest, PanelTransferAdminsResponse, PanelTransferConflictRow,
    PanelTransferPreviewRequest, PanelTransferPreviewResponse, PanelTransferResultRow,
    PanelTransferStartRequest, PanelTransferStartResponse, PanelTransferStatusRequest,
    PanelTransferStatusResponse, PanelTransferUnlimitedRow, PanelUserBalanceRequest,
    PanelUserBalanceResponse, PanelUserBlockRequest, PanelUserDetailRequest, PanelUserDetailResponse,
    PanelUserMessageRequest, PanelUserPhoneRequest, PanelUserPhoneResponse, PanelUserRow,
    PanelUserServiceRow, PanelUserTransactionRow, PanelUserWalletEntryRow, PanelUserWalletHistoryRequest,
    PanelUserWalletHistoryResponse, PanelUsersRequest, PanelUsersResponse, PanelUsersStatsResponse,
};
use crate::panel_ops::users::admin_transfer::{self, TransferError};
use crate::panel_ops::users::{self as ops, audit_record, detail, queries};
use crate::response::Failure;
use crate::routing::Router;
use crate::state::ApiState;
use crate::{ApiResult, Json};

pub fn router() -> Router {
    Router::new()
        .post("/panel/users", list_users)
        .post("/panel/users/stats", users_stats)
        .post("/panel/users/detail", user_detail)
        .post("/panel/users/balance", adjust_balance)
        .post("/panel/users/wallet-history", wallet_history)
        .post("/panel/users/block", set_block)
        .post("/panel/users/phone", set_phone)
        .post("/panel/users/message", send_message)
        .post("/panel/users/transfer/admins", transfer_admins)
        .post("/panel/users/transfer/preview", transfer_preview)
        .post("/panel/users/transfer/start", transfer_start)
        .post("/panel/users/transfer/status", transfer_status)
}

pub fn user_state(user: &User) -> &'static str {
    match user.status.as_deref().unwrap_or("") {
        "ban" => "banned",
        "BlockedBot" => "blocked_bot",
        "DeleteAccount" => "deleted",
        _ => "active",
    }
}

fn user_row(user: &User, services: i64) -> PanelUserRow {
    let joined_at = user.time_s.filter(|time| *time != 0);
    PanelUserRow {
        id: user.id,
        status: user.status.clone(),
        state: user_state(user).to_string(),
        number: user.number.clone(),
        balance: user.amount.unwrap_or(0),
        joined_at,
        services,
        is_new: joined_at.is_some_and(|joined| joined >= queries::new_user_cutoff()),
    }
}

async fn list_users(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelUsersRequest>,
) -> ApiResult<Json<PanelUsersResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let ((rows, total), new_count) = tokio::try_join!(
            queries::list_users(
                state,
                payload.q.trim(),
                &payload.state,
                payload.page,
                payload.limit,
                &payload.sort,
            ),
            queries::count_new_users(state),
        )?;
        Ok(PanelUsersResponse {
            users: rows.iter().map(|user| user_row(user, 0)).collect(),
            meta: page_meta(total, payload.page, payload.limit),
            new_count,
            ..PanelUsersResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn users_stats(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelUsersStatsResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload, |_| async move {
        let stats = queries::new_user_stats(state).await?;
        Ok(PanelUsersStatsResponse {
            new_24h: stats.new_24h,
            new_prev_24h: stats.new_prev_24h,
            new_7d: stats.new_7d,
            new_daily: stats.new_daily,
            new_buyers_24h: stats.new_buyers_24h,
            active: stats.active,
            total: stats.total,
            ..PanelUsersStatsResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn user_detail(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelUserDetailRequest>,
) -> ApiResult<Json<PanelUserDetailResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let Some(user) = queries::get_user(state, payload.user_id).await? else {
            return Ok(PanelUserDetailResponse::failure(fa("api_users.not_found")));
        };
        let (services, transactions, referrals, panels) = tokio::try_join!(
            queries::user_services(state, payload.user_id),
            queries::user_transactions(state, payload.user_id, 20),
            queries::user_referrals(state, payload.user_id),
            queries::panel_names(state),
        )?;
        Ok(PanelUserDetailResponse {
            user: Some(user_row(&user, services.len() as i64)),
            services: services
                .iter()
                .map(|service| PanelUserServiceRow {
                    code: service.code,
                    username: Some(service.username.clone()),
                    panel: queries::panel_name(&panels, service.in_panel.unwrap_or(0)),
                    package_size: service.package_size.map(|size| size as f64),
                    expiration_time: service.expiration_time,
                    enable: service.enable,
                    is_test: service.is_test.unwrap_or(false),
                })
                .collect(),
            transactions: transactions
                .iter()
                .map(|tx| PanelUserTransactionRow {
                    id: tx.id,
                    amount: tx.amount,
                    status: Some(tx.status.as_str().to_string()),
                    created_at: Some(tx.created_at),
                })
                .collect(),
            referrals,
            ..PanelUserDetailResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn adjust_balance(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelUserBalanceRequest>,
) -> ApiResult<Json<PanelUserBalanceResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        if payload.delta == 0 {
            return Ok(PanelUserBalanceResponse::failure(fa("api_users.zero_amount")));
        }
        let balance =
            ops::adjust_balance(state, &actor, payload.user_id, payload.delta, payload.notify).await?;
        let Some(balance) = balance else {
            return Ok(PanelUserBalanceResponse::failure(fa("api_users.not_found")));
        };
        Ok(PanelUserBalanceResponse {
            balance: Some(balance),
            message: Some(fa("api_users.balance_updated").into()),
            ..PanelUserBalanceResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn wallet_history(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelUserWalletHistoryRequest>,
) -> ApiResult<Json<PanelUserWalletHistoryResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let (rows, total) = wallet_ledger::list_for_user(
            &state.app.db,
            payload.user_id,
            payload.page,
            payload.limit,
            LedgerKind::parse(Some(payload.kind.as_str())),
        )
        .await?;
        Ok(PanelUserWalletHistoryResponse {
            entries: rows
                .into_iter()
                .map(|row| PanelUserWalletEntryRow {
                    id: row.id,
                    delta: row.delta,
                    balance_before: row.balance_after.map(|after| after - row.delta),
                    balance_after: row.balance_after,
                    reason: row.reason,
                    ref_type: row.ref_type,
                    ref_id: row.ref_id,
                    actor_id: row.actor_id,
                    created_at: row.created_at,
                })
                .collect(),
            meta: page_meta(total, payload.page, payload.limit),
            ..PanelUserWalletHistoryResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn set_block(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelUserBlockRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        let ok = ops::set_user_block(state, &actor, payload.user_id, payload.blocked, payload.notify).await?;
        if !ok {
            return Ok(ActionResponse::failure(fa("api_users.not_found")));
        }
        let message = if payload.blocked {
            fa("api_users.blocked")
        } else {
            fa("api_users.unblocked")
        };
        Ok(ActionResponse {
            message: Some(message.into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn set_phone(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelUserPhoneRequest>,
) -> ApiResult<Json<PanelUserPhoneResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        let raw = payload.phone.trim();
        let phone = if raw.is_empty() {
            None
        } else {
            normalise_phone_number(Some(raw))
        };
        if !raw.is_empty() && phone.is_none() {
            return Ok(PanelUserPhoneResponse::failure(fa("api_users.bad_phone")));
        }
        if !ops::set_user_phone(state, &actor, payload.user_id, phone.as_deref()).await? {
            return Ok(PanelUserPhoneResponse::failure(fa("api_users.not_found")));
        }
        let message = if phone.is_some() {
            fa("api_users.phone_saved")
        } else {
            fa("api_users.phone_deleted")
        };
        Ok(PanelUserPhoneResponse {
            number: phone,
            message: Some(message.into()),
            ..PanelUserPhoneResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn send_message(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelUserMessageRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor| async move {
        ops::send_user_message(state, &actor, payload.user_id, payload.text.trim()).await;
        Ok(ActionResponse {
            message: Some(fa("api_users.message_sent").into()),
            ..ActionResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn transfer_target(state: &ApiState, user_id: i64, panel_code: i64) -> Result<Panels, TransferError> {
    let user = queries::get_user(state, user_id)
        .await
        .map_err(|err| TransferError::Internal(err.into()))?;
    if user.is_none() {
        return Err(TransferError::Refused(fa("api_users.not_found").into()));
    }
    queries::get_panel(state, panel_code)
        .await
        .map_err(|err| TransferError::Internal(err.into()))?
        .ok_or_else(|| TransferError::Refused(fa("api_common.panel_code_not_found").into()))
}

async fn transfer_admins(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransferAdminsRequest>,
) -> ApiResult<Json<PanelTransferAdminsResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let outcome = async {
            let panel = transfer_target(state, payload.user_id, payload.panel_code).await?;
            admin_transfer::list_transfer_admins(state, &panel, payload.user_id).await
        }
        .await;
        let (current, admins) = match outcome {
            Ok(found) => found,
            Err(TransferError::Refused(message)) => {
                return Ok(PanelTransferAdminsResponse::failure(message));
            }
            Err(TransferError::Internal(err)) => return Err(err),
        };
        Ok(PanelTransferAdminsResponse {
            current_admin: Some(current),
            admins: admins
                .into_iter()
                .map(|item| PanelTransferAdminRow {
                    username: item.username,
                    total_users: item.total_users,
                    status: Some(item.status).filter(|status| !status.is_empty()),
                    note: item.note,
                    suggested: item.suggested,
                })
                .collect(),
            ..PanelTransferAdminsResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn transfer_preview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransferPreviewRequest>,
) -> ApiResult<Json<PanelTransferPreviewResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let outcome = async {
            let panel = transfer_target(state, payload.user_id, payload.panel_code).await?;
            admin_transfer::build_preview(
                state,
                &panel,
                payload.user_id,
                &payload.source_admin,
                Some(payload.target_admin.as_str()),
            )
            .await
        }
        .await;
        let preview = match outcome {
            Ok(preview) => preview,
            Err(TransferError::Refused(message)) => {
                return Ok(PanelTransferPreviewResponse::failure(message));
            }
            Err(TransferError::Internal(err)) => return Err(err),
        };
        Ok(PanelTransferPreviewResponse {
            target_admin: Some(preview.target_admin),
            total_users: preview.total_users,
            status_counts: preview.status_counts.into_iter().collect::<IndexMap<_, _>>(),
            active_users: preview.active_users,
            will_create: preview.will_create,
            already_linked: preview.already_linked,
            conflicts: preview
                .conflicts
                .into_iter()
                .map(|(username, owner_id)| PanelTransferConflictRow { username, owner_id })
                .collect(),
            conflicts_total: preview.conflicts_total,
            unlimited_total: preview.unlimited_total,
            unlimited: preview
                .unlimited
                .into_iter()
                .map(|(username, reason)| PanelTransferUnlimitedRow { username, reason })
                .collect(),
            active_used_traffic: preview.active_used_traffic,
            active_data_limit: preview.active_data_limit,
            ..PanelTransferPreviewResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn transfer_start(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransferStartRequest>,
) -> ApiResult<Json<PanelTransferStartResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |actor: PanelActor| async move {
        let outcome = async {
            let panel = transfer_target(state, payload.user_id, payload.panel_code).await?;
            admin_transfer::start_transfer(
                state,
                &panel,
                payload.user_id,
                &payload.source_admin,
                Some(payload.target_admin.as_str()),
                actor.user_id,
                payload.notify,
            )
            .await
        }
        .await;
        let job = match outcome {
            Ok(job) => job,
            Err(TransferError::Refused(message)) => {
                return Ok(PanelTransferStartResponse::failure(message));
            }
            Err(TransferError::Internal(err)) => return Err(err),
        };
        audit_record(
            state,
            &actor,
            "user.transfer_panel_admin",
            Some("user"),
            Some(payload.user_id.to_string()),
            detail(vec![
                ("job_id", serde_json::json!(job.id)),
                ("panel_code", serde_json::json!(payload.panel_code)),
                ("source_admin", serde_json::json!(job.source_admin)),
                ("target_admin", serde_json::json!(job.target_admin)),
            ]),
        )
        .await;
        Ok(PanelTransferStartResponse {
            job_id: Some(job.id),
            message: Some(fa("api_admin_transfer.started").into()),
            ..PanelTransferStartResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}

async fn transfer_status(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelTransferStatusRequest>,
) -> ApiResult<Json<PanelTransferStatusResponse>> {
    let state = &state;
    let result = panel::run(state, &caller, &payload.auth, |_| async move {
        let Some(job) = admin_transfer::get_job(&payload.job_id) else {
            return Ok(PanelTransferStatusResponse::failure(fa(
                "api_admin_transfer.not_found",
            )));
        };
        let finished = job.state != "running";
        Ok(PanelTransferStatusResponse {
            state: job.state,
            phase: job.phase,
            total: job.total,
            processed: job.processed,
            skipped_inactive: job.skipped_inactive,
            remaining_active_on_source: job.remaining_active_on_source,
            counts: job.counts.into_iter().collect(),
            source_admin: Some(job.source_admin),
            target_admin: Some(job.target_admin),
            panel_name: Some(job.panel_name),
            job_error: job.error,
            rows: if finished {
                job.rows
                    .into_iter()
                    .map(|row| PanelTransferResultRow {
                        username: row.username,
                        panel_user_id: row.panel_user_id,
                        result: row.result,
                        reason: row.reason,
                        service_code: row.service_code,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            ..PanelTransferStatusResponse::default()
        })
    })
    .await?;
    Ok(Json(result))
}
