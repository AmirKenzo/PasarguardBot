use pgb_core::i18n::fa;
use std::time::Duration;

use axum::extract::State;
use chrono::{Local, TimeZone};
use pgb_core::db::Dialect;
use pgb_domain::db::fetch_models;
use pgb_domain::models::Panels;
use pgb_domain::pyfmt::{fmt_g, py_round_ndigits};
use pgb_services::backups;
use pgb_services::panels::bulk_increase::{ALL_PANELS, resolve_bulk_panels, run_bulk_increase};
use serde_json::{Value, json};

use crate::auth::panel::{self, PanelActor};
use crate::error::ApiResult;
use crate::extract::{Body, Caller};
use crate::models::panel::common::{ActionResponse, PanelRequest};
use crate::models::panel::tools::{
    PanelBulkIncreaseRequest, PanelPanelOption, PanelScheduledJob, PanelSystemMetrics, PanelToolsResponse,
    PanelVersions,
};
use crate::panel_ops::finance::audit;
use crate::response::{Failure, Json};
use crate::routing::Router;
use crate::state::ApiState;

pub fn router() -> Router {
    Router::new()
        .post("/panel/tools", tools_overview)
        .post("/panel/tools/backup/send", backup_send)
        .post("/panel/tools/backup/send-to-me", backup_send_to_admin)
        .post("/panel/tools/bulk-increase", bulk_increase)
}

async fn cpu_times() -> Option<(u64, u64)> {
    let stat = tokio::fs::read_to_string("/proc/stat").await.ok()?;
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|value| value.parse().ok())
        .collect();
    let idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
    let total = values.iter().take(8).sum();
    Some((idle, total))
}

async fn cpu_percent() -> f64 {
    let Some((idle_a, total_a)) = cpu_times().await else {
        return 0.0;
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let Some((idle_b, total_b)) = cpu_times().await else {
        return 0.0;
    };
    let total = total_b.saturating_sub(total_a);
    if total == 0 {
        return 0.0;
    }
    let busy = total.saturating_sub(idle_b.saturating_sub(idle_a));
    busy as f64 / total as f64 * 100.0
}

async fn memory() -> Option<(f64, i64, i64)> {
    let info = tokio::fs::read_to_string("/proc/meminfo").await.ok()?;
    let field = |name: &str| {
        info.lines()
            .find(|line| line.starts_with(name))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse::<i64>().ok())
            .map(|kib| kib * 1024)
    };
    let total = field("MemTotal:")?;
    let free = field("MemFree:").unwrap_or(0);
    let available = field("MemAvailable:").unwrap_or(free);
    let buffers = field("Buffers:").unwrap_or(0);
    let cached = field("Cached:").unwrap_or(0) + field("SReclaimable:").unwrap_or(0);
    let mut used = total - free - buffers - cached;
    if used < 0 {
        used = total - free;
    }
    let percent = if total > 0 {
        (total - available) as f64 / total as f64 * 100.0
    } else {
        0.0
    };
    Some((percent, used, total))
}

#[cfg(unix)]
fn disk_usage(path: &str) -> Option<(i64, i64)> {
    let stat = rustix::fs::statvfs(path).ok()?;
    let fragment = stat.f_frsize as i64;
    let total = stat.f_blocks as i64 * fragment;
    let free = stat.f_bfree as i64 * fragment;
    Some((total - free, total))
}

#[cfg(not(unix))]
fn disk_usage(_: &str) -> Option<(i64, i64)> {
    None
}

fn platform_name() -> String {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "Darwin",
        other => other,
    };
    if release.is_empty() {
        format!("{os}-{}", std::env::consts::ARCH)
    } else {
        format!("{os}-{release}-{}", std::env::consts::ARCH)
    }
}

async fn system_metrics() -> PanelSystemMetrics {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get() as i64);
    let cpu = cpu_percent().await;
    let (ram_percent, ram_used, ram_total) = memory().await.unwrap_or_default();
    let (disk_used, disk_total) = disk_usage("/").unwrap_or_default();
    let disk_percent = if disk_total > 0 {
        disk_used as f64 / disk_total as f64 * 100.0
    } else {
        0.0
    };
    PanelSystemMetrics {
        cpu_percent: py_round_ndigits(cpu, 1),
        cpu_cores: cores,
        ram_percent: py_round_ndigits(ram_percent, 1),
        ram_used,
        ram_total,
        disk_percent: py_round_ndigits(disk_percent, 1),
        disk_used,
        disk_total,
        python: None,
        platform: Some(platform_name()),
    }
}

fn app_version(_state: &ApiState) -> Option<String> {
    Some(pgb_core::APP_VERSION.to_string())
}

fn iso_local(epoch: f64) -> Option<String> {
    let seconds = epoch.floor() as i64;
    let micros = ((epoch - epoch.floor()) * 1_000_000.0).round() as u32;
    let moment = Local
        .timestamp_opt(seconds, micros.min(999_999) * 1000)
        .single()?;
    Some(if micros == 0 {
        moment.format("%Y-%m-%dT%H:%M:%S%:z").to_string()
    } else {
        moment.format("%Y-%m-%dT%H:%M:%S%.6f%:z").to_string()
    })
}

async fn scheduled_jobs(state: &ApiState) -> anyhow::Result<Vec<PanelScheduledJob>> {
    let Some(mut redis) = state.app.redis.get().await else {
        return Ok(Vec::new());
    };
    let entries: Vec<(String, String)> = redis::cmd("HGETALL")
        .arg(state.app.redis.key("rust_jobs"))
        .query_async(&mut redis)
        .await?;
    let mut jobs: Vec<(f64, PanelScheduledJob)> = entries
        .into_iter()
        .map(|(id, raw)| {
            let data: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let epoch = |key: &str| data.get(key).and_then(Value::as_f64);
            let next = epoch("next_run");
            (
                next.unwrap_or(f64::MAX),
                PanelScheduledJob {
                    id,
                    last_run: epoch("last_run").and_then(iso_local),
                    next_run: next.and_then(iso_local),
                },
            )
        })
        .collect();
    jobs.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(jobs.into_iter().map(|(_, job)| job).collect())
}

async fn tools_overview(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<PanelToolsResponse>> {
    let api = &state;
    panel::run(&state, &caller, &payload, |_| async move {
        let db = &api.app.db;
        let panels = async {
            let mut conn = db.pool().acquire().await?;
            fetch_models::<Panels>(db, &mut conn, "ORDER BY code", vec![]).await
        };
        let (metrics, panels) = tokio::join!(system_metrics(), panels);
        let panels = panels?;
        let jobs = match scheduled_jobs(api).await {
            Ok(jobs) => jobs,
            Err(err) => {
                tracing::debug!("panel: could not read scheduler jobs: {err}");
                Vec::new()
            }
        };
        Ok(PanelToolsResponse {
            metrics,
            versions: PanelVersions {
                app: app_version(api),
                telethon: None,
                telethon_layer: Some(grammers_tl_types::LAYER.to_string()),
                fastapi: None,
                pasarguard: None,
                database: Some(db.dialect().name().to_string()),
            },
            jobs,
            panels: panels
                .into_iter()
                .map(|panel| PanelPanelOption {
                    code: panel.code,
                    name: panel.name,
                })
                .collect(),
            backup_supported: db.dialect() == Dialect::MySql,
            ..PanelToolsResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn backup_send(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let api = &state;
    panel::run(&state, &caller, &payload, |actor| async move {
        let result = backups::run_backup_and_send(api.ctx(), "panel").await?;
        audit(
            &api.app.db,
            &actor,
            "backup_send",
            Some("backup"),
            None,
            Some(json!({ "ok": result.ok, "message": result.message })),
        )
        .await;
        if !result.ok {
            return Ok(ActionResponse::failure(result.message));
        }
        Ok(ActionResponse {
            message: Some(fa("api_tools.backup_sent_to_channel").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn backup_send_to_admin(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let api = &state;
    panel::run(&state, &caller, &payload, |actor| async move {
        let file = match backups::send_backup_to(api.ctx(), actor.user_id).await {
            Ok(file) => file,
            Err(err) => {
                tracing::error!("panel: backup delivery failed: {err:#}");
                return Ok(ActionResponse::failure(fa("api_tools.backup_failed")));
            }
        };
        audit(
            &api.app.db,
            &actor,
            "backup_send_admin",
            Some("backup"),
            None,
            Some(json!({ "file": file })),
        )
        .await;
        Ok(ActionResponse {
            message: Some(fa("api_tools.backup_sent_to_chat").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}

async fn run_bulk_in_background(
    state: ApiState,
    actor: PanelActor,
    panels: Vec<Panels>,
    volume: Option<String>,
    days: Option<String>,
    label: String,
) {
    let result = run_bulk_increase(
        state.ctx(),
        &panels,
        volume.as_deref(),
        days.as_deref(),
        &label,
        Some(actor.user_id),
    )
    .await;
    let (action, detail) = match result {
        Ok((bulk, _)) => (
            "bulk_increase_done",
            json!({
                "panels": label,
                "volume": volume,
                "days": days,
                "success": bulk.success,
                "failed": bulk.failed,
                "skipped": bulk.skipped,
            }),
        ),
        Err(err) => {
            tracing::error!("panel: bulk increase failed: {err:#}");
            let error: String = err.to_string().chars().take(300).collect();
            (
                "bulk_increase_failed",
                json!({"panels": label, "volume": volume, "days": days, "error": error}),
            )
        }
    };
    audit(
        &state.app.db,
        &actor,
        action,
        Some("bulk_increase"),
        None,
        Some(detail),
    )
    .await;
}

async fn bulk_increase(
    State(state): State<ApiState>,
    caller: Caller,
    Body(payload): Body<PanelBulkIncreaseRequest>,
) -> ApiResult<Json<ActionResponse>> {
    let api = &state;
    let request = &payload;
    panel::run(&state, &caller, &payload.auth, |actor| async move {
        if !request.confirm {
            return Ok(ActionResponse::failure(fa("api_tools.confirm_required")));
        }
        if request.volume_gb.is_none() && request.days.is_none() {
            return Ok(ActionResponse::failure(fa("api_tools.volume_or_time_required")));
        }
        let panel_code = if request.panel == ALL_PANELS {
            ALL_PANELS.to_string()
        } else {
            pgb_domain::pyfmt::py_strip(&request.panel).to_string()
        };
        if panel_code != ALL_PANELS
            && (panel_code.is_empty() || !panel_code.chars().all(|ch| ch.is_ascii_digit()))
        {
            return Ok(ActionResponse::failure(fa("api_tools.bad_panel_code")));
        }
        let target_panels = resolve_bulk_panels(api.ctx(), &panel_code).await?;
        let Some(first) = target_panels.first() else {
            return Ok(ActionResponse::failure(fa("api_tools.no_panels")));
        };
        let volume = request.volume_gb.map(fmt_g);
        let days = request.days.map(|days| days.to_string());
        let label = if panel_code == ALL_PANELS {
            ALL_PANELS.to_string()
        } else {
            first.name.clone()
        };
        audit(
            &api.app.db,
            &actor,
            "bulk_increase_start",
            Some("bulk_increase"),
            None,
            Some(json!({"panels": label, "volume": volume, "days": days})),
        )
        .await;
        tokio::spawn(run_bulk_in_background(
            api.clone(),
            actor,
            target_panels,
            volume,
            days,
            label,
        ));
        Ok(ActionResponse {
            message: Some(fa("api_tools.bulk_started").into()),
            ..ActionResponse::default()
        })
    })
    .await
    .map(Json)
}
