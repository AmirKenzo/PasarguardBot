use std::sync::LazyLock;
use std::time::Duration;

use pgb_core::i18n::tr;
use regex::{Captures, Regex};
use serde_json::{Map, Value};

const IP_API_FIELDS: &str = "status,message,country,countryCode,region,regionName,city,zip,lat,lon,timezone,isp,org,as,asname,query,reverse,mobile,proxy,hosting";

static IPV4_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^(\d{1,3}\.){3}\d{1,3}$").ok());
static IPV6_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}$|^::1$|^::$").ok());
static DOMAIN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([a-zA-Z0-9]([a-zA-Z0-9\-]{0,61}[a-zA-Z0-9])?\.)+[a-zA-Z]{2,}$").ok());
static WIN_AVG_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"Average\s*=\s*(\d+)ms").ok());
static WIN_MIN_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"Minimum\s*=\s*(\d+)ms").ok());
static WIN_MAX_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"Maximum\s*=\s*(\d+)ms").ok());
static UNIX_RTT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"min/avg/max[^=]*=\s*([\d.]+)/([\d.]+)/([\d.]+)").ok());

fn is_match(pattern: &Option<Regex>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|re| re.is_match(text))
}

fn captures<'t>(pattern: &Option<Regex>, text: &'t str) -> Option<Captures<'t>> {
    pattern.as_ref().and_then(|re| re.captures(text))
}

pub fn is_valid_ip(ip: &str) -> bool {
    is_match(&IPV4_RE, ip) || is_match(&IPV6_RE, ip)
}

pub fn is_valid_domain(domain: &str) -> bool {
    is_match(&DOMAIN_RE, domain)
}

pub async fn get_ip_info(ip_or_domain: &str) -> (Option<Map<String, Value>>, Option<String>) {
    let url = format!("http://ip-api.com/json/{ip_or_domain}?fields={IP_API_FIELDS}");
    let request = async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        client.get(&url).send().await?.json::<Value>().await
    };
    let data = match request.await {
        Ok(data) => data,
        Err(err) => return (None, Some(err.to_string())),
    };
    let Value::Object(data) = data else {
        return (None, Some("'list' object has no attribute 'get'".to_string()));
    };
    if data.get("status").and_then(Value::as_str) == Some("fail") {
        let message = match data.get("message") {
            Some(Value::String(message)) => message.clone(),
            Some(other) => crate::payments::support::py_str(other),
            None => tr("ping.info_failed", &[]),
        };
        return (None, Some(message));
    }
    (Some(data), None)
}

fn ping_command(ip: &str, count: u32) -> std::process::Command {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("ping");
        command.args(["-n", &count.to_string(), "-w", "3000", ip]);
        command
    } else {
        let mut command = std::process::Command::new("ping");
        command.args(["-c", &count.to_string(), "-W", "3", ip]);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command
}

fn ping_times(avg: &str, min: &str, max: &str) -> String {
    tr("ping.times", &[("avg", &avg), ("min", &min), ("max", &max)])
}

fn ping_summary(output: &str) -> String {
    if cfg!(windows) {
        if let Some(avg) = captures(&WIN_AVG_RE, output) {
            let min = captures(&WIN_MIN_RE, output).map_or("N/A".to_string(), |m| m[1].to_string());
            let max = captures(&WIN_MAX_RE, output).map_or("N/A".to_string(), |m| m[1].to_string());
            return ping_times(&avg[1], &min, &max);
        }
    } else if let Some(rtt) = captures(&UNIX_RTT_RE, output) {
        return ping_times(&rtt[2], &rtt[1], &rtt[3]);
    }
    tr("ping.ok", &[])
}

pub async fn ping_ip(ip: &str) -> (bool, String) {
    let mut command = ping_command(ip, 4);
    let task = tokio::task::spawn_blocking(move || command.output());
    match tokio::time::timeout(Duration::from_secs(15), task).await {
        Err(_) => (false, tr("ping.timeout", &[])),
        Ok(Err(err)) => (false, tr("ping.error", &[("error", &err)])),
        Ok(Ok(Err(err))) => (false, tr("ping.error", &[("error", &err)])),
        Ok(Ok(Ok(output))) => {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                (true, ping_summary(&text))
            } else {
                (false, tr("ping.unreachable", &[]))
            }
        }
    }
}
