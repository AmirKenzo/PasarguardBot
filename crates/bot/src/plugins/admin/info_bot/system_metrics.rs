use std::time::Duration;

use pgb_domain::pyfmt::py_round_ndigits;
use serde_json::{Map, Value, json};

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

async fn disk_usage() -> Option<(i64, i64)> {
    let output = tokio::task::spawn_blocking(|| std::process::Command::new("df").args(["-kP", "/"]).output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().nth(1)?;
    let fields: Vec<&str> = line.split_whitespace().collect();
    let total = fields.get(1)?.parse::<i64>().ok()? * 1024;
    let used = fields.get(2)?.parse::<i64>().ok()? * 1024;
    Some((used, total))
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

pub fn runtime_version() -> String {
    env!("CARGO_PKG_RUST_VERSION").to_string()
}

pub async fn collect_system_metrics() -> Map<String, Value> {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get() as i64);
    let cpu = cpu_percent().await;
    let (ram_percent, ram_used, ram_total) = memory().await.unwrap_or_default();
    let (disk_used, disk_total) = disk_usage().await.unwrap_or_default();
    let disk_percent = if disk_total > 0 {
        disk_used as f64 / disk_total as f64 * 100.0
    } else {
        0.0
    };
    let value = json!({
        "cpu_percent": py_round_ndigits(cpu, 1),
        "cpu_cores": cores,
        "ram_percent": py_round_ndigits(ram_percent, 1),
        "ram_used": ram_used,
        "ram_total": ram_total,
        "disk_percent": py_round_ndigits(disk_percent, 1),
        "disk_used": disk_used,
        "disk_total": disk_total,
        "platform": platform_name(),
        "python": runtime_version(),
    });
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}
