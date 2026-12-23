use serde_json::Value;

pub mod accounts;
pub mod addons;
pub mod admin_tools;
pub mod billing;
pub mod expiry_reminder;
pub mod import_existing;
pub mod ledger;
pub mod logging;
pub mod low_balance;
pub mod manage;
pub mod notify;
pub mod panel_sync;
pub mod plan_changes;
pub mod plan_rules;
pub mod plan_validation;
pub mod pricing;
pub mod purchase_quote;
pub mod renewal;
pub mod runway;
pub mod usage_cap;
pub mod usage_meter;

pub(crate) fn json_truthy(value: Option<&Value>) -> bool {
    value.is_some_and(pgb_domain::db::json_truthy)
}

pub(crate) fn json_to_int(value: &Value) -> anyhow::Result<i64> {
    match value {
        Value::Bool(flag) => Ok(i64::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(int) => Ok(int),
            None => {
                let float = number.as_f64().unwrap_or(f64::NAN);
                anyhow::ensure!(float.is_finite(), "cannot convert float {float} to integer");
                Ok(float.trunc() as i64)
            }
        },
        Value::String(text) => text
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid literal for int() with base 10: {text:?}")),
        other => anyhow::bail!("int() argument must be a string or a number, not {other}"),
    }
}

pub(crate) fn json_to_float(value: &Value) -> anyhow::Result<f64> {
    match value {
        Value::Bool(flag) => Ok(f64::from(u8::from(*flag))),
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0)),
        Value::String(text) => text
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("could not convert string to float: {text:?}")),
        other => anyhow::bail!("float() argument must be a string or a real number, not {other}"),
    }
}
