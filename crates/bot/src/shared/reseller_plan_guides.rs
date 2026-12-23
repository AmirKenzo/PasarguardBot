use pgb_core::Db;
use pgb_core::i18n::tr;
use pgb_domain::format::conversions::ascii_digit;
use pgb_domain::format::{DateInput, PyNum, format_size, timestamp_to_persian_expiry};
use pgb_domain::models::{ResellerAccount, ResellerPlan};
use pgb_domain::pyfmt::{fmt_int_commas, py_int, py_strip};
use pgb_domain::repo::settings;
use pgb_services::reseller::addons::{AddonQuote, addon_max_quantity};
use pgb_services::reseller::plan_rules::{
    ADDON_DAYS, ADDON_USERS, ADDON_VOLUME, FIXED, HOURLY, Need, PER_GB, PER_TB, UNLIMITED, USAGE,
    addon_price, plan_features, rule_for,
};
use pgb_services::reseller::pricing::calculate_purchase_price;
use serde_json::{Map, Value};

use crate::keyboards::registry::static_text;

pub const CREATABLE_MODES: [&str; 4] = [FIXED, UNLIMITED, USAGE, HOURLY];

const MODE_NAMES: [(&str, &str); 6] = [
    (FIXED, "reseller_guide.mode_fixed"),
    (UNLIMITED, "reseller_guide.mode_unlimited"),
    (USAGE, "reseller_guide.mode_usage"),
    (HOURLY, "reseller_guide.mode_hourly"),
    (PER_GB, "reseller_guide.mode_per_gb"),
    (PER_TB, "reseller_guide.mode_per_tb"),
];
const MODE_SHORT_NAMES: [(&str, &str); 6] = [
    (FIXED, "reseller_guide.mode_fixed"),
    (UNLIMITED, "format.unlimited"),
    (USAGE, "reseller_guide.short_usage"),
    (HOURLY, "reseller_guide.short_hourly"),
    (PER_GB, "reseller_guide.unit_gb"),
    (PER_TB, "reseller_guide.short_tb"),
];
pub const MODE_ICONS: [(&str, &str); 4] = [(FIXED, "📦"), (UNLIMITED, "♾"), (USAGE, "📊"), (HOURLY, "⏱")];

const ADDON_NAMES: [(&str, &str); 3] = [
    (ADDON_DAYS, "reseller_guide.addon_days"),
    (ADDON_VOLUME, "reseller_guide.addon_volume"),
    (ADDON_USERS, "reseller_guide.addon_users"),
];
const ADDON_UNITS: [(&str, &str); 3] = [
    (ADDON_DAYS, "reseller_guide.unit_day"),
    (ADDON_VOLUME, "reseller_guide.unit_gb"),
    (ADDON_USERS, "reseller_guide.unit_user"),
];
pub const ADDON_TOKENS: [(&str, &str); 3] = [("d", ADDON_DAYS), ("v", ADDON_VOLUME), ("u", ADDON_USERS)];
pub const ADDON_PRESETS: [(&str, [i64; 6]); 3] = [
    (ADDON_DAYS, [7, 15, 30, 60, 90, 180]),
    (ADDON_VOLUME, [10, 25, 50, 100, 200, 500]),
    (ADDON_USERS, [5, 10, 20, 30, 50, 100]),
];

pub const ADDON_PRICE_FIELDS: [(&str, &str); 3] = [
    (ADDON_DAYS, "addon_day_price"),
    (ADDON_VOLUME, "addon_gb_price"),
    (ADDON_USERS, "addon_user_price"),
];

pub const DEFAULT_GRACE_DAYS: i64 = 7;

fn lookup<'a, V: Copy>(table: &'a [(&'a str, V)], key: &str) -> Option<V> {
    table
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| *value)
}

pub fn setup_fee_label() -> &'static str {
    static_text("reseller_guide.setup_fee")
}

pub fn mode_icon(mode: &str) -> Option<&'static str> {
    lookup(&MODE_ICONS, mode)
}

pub fn addon_name(addon: &str) -> Option<&'static str> {
    lookup(&ADDON_NAMES, addon).map(static_text)
}

pub fn addon_unit(addon: &str) -> Option<&'static str> {
    lookup(&ADDON_UNITS, addon).map(static_text)
}

pub fn addon_for_token(token: &str) -> Option<&'static str> {
    lookup(&ADDON_TOKENS, token)
}

pub fn addon_token_of(addon: &str) -> Option<&'static str> {
    ADDON_TOKENS
        .iter()
        .find(|(_, name)| *name == addon)
        .map(|(token, _)| *token)
}

pub fn addon_presets(addon: &str) -> Option<[i64; 6]> {
    lookup(&ADDON_PRESETS, addon)
}

pub fn addon_price_field(addon: &str) -> Option<&'static str> {
    lookup(&ADDON_PRICE_FIELDS, addon)
}

fn mode_or_dash(mode: Option<&str>) -> String {
    match mode {
        Some(mode) if !mode.is_empty() => mode.to_string(),
        _ => "—".to_string(),
    }
}

pub fn mode_name(mode: Option<&str>) -> String {
    lookup(&MODE_NAMES, mode.unwrap_or_default())
        .map(|key| tr(key, &[]))
        .unwrap_or_else(|| mode_or_dash(mode))
}

pub fn mode_short_name(mode: Option<&str>) -> String {
    lookup(&MODE_SHORT_NAMES, mode.unwrap_or_default())
        .map(|key| tr(key, &[]))
        .unwrap_or_else(|| mode_or_dash(mode))
}

fn is_legacy(mode: Option<&str>) -> bool {
    mode.is_some_and(|mode| lookup(&MODE_NAMES, mode).is_some() && !CREATABLE_MODES.contains(&mode))
}

pub fn admin_mode_name(mode: Option<&str>) -> String {
    let suffix = if is_legacy(mode) {
        static_text("reseller_guide.legacy_suffix")
    } else {
        ""
    };
    format!("{}{suffix}", mode_name(mode))
}

pub fn admin_mode_short_name(mode: Option<&str>) -> String {
    let suffix = if is_legacy(mode) {
        static_text("reseller_guide.legacy_suffix")
    } else {
        ""
    };
    format!("{}{suffix}", mode_short_name(mode))
}

fn is_payg(mode: &str) -> bool {
    mode == USAGE || mode == HOURLY
}

pub fn setup_fee(plan: Option<&ResellerPlan>) -> i64 {
    match plan {
        Some(plan) if is_payg(&plan.pricing_mode) => calculate_purchase_price(plan, None).max(0),
        _ => 0,
    }
}

pub fn toman(value: i64) -> String {
    tr("plan_buttons.price_toman", &[("price", &fmt_int_commas(value))])
}

fn toman_f(value: f64) -> String {
    toman(py_int(value))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuideContext {
    pub grace_days: i64,
    pub min_wallet: i64,
}

impl Default for GuideContext {
    fn default() -> Self {
        Self {
            grace_days: DEFAULT_GRACE_DAYS,
            min_wallet: 0,
        }
    }
}

pub async fn load_guide_context(db: &Db) -> GuideContext {
    let Some(settings) = settings::get_settings(db).await else {
        return GuideContext::default();
    };
    let grace = settings
        .get_i64("reseller_grace_days")
        .filter(|days| *days != 0)
        .unwrap_or(DEFAULT_GRACE_DAYS);
    let min_wallet = settings.get_i64("reseller_min_wallet_balance").unwrap_or(0);
    GuideContext {
        grace_days: grace.max(1),
        min_wallet: min_wallet.max(0),
    }
}

fn auto_expiry_lines(ctx: &GuideContext) -> Vec<String> {
    vec![
        tr("reseller_guide.expiry_disables", &[]),
        tr("reseller_guide.expiry_deletes", &[("days", &ctx.grace_days)]),
    ]
}

fn auto_wallet_lines(ctx: &GuideContext, what: &str) -> Vec<String> {
    let min_line = if ctx.min_wallet != 0 {
        tr("reseller_guide.min_wallet", &[("amount", &toman(ctx.min_wallet))])
    } else {
        tr("reseller_guide.no_min_wallet", &[])
    };
    vec![
        min_line,
        tr("reseller_guide.charged_every_minute", &[("what", &what)]),
        tr("reseller_guide.suspended_when_empty", &[]),
    ]
}

fn lines(items: &[&str]) -> Vec<String> {
    items.iter().map(|key| tr(key, &[])).collect()
}

pub fn admin_type_guide(mode: &str, ctx: &GuideContext) -> String {
    let title = tr("reseller_guide.title", &[("mode", &admin_mode_name(Some(mode)))]);
    let sections: Vec<(&str, Vec<String>)> = match mode {
        FIXED => vec![
            (
                "reseller_guide.what_header",
                lines(&["reseller_guide.fixed_what"]),
            ),
            (
                "reseller_guide.fields_header",
                lines(&[
                    "reseller_guide.field_price",
                    "reseller_guide.field_volume",
                    "reseller_guide.field_max_users",
                    "reseller_guide.field_duration",
                    "reseller_guide.fixed_addons",
                ]),
            ),
            (
                "reseller_guide.buyer_header",
                lines(&[
                    "reseller_guide.fixed_renewal",
                    "reseller_guide.fixed_addon_use",
                    "reseller_guide.fixed_discount",
                ]),
            ),
            ("reseller_guide.auto_header", auto_expiry_lines(ctx)),
            (
                "reseller_guide.notes_header",
                lines(&[
                    "reseller_guide.note_price_next",
                    "reseller_guide.note_hidden_plan",
                ]),
            ),
        ],
        UNLIMITED => vec![
            (
                "reseller_guide.what_header",
                lines(&["reseller_guide.unlimited_what"]),
            ),
            (
                "reseller_guide.fields_header",
                lines(&[
                    "reseller_guide.field_price",
                    "reseller_guide.field_max_users",
                    "reseller_guide.field_duration",
                    "reseller_guide.unlimited_addons",
                ]),
            ),
            (
                "reseller_guide.buyer_header",
                lines(&[
                    "reseller_guide.unlimited_renewal",
                    "reseller_guide.unlimited_addon_use",
                    "reseller_guide.unlimited_discount",
                ]),
            ),
            ("reseller_guide.auto_header", auto_expiry_lines(ctx)),
            (
                "reseller_guide.notes_header",
                lines(&["reseller_guide.note_no_volume", "reseller_guide.note_price_next"]),
            ),
        ],
        USAGE => vec![
            (
                "reseller_guide.what_header",
                lines(&["reseller_guide.usage_what"]),
            ),
            (
                "reseller_guide.fields_header",
                lines(&[
                    "reseller_guide.field_gb_price",
                    "reseller_guide.field_traffic_cap",
                    "reseller_guide.field_max_users",
                    "reseller_guide.field_user_price",
                ]),
            ),
            (
                "reseller_guide.buyer_header",
                lines(&[
                    "reseller_guide.usage_own_cap",
                    "reseller_guide.usage_report",
                    "reseller_guide.usage_pause",
                    "reseller_guide.buy_extra_users",
                ]),
            ),
            ("reseller_guide.auto_header", {
                let mut items = auto_wallet_lines(ctx, &tr("reseller_guide.charged_volume", &[]));
                items.push(tr("reseller_guide.usage_cap_reached", &[]));
                items
            }),
            (
                "reseller_guide.notes_header",
                lines(&[
                    "reseller_guide.note_gb_price_now",
                    "reseller_guide.note_no_duration",
                ]),
            ),
        ],
        HOURLY => vec![
            (
                "reseller_guide.what_header",
                lines(&["reseller_guide.hourly_what"]),
            ),
            (
                "reseller_guide.fields_header",
                lines(&[
                    "reseller_guide.field_hour_price",
                    "reseller_guide.field_traffic_cap",
                    "reseller_guide.field_max_users",
                    "reseller_guide.field_user_price",
                ]),
            ),
            (
                "reseller_guide.buyer_header",
                lines(&[
                    "reseller_guide.hourly_pause",
                    "reseller_guide.hourly_report",
                    "reseller_guide.buy_extra_users",
                ]),
            ),
            (
                "reseller_guide.auto_header",
                auto_wallet_lines(ctx, &tr("reseller_guide.charged_time", &[])),
            ),
            (
                "reseller_guide.notes_header",
                lines(&[
                    "reseller_guide.note_hour_price_now",
                    "reseller_guide.note_no_setup_fee",
                ]),
            ),
        ],
        _ => vec![(
            "reseller_guide.what_header",
            lines(&["reseller_guide.legacy_what"]),
        )],
    };
    let mut parts = vec![title];
    for (header, items) in sections {
        let mut block = vec![tr(header, &[])];
        block.extend(items);
        parts.push(block.join("\n"));
    }
    parts.join("\n\n")
}

pub fn admin_guide_summary(plan: &ResellerPlan) -> &'static str {
    static_text(match plan.pricing_mode.as_str() {
        FIXED => "reseller_guide.summary_fixed",
        UNLIMITED => "reseller_guide.summary_unlimited",
        USAGE => "reseller_guide.summary_usage",
        HOURLY => "reseller_guide.summary_hourly",
        _ => "reseller_guide.summary_legacy",
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanField<'a> {
    pub name: &'a str,
    pub allow_zero: bool,
    pub integer: bool,
}

const ADDON_FIELD_HINTS: [(&str, &str); 3] = [
    ("addon_day_price", "reseller_guide.hint_addon_days"),
    ("addon_gb_price", "reseller_guide.hint_addon_volume"),
    ("addon_user_price", "reseller_guide.hint_addon_users"),
];
const ADDON_FIELD_LABELS: [(&str, &str); 3] = [
    ("addon_day_price", "reseller_guide.label_addon_day"),
    ("addon_gb_price", "reseller_guide.label_addon_gb"),
    ("addon_user_price", "reseller_guide.label_addon_user"),
];

fn volume_rule(mode: &str) -> &'static str {
    match rule_for(Some(mode)).mode {
        FIXED => "required",
        UNLIMITED => "none",
        _ => "optional",
    }
}

fn price_field(mode: &str) -> &'static str {
    match rule_for(Some(mode)).mode {
        FIXED | UNLIMITED => "price",
        _ => "unit_price",
    }
}

pub fn plan_field<'a>(name: &'a str, mode: &str) -> PlanField<'a> {
    let field = |allow_zero: bool, integer: bool| PlanField {
        name,
        allow_zero,
        integer,
    };
    if name == "price" && is_payg(mode) {
        // The old setup fee: 0 removes it.
        return field(true, true);
    }
    match name {
        "price" | "unit_price" => field(false, true),
        "data_limit" => field(volume_rule(mode) != "required", false),
        "duration" => field(rule_for(Some(mode)).duration != Need::Required, true),
        _ => field(true, true),
    }
}

pub fn create_fields(mode: &str) -> Vec<&'static str> {
    let rule = rule_for(Some(mode));
    let mut fields = vec![price_field(mode)];
    if volume_rule(mode) != "none" {
        fields.push("data_limit");
    }
    fields.push("max_users");
    if rule.duration == Need::Required {
        fields.push("duration");
    }
    fields.extend(rule.addons.iter().filter_map(|addon| addon_price_field(addon)));
    fields
}

pub fn editable_fields(mode: &str, plan: Option<&ResellerPlan>) -> Vec<&'static str> {
    let mut fields = create_fields(mode);
    if plan.is_some_and(|plan| is_payg(mode) && py_int(plan.price) > 0) {
        fields.push("price");
    }
    fields
}

fn value_int(value: Option<&Value>) -> anyhow::Result<i64> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Bool(flag)) => Ok(i64::from(*flag)),
        Some(Value::Number(number)) => Ok(number
            .as_i64()
            .unwrap_or_else(|| py_int(number.as_f64().unwrap_or(0.0)))),
        Some(Value::String(text)) if text.is_empty() => Ok(0),
        Some(Value::String(text)) => py_strip(text)
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid literal for int() with base 10: {text:?}")),
        Some(other) => anyhow::bail!("int() argument must be a string or a number, not {other}"),
    }
}

pub fn next_create_field(
    mode: &str,
    current: Option<&str>,
    values: Option<&Map<String, Value>>,
) -> anyhow::Result<Option<&'static str>> {
    let fields = create_fields(mode);
    let mut index = match current {
        None => 0,
        Some(current) => {
            fields
                .iter()
                .position(|field| *field == current)
                .ok_or_else(|| anyhow::anyhow!("{current:?} is not in list"))?
                + 1
        }
    };
    while index < fields.len() {
        let name = fields[index];
        if name == "addon_user_price"
            && let Some(values) = values
            && values.contains_key("max_users")
            && value_int(values.get("max_users"))? <= 0
        {
            index += 1;
            continue;
        }
        return Ok(Some(name));
    }
    Ok(None)
}

pub fn field_label(name: &str, mode: &str) -> String {
    let label = match name {
        "price" if is_payg(mode) => "reseller_guide.setup_fee",
        "price" => "reseller_guide.label_price",
        "unit_price" if mode == HOURLY => "reseller_guide.label_hour_price",
        "unit_price" if mode == USAGE => "reseller_guide.label_gb_price",
        "unit_price" => "reseller_guide.label_unit_price",
        "data_limit" if volume_rule(mode) == "required" => "reseller_guide.label_volume",
        "data_limit" => "reseller_guide.label_traffic_cap",
        "max_users" => "reseller_guide.label_max_users",
        "duration" => "reseller_guide.label_duration",
        other => match lookup(&ADDON_FIELD_LABELS, other) {
            Some(label) => label,
            None => return other.to_string(),
        },
    };
    tr(label, &[])
}

pub fn field_prompt(name: &str, mode: &str) -> String {
    let label = field_label(name, mode);
    if name == "price" && is_payg(mode) {
        return tr("reseller_guide.ask_setup_fee", &[("label", &label)]);
    }
    match name {
        "price" | "unit_price" => tr("reseller_guide.ask_price", &[("label", &label)]),
        "data_limit" if volume_rule(mode) == "required" => {
            tr("reseller_guide.ask_volume", &[("label", &label)])
        }
        "data_limit" => tr("reseller_guide.ask_traffic_cap", &[("label", &label)]),
        "max_users" => tr("reseller_guide.ask_max_users", &[("label", &label)]),
        "duration" => tr("reseller_guide.ask_duration", &[("label", &label)]),
        _ => {
            let hint = lookup(&ADDON_FIELD_HINTS, name).map_or("", static_text);
            let icon = match name {
                "addon_day_price" => "📅",
                "addon_gb_price" => "📦",
                "addon_user_price" => "👥",
                _ => "🧩",
            };
            tr(
                "reseller_guide.ask_addon_price",
                &[("icon", &icon), ("label", &label), ("hint", &hint)],
            )
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParsedNumber {
    Int(i64),
    Float(f64),
}

impl ParsedNumber {
    pub fn as_f64(self) -> f64 {
        match self {
            Self::Int(value) => value as f64,
            Self::Float(value) => value,
        }
    }

    pub fn as_i64(self) -> i64 {
        match self {
            Self::Int(value) => value,
            Self::Float(value) => py_int(value),
        }
    }
}

fn strip_underscores(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        if *ch == '_' {
            let before = index.checked_sub(1).map(|i| chars[i]);
            let after = chars.get(index + 1).copied();
            if !before.is_some_and(|c| c.is_ascii_digit()) || !after.is_some_and(|c| c.is_ascii_digit()) {
                return None;
            }
        }
    }
    Some(chars.into_iter().filter(|c| *c != '_').collect())
}

fn parse_py_int(text: &str) -> Option<i64> {
    let cleaned = strip_underscores(text)?;
    let digits = cleaned.strip_prefix(['+', '-']).unwrap_or(&cleaned);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    cleaned.parse().ok()
}

fn parse_py_float(text: &str) -> Option<f64> {
    let cleaned = strip_underscores(text)?;
    let lowered = cleaned.to_ascii_lowercase();
    let unsigned = lowered.strip_prefix(['+', '-']).unwrap_or(&lowered);
    if matches!(unsigned, "inf" | "infinity" | "nan") {
        return lowered.parse().ok();
    }
    if !unsigned
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | '+' | '-'))
    {
        return None;
    }
    lowered.parse().ok()
}

pub fn parse_number(
    raw: Option<&str>,
    allow_zero: bool,
    integer: bool,
) -> Result<ParsedNumber, &'static str> {
    let mut text: String = py_strip(raw.unwrap_or_default())
        .chars()
        .map(ascii_digit)
        .collect();
    for sep in [",", "\u{66c}", "\u{60c}", " "] {
        text = text.replace(sep, "");
    }
    let text = text.replace('\u{66b}', ".");
    if text.is_empty() {
        return Err(static_text("reseller_guide.number_missing"));
    }
    let value = if integer {
        ParsedNumber::Int(parse_py_int(&text).ok_or_else(|| static_text("reseller_guide.integer_only"))?)
    } else {
        ParsedNumber::Float(parse_py_float(&text).ok_or_else(|| static_text("reseller_guide.number_only"))?)
    };
    let number = value.as_f64();
    if number.is_nan() || number.is_infinite() {
        return Err(static_text("reseller_guide.number_invalid"));
    }
    if number < 0.0 {
        return Err(static_text("reseller_guide.number_negative"));
    }
    if number == 0.0 && !allow_zero {
        return Err(static_text("reseller_guide.number_zero"));
    }
    Ok(value)
}

pub fn parse_plan_field(name: &str, mode: &str, raw: Option<&str>) -> Result<ParsedNumber, &'static str> {
    let field = plan_field(name, mode);
    parse_number(raw, field.allow_zero, field.integer)
}

pub fn format_field_value(name: &str, value: Option<f64>) -> String {
    let int_value = py_int(value.unwrap_or(0.0));
    match name {
        "data_limit" if int_value > 0 => format_size(Some(PyNum::Int(int_value)), 0),
        "data_limit" => tr("format.unlimited", &[]),
        "max_users" if int_value > 0 => int_value.to_string(),
        "max_users" => tr("format.unlimited", &[]),
        "duration" if int_value > 0 => tr("format.days", &[("count", &int_value)]),
        "duration" => tr("reseller_guide.no_expiry", &[]),
        _ if lookup(&ADDON_FIELD_LABELS, name).is_some() => {
            if int_value > 0 {
                toman(int_value)
            } else {
                tr("common.off", &[])
            }
        }
        _ => toman(int_value),
    }
}

fn value_number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::String(text) => py_strip(text).parse().ok(),
        _ => None,
    }
}

pub fn plan_values_summary(values: &Map<String, Value>) -> String {
    let mode = values
        .get("pricing_mode")
        .and_then(Value::as_str)
        .filter(|mode| !mode.is_empty())
        .unwrap_or(FIXED);
    let mut out = vec![tr(
        "reseller_guide.summary_type",
        &[("type", &mode_name(Some(mode)))],
    )];
    for name in create_fields(mode) {
        out.push(format!(
            "• {}: {}",
            field_label(name, mode),
            format_field_value(name, value_number(values.get(name)))
        ));
    }
    if is_payg(mode) {
        let fee = py_int(value_number(values.get("price")).unwrap_or(0.0));
        out.push(if fee > 0 {
            format!("• {}: {}", setup_fee_label(), toman(fee))
        } else {
            tr("reseller_guide.no_first_payment", &[])
        });
    }
    out.join("\n")
}

pub fn is_creatable(mode: Option<&str>) -> bool {
    mode.is_some_and(|mode| CREATABLE_MODES.contains(&mode))
}

pub fn plan_price_line(plan: &ResellerPlan) -> String {
    match plan.pricing_mode.as_str() {
        FIXED | UNLIMITED => tr("reseller_guide.price_once", &[("price", &toman_f(plan.price))]),
        USAGE => tr(
            "reseller_guide.price_per_used_gb",
            &[("price", &toman_f(plan.unit_price))],
        ),
        HOURLY => tr(
            "reseller_guide.price_per_hour",
            &[("price", &toman_f(plan.unit_price))],
        ),
        PER_TB => tr(
            "reseller_guide.price_per_tb",
            &[("price", &toman_f(plan.unit_price))],
        ),
        _ => tr(
            "reseller_guide.price_per_gb",
            &[("price", &toman_f(plan.unit_price))],
        ),
    }
}

fn addon_line(enabled_price: i64, name: &str, unit: &str) -> String {
    if enabled_price > 0 {
        return tr(
            "reseller_guide.addon_included",
            &[("name", &name), ("unit", &unit), ("price", &toman(enabled_price))],
        );
    }
    format!("– {name}")
}

fn size_text(bytes: i64) -> String {
    format_size(Some(PyNum::Int(bytes)), 0)
}

pub fn plan_includes_lines(plan: &ResellerPlan) -> Vec<String> {
    let features = plan_features(plan);
    let rule = rule_for(Some(&plan.pricing_mode));
    let mut out = vec![tr("reseller_guide.cost", &[("price", &plan_price_line(plan))])];
    let fee = setup_fee(Some(plan));
    if fee != 0 {
        out.push(tr(
            "reseller_guide.setup_fee_once",
            &[("label", &setup_fee_label()), ("price", &toman(fee))],
        ));
    }
    // 0 is unlimited for every type (old fixed plans may have no volume).
    if plan.data_limit > 0 {
        let label = if volume_rule(&plan.pricing_mode) == "required" {
            tr("reseller_guide.volume", &[])
        } else {
            tr("reseller_guide.label_traffic_cap", &[])
        };
        out.push(format!("📦 {label}: {}", size_text(plan.data_limit)));
    } else {
        out.push(tr("reseller_guide.volume_unlimited", &[]));
    }
    if features.expires && plan.duration > 0 {
        out.push(tr("reseller_guide.duration", &[("days", &plan.duration)]));
    } else {
        out.push(tr("reseller_guide.duration_unlimited", &[]));
    }
    let max_users = if plan.max_users != 0 {
        plan.max_users.to_string()
    } else {
        tr("format.unlimited", &[])
    };
    out.push(tr("reseller_guide.max_users", &[("count", &max_users)]));
    if features.renewable && (plan.duration > 0 || plan.data_limit > 0) {
        out.push(tr("reseller_guide.renewable", &[]));
    }
    if features.usage_cap {
        out.push(tr("reseller_guide.own_usage_cap", &[]));
    }
    if rule.addons.contains(&ADDON_DAYS) {
        out.push(addon_line(
            features.extra_day_price,
            &tr("reseller_guide.addon_days", &[]),
            &tr("reseller_guide.unit_day", &[]),
        ));
    }
    if rule.addons.contains(&ADDON_VOLUME) {
        out.push(addon_line(
            features.extra_gb_price,
            &tr("reseller_guide.addon_volume", &[]),
            &tr("reseller_guide.unit_gb", &[]),
        ));
    }
    if rule.addons.contains(&ADDON_USERS) && plan.max_users > 0 {
        out.push(addon_line(
            features.extra_user_price,
            &tr("reseller_guide.addon_users", &[]),
            &tr("reseller_guide.unit_user", &[]),
        ));
    }
    out
}

pub fn plan_how_it_works_lines(plan: &ResellerPlan, ctx: &GuideContext) -> Vec<String> {
    let features = plan_features(plan);
    let mode = plan.pricing_mode.as_str();
    let days = plan.duration;
    let volume = if plan.data_limit > 0 {
        size_text(plan.data_limit)
    } else {
        String::new()
    };
    let mut out: Vec<String> = Vec::new();

    if mode == FIXED || mode == UNLIMITED {
        out.push(tr(
            "reseller_guide.how_paid_once",
            &[("price", &toman_f(plan.price))],
        ));
        if days != 0 {
            out.push(if mode == FIXED && !volume.is_empty() {
                tr(
                    "reseller_guide.how_validity_volume",
                    &[("days", &days), ("volume", &volume)],
                )
            } else {
                tr("reseller_guide.how_validity", &[("days", &days)])
            });
        }
        if mode == UNLIMITED || volume.is_empty() {
            out.push(tr("reseller_guide.how_unlimited_volume", &[]));
        }
        if days != 0 {
            out.push(tr("reseller_guide.how_expiry", &[("days", &ctx.grace_days)]));
        } else {
            out.push(tr("reseller_guide.how_no_expiry", &[]));
        }
        let mut renew_parts = Vec::new();
        if days != 0 {
            renew_parts.push(tr("reseller_guide.renewal_days", &[("days", &days)]));
        }
        if mode == FIXED && !volume.is_empty() {
            renew_parts.push(tr("reseller_guide.renewal_volume", &[("volume", &volume)]));
        }
        if !renew_parts.is_empty() {
            out.push(tr(
                "reseller_guide.how_renewal",
                &[("parts", &renew_parts.join(&tr("format.and", &[])))],
            ));
        }
    } else if is_payg(mode) {
        let fee = setup_fee(Some(plan));
        if fee != 0 {
            out.push(tr(
                "reseller_guide.how_setup_fee",
                &[("label", &setup_fee_label()), ("price", &toman(fee))],
            ));
        } else {
            out.push(tr("reseller_guide.how_no_first_payment", &[]));
        }
        if ctx.min_wallet != 0 {
            out.push(tr(
                "reseller_guide.how_min_wallet",
                &[("amount", &toman(ctx.min_wallet))],
            ));
        }
        if mode == USAGE {
            out.push(tr(
                "reseller_guide.how_usage_price",
                &[("price", &toman_f(plan.unit_price))],
            ));
        } else {
            out.push(tr(
                "reseller_guide.how_hourly_price",
                &[("price", &toman_f(plan.unit_price))],
            ));
        }
        out.push(tr("reseller_guide.how_no_renewal", &[]));
        out.push(tr("reseller_guide.how_suspended", &[]));
        if mode == HOURLY {
            out.push(tr("reseller_guide.how_pause_free", &[]));
        }
        if features.usage_cap {
            out.push(tr("reseller_guide.how_own_cap", &[]));
        }
        if !volume.is_empty() {
            out.push(tr("reseller_guide.how_traffic_cap", &[("volume", &volume)]));
        }
        out.push(tr("reseller_guide.how_price_changes", &[]));
    } else {
        out.push(tr("reseller_guide.how_by_volume", &[]));
    }

    let mut addon_bits: Vec<String> = Vec::new();
    if features.extra_day_price != 0 {
        addon_bits.push(tr(
            "reseller_guide.buy_days",
            &[("price", &toman(features.extra_day_price))],
        ));
    }
    if features.extra_gb_price != 0 {
        addon_bits.push(tr(
            "reseller_guide.buy_volume",
            &[("price", &toman(features.extra_gb_price))],
        ));
    }
    if features.extra_user_price != 0 && plan.max_users > 0 {
        addon_bits.push(tr(
            "reseller_guide.buy_users",
            &[("price", &toman(features.extra_user_price))],
        ));
    }
    if !addon_bits.is_empty() {
        out.push(tr(
            "reseller_guide.how_addons",
            &[(
                "items",
                &addon_bits.join(&tr("reseller_guide.list_separator", &[])),
            )],
        ));
    }
    out
}

pub fn guide_text_key(mode: Option<&str>) -> String {
    let mode = match mode {
        Some(mode @ (FIXED | UNLIMITED | USAGE | HOURLY)) => mode,
        _ => FIXED,
    };
    format!("reseller_plan_guide_{mode}")
}

pub fn guide_placeholders(plan: &ResellerPlan, ctx: &GuideContext) -> Vec<(&'static str, String)> {
    let first_line = py_strip(plan.display_button_text.as_deref().unwrap_or_default())
        .split('\n')
        .next()
        .unwrap_or_default()
        .to_string();
    let plan_name = if first_line.is_empty() {
        mode_name(Some(&plan.pricing_mode))
    } else {
        first_line
    };
    let limit = plan.data_limit;
    vec![
        ("plan_name", plan_name),
        ("price", plan_price_line(plan)),
        (
            "volume",
            if limit > 0 {
                size_text(limit)
            } else {
                tr("format.unlimited", &[])
            },
        ),
        (
            "days",
            if plan.duration > 0 {
                tr("format.days", &[("count", &plan.duration)])
            } else {
                tr("reseller_guide.no_expiry", &[])
            },
        ),
        (
            "max_users",
            if plan.max_users != 0 {
                plan.max_users.to_string()
            } else {
                tr("format.unlimited", &[])
            },
        ),
        ("grace_days", ctx.grace_days.to_string()),
        ("min_wallet", toman(ctx.min_wallet)),
        ("extra_day_price", toman(addon_price(Some(plan), ADDON_DAYS))),
        ("extra_gb_price", toman(addon_price(Some(plan), ADDON_VOLUME))),
        ("extra_user_price", toman(addon_price(Some(plan), ADDON_USERS))),
    ]
}

pub fn buyer_plan_guide(plan: &ResellerPlan, ctx: &GuideContext, title: Option<&str>) -> String {
    let header = match title {
        Some(title) if !title.is_empty() => format!("**{title}**\n"),
        _ => String::new(),
    };
    tr(
        "reseller_guide.buyer_guide",
        &[
            ("header", &header),
            ("type", &mode_name(Some(&plan.pricing_mode))),
            ("includes", &plan_includes_lines(plan).join("\n")),
            ("how", &plan_how_it_works_lines(plan, ctx).join("\n")),
        ],
    )
}

pub fn max_users_label(max_users: Option<i64>, extra_users: Option<i64>) -> String {
    let total = max_users.unwrap_or(0);
    if total <= 0 {
        return tr("format.unlimited", &[]);
    }
    let extra = extra_users.unwrap_or(0).min(total).max(0);
    if extra <= 0 {
        return total.to_string();
    }
    tr(
        "reseller_guide.max_users_split",
        &[("plan", &(total - extra)), ("extra", &extra)],
    )
}

pub fn format_active_minutes(minutes: Option<i64>) -> String {
    let total = minutes.unwrap_or(0).max(0);
    let (hours, mins) = (total / 60, total % 60);
    let mut parts = Vec::new();
    if hours != 0 {
        parts.push(tr("format.hours", &[("count", &hours)]));
    }
    if mins != 0 || hours == 0 {
        parts.push(tr("format.minutes", &[("count", &mins)]));
    }
    parts.join(static_text("format.and"))
}

fn expiry_text(stamp: Option<i64>) -> String {
    match stamp {
        Some(stamp) if stamp != 0 => {
            timestamp_to_persian_expiry(DateInput::Timestamp(stamp as f64)).unwrap_or_default()
        }
        _ => tr("reseller_guide.no_expiry", &[]),
    }
}

pub fn renew_preview_lines(
    account: &ResellerAccount,
    plan: &ResellerPlan,
    current_limit: i64,
    used_traffic: i64,
    now: i64,
) -> Vec<String> {
    let mut out = Vec::new();
    let added_bytes = plan.data_limit;
    if added_bytes > 0 {
        let before = current_limit;
        let after = if before > 0 { before } else { used_traffic } + added_bytes;
        let before_text = if before > 0 {
            size_text(before)
        } else {
            tr("format.unlimited", &[])
        };
        out.push(tr(
            "reseller_guide.change_volume",
            &[
                ("before", &before_text),
                ("after", &size_text(after)),
                ("added", &size_text(added_bytes)),
            ],
        ));
    } else if current_limit > 0 {
        out.push(tr(
            "reseller_guide.same_volume",
            &[("volume", &size_text(current_limit))],
        ));
    } else {
        out.push(tr("reseller_guide.same_volume_unlimited", &[]));
    }
    let days = plan.duration;
    let expiry = account.expiration_time.unwrap_or(0);
    if days > 0 {
        let base = if expiry != 0 { expiry } else { now };
        let after_expiry = base.max(now) + days * 86400;
        let mut line = tr(
            "reseller_guide.change_expiry",
            &[
                ("before", &expiry_text(Some(expiry))),
                ("after", &expiry_text(Some(after_expiry))),
                ("days", &days),
            ],
        );
        if expiry != 0 && expiry < now {
            line.push_str(&tr("reseller_guide.restart_note", &[]));
        }
        out.push(line);
    }
    out.push(tr(
        "reseller_guide.same_max_users",
        &[("count", &max_users_label(account.max_users, account.extra_users))],
    ));
    out
}

pub fn addon_preview_lines(quote: &AddonQuote, expired: bool) -> Vec<String> {
    if quote.addon == ADDON_DAYS {
        let mut line = tr(
            "reseller_guide.change_expiry",
            &[
                ("before", &expiry_text(Some(quote.before))),
                ("after", &expiry_text(Some(quote.after))),
                ("days", &quote.quantity),
            ],
        );
        if expired {
            line.push_str(&tr("reseller_guide.restart_note", &[]));
        }
        return vec![line];
    }
    if quote.addon == ADDON_VOLUME {
        return vec![tr(
            "reseller_guide.change_volume_gb",
            &[
                ("before", &size_text(quote.before)),
                ("after", &size_text(quote.after)),
                ("added", &quote.quantity),
            ],
        )];
    }
    vec![tr(
        "reseller_guide.change_max_users",
        &[
            ("before", &quote.before),
            ("after", &quote.after),
            ("added", &quote.quantity),
        ],
    )]
}

pub fn addon_current_line(account: &ResellerAccount, addon: &str) -> String {
    if addon == ADDON_DAYS {
        return tr(
            "reseller_guide.current_expiry",
            &[("date", &expiry_text(account.expiration_time))],
        );
    }
    if addon == ADDON_VOLUME {
        return tr(
            "reseller_guide.current_volume",
            &[("volume", &size_text(account.data_limit.unwrap_or(0)))],
        );
    }
    tr(
        "reseller_guide.current_max_users",
        &[("count", &max_users_label(account.max_users, account.extra_users))],
    )
}

pub fn parse_addon_quantity(addon: &str, raw: Option<&str>) -> Result<i64, String> {
    let value = parse_number(raw, false, true).map_err(str::to_string)?.as_i64();
    let limit = addon_max_quantity(addon).unwrap_or(0);
    if limit != 0 && value > limit {
        return Err(tr(
            "reseller_guide.too_many",
            &[
                ("limit", &fmt_int_commas(limit)),
                ("unit", &addon_unit(addon).unwrap_or("")),
            ],
        ));
    }
    Ok(value)
}
