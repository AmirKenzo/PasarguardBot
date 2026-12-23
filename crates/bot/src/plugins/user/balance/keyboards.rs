use crate::keyboards::registry::static_text;
use grammers_tl_types as tl;
use pgb_services::Ctx;
use pgb_telegram::markup::{Button, build_reply_markup};

use crate::keyboards::InlineRows;
use crate::keyboards::balance::{
    balance_back_home_button, balance_flow_cancel_rows, balance_send_receipt_button,
};
use crate::keyboards::common::{build_telegram_button_style, styled_copy_button, styled_url_button};
use crate::plugins::user::balance::texts;

const TON_BUTTON_ICON: i64 = 5305626186544599263;

pub async fn balance_amount_error_rows(ctx: &Ctx) -> InlineRows {
    vec![vec![balance_back_home_button(ctx).await]]
}

pub async fn manual_card_channel_info_rows(ctx: &Ctx) -> InlineRows {
    let mut rows = vec![vec![balance_send_receipt_button(ctx).await]];
    rows.extend(balance_flow_cancel_rows(ctx).await);
    rows
}

pub fn tonkeeper_transfer_url(wallet_address: &str, amount_ton: f64) -> String {
    let nanotons = (amount_ton * 1e9) as i64;
    format!("https://app.tonkeeper.com/transfer/{wallet_address}?amount={nanotons}")
}

pub fn tonkeeper_usdt_transfer_url(wallet_address: &str, amount_usdt: f64, jetton_master: &str) -> String {
    let units = (amount_usdt * 1_000_000.0).round() as i64;
    format!("https://app.tonkeeper.com/transfer/{wallet_address}?amount={units}&jetton={jetton_master}")
}

pub fn crypto_copy_markup(amount: &str, wallet_address: &str, open_url: Option<(&str, &str)>) -> InlineRows {
    let mut rows = vec![
        vec![styled_copy_button(
            static_text(texts::COPY_AMOUNT_LABEL),
            amount,
            None,
        )],
        vec![styled_copy_button(
            static_text(texts::COPY_WALLET_LABEL),
            wallet_address,
            None,
        )],
    ];
    if let Some((url, label)) = open_url {
        let style = build_telegram_button_style(Some("primary"), Some(TON_BUTTON_ICON));
        let label = if label.is_empty() {
            static_text(texts::OPEN_TONKEEPER_LABEL)
        } else {
            label
        };
        rows.push(vec![styled_url_button(label, url, style)]);
    }
    rows
}

pub fn request_phone_keyboard() -> anyhow::Result<tl::enums::ReplyMarkup> {
    let rows = vec![vec![
        Button::request_phone(static_text("balance.share_phone_button"))
            .resize(true)
            .single_use(true),
    ]];
    Ok(build_reply_markup(&rows)?)
}
