use pgb_core::i18n::tr;
use pgb_domain::models::{ResellerAccount, Settings};
use pgb_domain::repo::user;
use pgb_services::Ctx;
use pgb_services::reseller::plan_rules::{UNLIMITED, USAGE, is_renewable, rule_for};

use crate::plugins::admin::settings_payment::texts::manual_card_safe_mode_only;

use super::common::{create_button, styled_simple_webview_button};
use super::markup::{InlineButton, InlineRows, ReplyButton, ReplyKeyboard};

pub const DOCS_URL: &str = "https://amirkenzo.github.io/PasarguardBot/";

pub async fn create_inline_manageuser(ctx: &Ctx, user_id: i64) -> InlineRows {
    let db = &ctx.app.db;
    let mut buttons = vec![
        vec![InlineButton::inline(
            tr("admin_keyboards.services", &[]),
            format!("MToUser_listSv:{user_id}"),
        )],
        vec![InlineButton::inline(
            tr("admin_keyboards.resellers", &[]),
            format!("MToUser_resellers:{user_id}"),
        )],
        vec![
            InlineButton::inline(
                tr("admin_keyboards.search_config", &[]),
                format!("AdminSearchConfig:{user_id}"),
            ),
            InlineButton::inline(
                tr("admin_keyboards.bulk_delete_configs", &[]),
                format!("BulkDeleteConfigs:{user_id}"),
            ),
        ],
        vec![
            InlineButton::inline(tr("admin_keyboards.unban", &[]), format!("unbansup_{user_id}")),
            InlineButton::inline(tr("admin_keyboards.ban", &[]), format!("bansup_{user_id}")),
        ],
        vec![
            InlineButton::inline(
                tr("admin_keyboards.user_info", &[]),
                format!("UserInfo:{user_id}"),
            ),
            InlineButton::inline(
                tr("admin_keyboards.message_user", &[]),
                format!("sendm_{user_id}"),
            ),
        ],
    ];
    let account = user::read_user(db, user_id).await.ok().flatten();
    let has_number = account
        .as_ref()
        .and_then(|account| account.number.as_deref())
        .is_some_and(|number| !number.is_empty());
    if !has_number {
        buttons.push(vec![InlineButton::inline(
            tr("admin_keyboards.confirm_phone", &[]),
            format!("confirm_phone_{user_id}"),
        )]);
    }

    buttons.push(vec![InlineButton::inline(
        tr("admin_keyboards.create_config", &[]),
        format!("CreateConfigFor:{user_id}"),
    )]);
    buttons
}

pub fn build_admin_reseller_list_buttons(user_id: i64, accounts: &[ResellerAccount]) -> InlineRows {
    let mut rows: InlineRows = accounts
        .iter()
        .map(|account| {
            vec![InlineButton::inline(
                format!("🏢 {} · #{}", account.username, account.code),
                format!("AdminReseller_view:{user_id}:{}", account.code),
            )]
        })
        .collect();
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("BackToUserManagement:{user_id}"),
    )]);
    rows
}

pub fn build_admin_reseller_account_buttons(user_id: i64, account: &ResellerAccount) -> InlineRows {
    let code = account.code;
    let mut rows = vec![
        vec![InlineButton::inline(
            tr("admin_keyboards.show_credentials", &[]),
            format!("AdminReseller_creds:{user_id}:{code}"),
        )],
        vec![InlineButton::inline(
            tr("admin_keyboards.change_password", &[]),
            format!("AdminReseller_chpwd:{user_id}:{code}"),
        )],
    ];
    match account.status.as_str() {
        "paused" | "admin_paused" => rows.push(vec![InlineButton::inline(
            tr("admin_keyboards.enable_panel", &[]),
            format!("AdminReseller_resume:{user_id}:{code}"),
        )]),
        "usage_capped" => {}
        "active" | "suspended" => rows.push(vec![InlineButton::inline(
            tr("admin_keyboards.disable_panel", &[]),
            format!("AdminReseller_pause:{user_id}:{code}"),
        )]),
        _ => {}
    }
    if is_renewable(&account.pricing_mode) && account.plan_id.is_some_and(|id| id != 0) {
        rows.push(vec![InlineButton::inline(
            tr("admin_keyboards.renew_own_plan", &[]),
            format!("AdminReseller_renew:{user_id}:{code}"),
        )]);
    }
    if account.pricing_mode == USAGE {
        rows.push(vec![InlineButton::inline(
            tr("admin_keyboards.usage_limit", &[]),
            format!("AdminReseller_usage_cap:{user_id}:{code}"),
        )]);
    }
    rows.extend(admin_reseller_tool_rows(user_id, account));
    rows.push(vec![InlineButton::inline(
        tr("admin_keyboards.delete_reseller", &[]),
        format!("AdminReseller_delete:{user_id}:{code}"),
    )]);
    rows.push(vec![InlineButton::inline(
        tr("common.back_to_list", &[]),
        format!("MToUser_resellers:{user_id}"),
    )]);
    rows
}

pub fn admin_reseller_tools(account: &ResellerAccount) -> Vec<(&'static str, &'static str)> {
    let mut tools = Vec::new();
    if account.expiration_time.is_some_and(|stamp| stamp != 0) {
        tools.push(("days", "admin_keyboards.tool_free_days"));
    }
    if rule_for(Some(&account.pricing_mode)).mode != UNLIMITED {
        tools.push(("volume", "admin_keyboards.tool_volume"));
    }
    tools.push(("maxusers", "admin_keyboards.tool_max_users"));
    tools.push(("chplan", "admin_keyboards.tool_change_plan"));
    tools.push(("resync", "admin_keyboards.tool_resync"));
    if account.pricing_mode == USAGE {
        tools.push(("forgive", "admin_keyboards.tool_forgive"));
    }
    tools
}

pub fn admin_reseller_tool_rows(user_id: i64, account: &ResellerAccount) -> InlineRows {
    let buttons: Vec<InlineButton> = admin_reseller_tools(account)
        .into_iter()
        .map(|(action, label)| {
            InlineButton::inline(
                tr(label, &[]),
                format!("AdminReseller_{action}:{user_id}:{}", account.code),
            )
        })
        .collect();
    buttons.chunks(2).map(<[InlineButton]>::to_vec).collect()
}

pub fn build_admin_reseller_usage_cap_buttons(user_id: i64, account_code: i64, has_cap: bool) -> InlineRows {
    let mut rows = vec![vec![InlineButton::inline(
        tr("admin_keyboards.set_usage_cap", &[]),
        format!("AdminReseller_usage_cap_set:{user_id}:{account_code}"),
    )]];
    if has_cap {
        rows.push(vec![InlineButton::inline(
            tr("admin_keyboards.clear_usage_cap", &[]),
            format!("AdminReseller_usage_cap_clear:{user_id}:{account_code}"),
        )]);
    }
    rows.push(vec![InlineButton::inline(
        tr("common.back", &[]),
        format!("AdminReseller_view:{user_id}:{account_code}"),
    )]);
    rows
}

fn confirm_rows(user_id: i64, account_code: i64, label: &str, action: &str) -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr(label, &[]),
            format!("AdminReseller_{action}:{user_id}:{account_code}"),
        )],
        vec![InlineButton::inline(
            tr("common.cancel", &[]),
            format!("AdminReseller_view:{user_id}:{account_code}"),
        )],
    ]
}

pub fn build_admin_reseller_delete_confirm_buttons(user_id: i64, account_code: i64) -> InlineRows {
    confirm_rows(
        user_id,
        account_code,
        "admin_keyboards.confirm_delete",
        "delete_confirm",
    )
}

pub fn build_admin_reseller_delete_final_buttons(user_id: i64, account_code: i64) -> InlineRows {
    confirm_rows(
        user_id,
        account_code,
        "admin_keyboards.confirm_delete_final",
        "delete_final",
    )
}

pub fn build_admin_reseller_chpwd_confirm_buttons(user_id: i64, account_code: i64) -> InlineRows {
    confirm_rows(
        user_id,
        account_code,
        "admin_keyboards.confirm_password",
        "chpwd_confirm",
    )
}

pub fn btn_cardtocard_settings(settings: Option<&Settings>) -> InlineRows {
    let flag = |key: &str| settings.is_some_and(|settings| settings.flag(key));
    let auto_text = if flag("manual_auto_confirm") {
        tr("admin_keyboards.auto_confirm_on", &[])
    } else {
        tr("admin_keyboards.auto_confirm_off", &[])
    };
    let random_mode_text = if flag("manual_card_random_mode") {
        tr("admin_keyboards.random_card_on", &[])
    } else {
        tr("admin_keyboards.random_card_off", &[])
    };
    let visibility_text = if manual_card_safe_mode_only(settings) {
        tr("admin_keyboards.card_for_everyone", &[])
    } else {
        tr("admin_keyboards.card_for_safe_mode", &[])
    };
    let row = |text: String, data: &str| vec![InlineButton::inline(text, data)];
    vec![
        vec![
            InlineButton::inline(tr("admin_keyboards.add_card", &[]), "add_manual_card"),
            InlineButton::inline(tr("admin_keyboards.delete_card", &[]), "delete_manual_card"),
        ],
        row(tr("admin_keyboards.select_card", &[]), "select_active_card"),
        row(visibility_text, "toggle_manual_card_visibility"),
        row(random_mode_text, "toggle_manual_card_random_mode"),
        row(auto_text, "toggle_manual_auto_confirm"),
        row(tr("admin_keyboards.auto_confirm_rules", &[]), "maar_rules_menu"),
        row(tr("admin_keyboards.manual_card_limits", &[]), "set_manual_limits"),
        row(tr("admin_keyboards.auto_card", &[]), "auto_card_menu"),
        row(tr("admin_keyboards.crypto_limits", &[]), "set_crypto_limits"),
        row(
            tr("admin_keyboards.reseller_min_wallet", &[]),
            "set_reseller_min_wallet",
        ),
        row(tr("admin_keyboards.bonus_settings", &[]), "bonus_settings_menu"),
        row(tr("admin_keyboards.wallets", &[]), "wallet_management"),
        row(tr("admin_keyboards.tonpays_gateway", &[]), "tonpays_admin"),
        row(tr("admin_keyboards.ir_gateways", &[]), "irgw_admin"),
    ]
}

fn reply_rows(rows: &[&[&str]]) -> Vec<Vec<ReplyButton>> {
    rows.iter()
        .map(|row| row.iter().map(|key| create_button(tr(key, &[]))).collect())
        .collect()
}

pub fn panel_admin_buttons(webapp_url: &str) -> ReplyKeyboard {
    let mut rows = reply_rows(&[
        &["admin_menu.payment_settings", "admin_menu.stats"],
        &["admin_menu.panels", "admin_menu.settings"],
        &["admin_menu.discounts", "admin_menu.plans"],
        &["admin_menu.reseller_plans"],
        &["admin_menu.manage_user", "admin_menu.broadcast"],
        &["admin_menu.forward_broadcast"],
        &["admin_menu.deduct_balance", "admin_menu.add_balance"],
        &["admin_menu.group_charge", "admin_menu.reset_trials"],
        &["admin_menu.bulk_increase", "admin_menu.channel_lock"],
        &["admin_menu.log_channels", "admin_menu.backup"],
        &["admin_menu.migration"],
        &["admin_menu.bot_texts", "admin_menu.keyboard_buttons"],
        &["admin_menu.referral", "admin_menu.ready_links"],
    ]);
    let mut links = vec![styled_simple_webview_button(
        tr("admin_menu.docs", &[]),
        DOCS_URL,
        None,
    )];
    // A plain button, not a web view: a web app opened from the reply keyboard gets no
    // Telegram sign-in, so pressing it sends an inline web-view button instead.
    if webapp_url.starts_with("https://") {
        links.push(create_button(tr("admin_menu.web_panel", &[])));
    }
    rows.push(links);
    rows.push(vec![create_button("🏠")]);
    ReplyKeyboard::resized(rows)
}

pub fn panel_xui_buttons() -> ReplyKeyboard {
    ReplyKeyboard::resized(reply_rows(&[
        &["admin_keyboards.panels_status", "admin_keyboards.add_panel"],
        &["common.back_to_panel"],
    ]))
}

pub fn panel_back() -> ReplyKeyboard {
    ReplyKeyboard::resized(reply_rows(&[&["common.back_to_panel"]]))
}

pub fn home_back() -> ReplyKeyboard {
    ReplyKeyboard::resized(vec![vec![create_button("🏠")]])
}
