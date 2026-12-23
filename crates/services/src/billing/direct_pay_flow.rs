use pgb_core::i18n::{fa, fa_with};
use pgb_domain::repo::{settings as settings_repo, user as user_repo};
use serde_json::{Map, Value};

use super::direct_pay::{self, KIND_RENEW, KIND_RESELLER, KIND_VPN, PlaceholderValue, fill_placeholders};
use super::user_state::{clear_user, get_data, get_data_many, set_data_many};
use crate::Ctx;
use crate::payments::support::{py_int, py_str, truthy};

pub const DIRECT_PAY_ACTIVE_KEY: &str = "direct_pay_active";
const PRODUCT_LABEL_KEY: &str = "direct_pay_product_label";
const VOLUME_KEY: &str = "direct_pay_volume";
const READY_KEY: &str = "direct_pay_ready";
const KIND_KEY: &str = "direct_pay_kind";
const AMOUNT_KEY: &str = "direct_pay_amount";
const PAYLOAD_KEY: &str = "direct_pay_payload";
const MABLAGH_KEY: &str = "mablagh";
const CONFIG_NAME_KEY: &str = "direct_pay_config_name";

pub enum TopupStart {
    Expired,
    Sufficient,
    Ready { intro: String },
}

async fn user_balance(ctx: &Ctx, user_id: i64) -> i64 {
    user_repo::read_user(&ctx.app.db, user_id)
        .await
        .ok()
        .flatten()
        .and_then(|user| user.amount)
        .unwrap_or(0)
}

pub async fn is_direct_pay_enabled(ctx: &Ctx) -> bool {
    settings_repo::get_settings(&ctx.app.db)
        .await
        .is_some_and(|settings| settings.flag("direct_pay_purchase_mode"))
}

pub async fn is_direct_pay_renew_enabled(ctx: &Ctx) -> bool {
    settings_repo::get_settings(&ctx.app.db)
        .await
        .is_some_and(|settings| settings.flag("direct_pay_renew_mode"))
}

pub async fn invoice_shortfall_notice(ctx: &Ctx, user_id: i64, required: i64, renew: bool) -> Option<String> {
    let user = user_repo::read_user(&ctx.app.db, user_id).await.ok().flatten();
    let balance = user.as_ref().and_then(|u| u.amount).unwrap_or(0);
    let shortfall = required - balance;
    if shortfall <= 0 {
        return None;
    }
    let direct = if renew {
        is_direct_pay_renew_enabled(ctx).await
    } else {
        is_direct_pay_enabled(ctx).await
    };
    let key = if direct {
        "invoice_shortfall_direct_pay"
    } else {
        "invoice_shortfall"
    };
    let template = direct_pay::bot_text(ctx, user_id, key).await;
    Some(fill_placeholders(
        &template,
        &[
            ("required", PlaceholderValue::Int(required)),
            ("balance", PlaceholderValue::Int(balance)),
            ("shortfall", PlaceholderValue::Int(shortfall)),
        ],
    ))
}

pub async fn build_insufficient_balance_message(
    ctx: &Ctx,
    user_id: i64,
    required: i64,
    product_label: &str,
    volume: &str,
    balance: Option<i64>,
    renew: bool,
) -> String {
    let balance = match balance {
        Some(balance) => balance,
        None => user_balance(ctx, user_id).await,
    };
    let shortfall = (required - balance).max(0);
    if renew || is_direct_pay_enabled(ctx).await {
        let key = if renew {
            "insufficient_balance_direct_pay_renew"
        } else {
            "insufficient_balance_direct_pay"
        };
        let template = direct_pay::bot_text(ctx, user_id, key).await;
        return fill_placeholders(
            &template,
            &[
                ("required", PlaceholderValue::Int(required)),
                ("shortfall", PlaceholderValue::Int(shortfall)),
                ("product_label", PlaceholderValue::Text(or_dash(product_label))),
                ("volume", PlaceholderValue::Text(or_dash(volume))),
                ("balance", PlaceholderValue::Int(balance)),
            ],
        );
    }
    let template = direct_pay::bot_text(ctx, user_id, "insufficient_balance_message").await;
    fill_placeholders(
        &template,
        &[
            ("required", PlaceholderValue::Int(required)),
            ("shortfall", PlaceholderValue::Int(shortfall)),
            ("balance", PlaceholderValue::Int(balance)),
        ],
    )
}

fn or_dash(text: &str) -> String {
    if text.is_empty() { "-" } else { text }.to_string()
}

fn or_value(first: Value, second: Value) -> Value {
    if truthy(&first) { first } else { second }
}

fn text_or(value: &Value, default: &str) -> String {
    if truthy(value) {
        py_str(value)
    } else {
        default.to_string()
    }
}

async fn vpn_payload(ctx: &Ctx, user_id: i64) -> Value {
    let session = get_data_many(
        ctx,
        user_id,
        &[
            "gig",
            "panel",
            "selected_plan_id",
            "username",
            "discount_code",
            "codetakhfif",
            PRODUCT_LABEL_KEY,
            VOLUME_KEY,
            "custom_days",
            "custom_ip_limit",
            "custom_price",
        ],
    )
    .await;
    let field = |key: &str| session.get(key).cloned().unwrap_or(Value::Null);
    let mut payload = Map::new();
    payload.insert("gig".into(), field("gig"));
    payload.insert("panel".into(), field("panel"));
    payload.insert("selected_plan_id".into(), field("selected_plan_id"));
    payload.insert("username".into(), field("username"));
    payload.insert(
        "discount_code".into(),
        or_value(field("discount_code"), field("codetakhfif")),
    );
    payload.insert(
        "product_label".into(),
        Value::from(text_or(&field(PRODUCT_LABEL_KEY), fa("shop.vpn_product"))),
    );
    payload.insert("volume".into(), Value::from(text_or(&field(VOLUME_KEY), "")));
    payload.insert("custom_days".into(), field("custom_days"));
    payload.insert("custom_ip_limit".into(), field("custom_ip_limit"));
    payload.insert("custom_price".into(), field("custom_price"));
    Value::Object(payload)
}

async fn reseller_payload(ctx: &Ctx, user_id: i64) -> Value {
    let session = get_data_many(
        ctx,
        user_id,
        &[
            "reseller_plan_id",
            "reseller_panel_code",
            "reseller_username",
            "reseller_volume",
            "reseller_discount_code",
            PRODUCT_LABEL_KEY,
            VOLUME_KEY,
        ],
    )
    .await;
    let field = |key: &str| session.get(key).cloned().unwrap_or(Value::Null);
    let mut payload = Map::new();
    payload.insert("reseller_plan_id".into(), field("reseller_plan_id"));
    payload.insert("reseller_panel_code".into(), field("reseller_panel_code"));
    payload.insert("reseller_username".into(), field("reseller_username"));
    payload.insert("reseller_volume".into(), field("reseller_volume"));
    payload.insert("discount_code".into(), field("reseller_discount_code"));
    payload.insert(
        "product_label".into(),
        Value::from(text_or(&field(PRODUCT_LABEL_KEY), fa("shop.reseller_product"))),
    );
    payload.insert("volume".into(), Value::from(text_or(&field(VOLUME_KEY), "")));
    Value::Object(payload)
}

async fn renew_payload(ctx: &Ctx, user_id: i64) -> Value {
    let session = get_data_many(
        ctx,
        user_id,
        &[
            "ConfigID",
            "panel",
            "selected_plan_id",
            "discount_code",
            "codetakhfif",
            CONFIG_NAME_KEY,
            PRODUCT_LABEL_KEY,
            VOLUME_KEY,
        ],
    )
    .await;
    let field = |key: &str| session.get(key).cloned().unwrap_or(Value::Null);
    let mut payload = Map::new();
    payload.insert("service_code".into(), field("ConfigID"));
    payload.insert("panel".into(), field("panel"));
    payload.insert("selected_plan_id".into(), field("selected_plan_id"));
    let discount = field("codetakhfif");
    payload.insert(
        "discount_code".into(),
        if discount.is_null() {
            field("discount_code")
        } else {
            discount
        },
    );
    let config_name = text_or(&field(CONFIG_NAME_KEY), "");
    let default_label = if config_name.is_empty() {
        fa("services.renewal_label").to_string()
    } else {
        fa_with("services.renewal_product", &[("name", &config_name)])
    };
    payload.insert("config_name".into(), Value::from(config_name));
    payload.insert(
        "product_label".into(),
        Value::from(text_or(&field(PRODUCT_LABEL_KEY), &default_label)),
    );
    payload.insert("volume".into(), Value::from(text_or(&field(VOLUME_KEY), "")));
    Value::Object(payload)
}

async fn build_payload(ctx: &Ctx, user_id: i64, kind: &str) -> Value {
    match kind {
        KIND_VPN => vpn_payload(ctx, user_id).await,
        KIND_RESELLER => reseller_payload(ctx, user_id).await,
        KIND_RENEW => renew_payload(ctx, user_id).await,
        _ => Value::Null,
    }
}

pub async fn mark_direct_pay_ready(
    ctx: &Ctx,
    user_id: i64,
    kind: &str,
    amount: i64,
    product_label: &str,
    volume: &str,
) {
    let shortfall = (amount - user_balance(ctx, user_id).await).max(0);
    set_data_many(
        ctx,
        user_id,
        &[
            (PRODUCT_LABEL_KEY, Value::from(product_label)),
            (VOLUME_KEY, Value::from(volume)),
        ],
        None,
    )
    .await;
    let payload = build_payload(ctx, user_id, kind).await;
    set_data_many(
        ctx,
        user_id,
        &[
            (READY_KEY, Value::from("1")),
            (KIND_KEY, Value::from(kind)),
            (AMOUNT_KEY, Value::from(amount)),
            (PAYLOAD_KEY, payload),
            (MABLAGH_KEY, Value::from(shortfall)),
        ],
        None,
    )
    .await;
}

async fn topup_intro(
    ctx: &Ctx,
    user_id: i64,
    kind: &str,
    product_label: &str,
    volume: &str,
    amount: i64,
    shortfall: i64,
) -> String {
    let key = if kind == KIND_RENEW {
        "direct_pay_renew_topup_intro"
    } else {
        "direct_pay_topup_intro"
    };
    let template = direct_pay::bot_text(ctx, user_id, key).await;
    fill_placeholders(
        &template,
        &[
            ("product_label", PlaceholderValue::Text(or_dash(product_label))),
            ("volume", PlaceholderValue::Text(or_dash(volume))),
            ("topup_amount", PlaceholderValue::Int(shortfall)),
            ("required", PlaceholderValue::Int(amount)),
            ("shortfall", PlaceholderValue::Int(shortfall)),
        ],
    )
}

pub async fn prepare_direct_pay_topup(ctx: &Ctx, user_id: i64) -> anyhow::Result<TopupStart> {
    let session = get_data_many(ctx, user_id, &[READY_KEY, KIND_KEY, AMOUNT_KEY, PAYLOAD_KEY]).await;
    let kind = session.get(KIND_KEY).cloned().unwrap_or(Value::Null);
    let amount_raw = session.get(AMOUNT_KEY).cloned().unwrap_or(Value::Null);
    let payload = session.get(PAYLOAD_KEY).cloned().unwrap_or(Value::Null);
    let ready = session.get(READY_KEY).is_some_and(truthy);
    let (true, Some(amount), Value::Object(payload_map)) =
        (ready && truthy(&kind), py_int(&amount_raw), payload.clone())
    else {
        return Ok(TopupStart::Expired);
    };
    let kind = py_str(&kind);
    let enabled = match kind.as_str() {
        KIND_RENEW => is_direct_pay_renew_enabled(ctx).await,
        KIND_VPN | KIND_RESELLER => is_direct_pay_enabled(ctx).await,
        _ => false,
    };
    if !enabled {
        return Ok(TopupStart::Expired);
    }
    let product_label = text_or(payload_map.get("product_label").unwrap_or(&Value::Null), "");
    let volume = text_or(payload_map.get("volume").unwrap_or(&Value::Null), "");

    let shortfall = (amount - user_balance(ctx, user_id).await).max(0);
    if shortfall <= 0 {
        return Ok(TopupStart::Sufficient);
    }

    direct_pay::save_pending(ctx, user_id, &kind, amount, shortfall, payload).await?;
    clear_user(ctx, user_id).await;
    set_data_many(
        ctx,
        user_id,
        &[
            (DIRECT_PAY_ACTIVE_KEY, Value::from("1")),
            (KIND_KEY, Value::from(kind.as_str())),
            (AMOUNT_KEY, Value::from(amount)),
            (PRODUCT_LABEL_KEY, Value::from(product_label.as_str())),
            (VOLUME_KEY, Value::from(volume.as_str())),
            (MABLAGH_KEY, Value::from(shortfall)),
        ],
        None,
    )
    .await;

    let intro = topup_intro(ctx, user_id, &kind, &product_label, &volume, amount, shortfall).await;
    Ok(TopupStart::Ready { intro })
}

pub async fn resume_direct_pay_intro(ctx: &Ctx, user_id: i64) -> Option<String> {
    if !truthy(&get_data(ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await) {
        return None;
    }
    let amount = py_int(&get_data(ctx, user_id, AMOUNT_KEY).await)?;
    let product_label = text_or(&get_data(ctx, user_id, PRODUCT_LABEL_KEY).await, "");
    let volume = text_or(&get_data(ctx, user_id, VOLUME_KEY).await, "");
    let kind = py_str(&get_data(ctx, user_id, KIND_KEY).await);
    let shortfall = py_int(&get_data(ctx, user_id, MABLAGH_KEY).await).unwrap_or(0);
    Some(topup_intro(ctx, user_id, &kind, &product_label, &volume, amount, shortfall).await)
}

pub async fn get_direct_pay_prefill_amount(ctx: &Ctx, user_id: i64) -> Option<i64> {
    if !truthy(&get_data(ctx, user_id, DIRECT_PAY_ACTIVE_KEY).await) {
        return None;
    }
    py_int(&get_data(ctx, user_id, MABLAGH_KEY).await)
}

pub fn clamp_deposit_amount(amount: i64, min_amount: i64, max_amount: i64) -> i64 {
    amount.max(min_amount).min(max_amount)
}
