use serde::Serialize;

use crate::extract::UploadFile;
use crate::validate::Validate;

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceAuthRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct IrGatewayMethod {
    pub key: String,
    pub title: String,
    pub sandbox: bool,
    pub deposit_min: i64,
    pub deposit_max: i64,
    pub bonus_percent: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceMethodsResponse {
    pub ok: bool,
    pub pay_mode: bool,
    pub arz_mode: bool,
    pub cart_sta: bool,
    pub auto_cart: bool,
    pub manual_deposit_min: i64,
    pub manual_deposit_max: i64,
    pub auto_deposit_min: i64,
    pub auto_deposit_max: i64,
    pub crypto_deposit_min: i64,
    pub crypto_deposit_max: i64,
    pub card_number: Option<String>,
    pub card_name: Option<String>,
    pub auto_card_number: Option<String>,
    pub auto_card_name: Option<String>,
    pub manual_bonus_percent: i64,
    pub auto_bonus_percent: i64,
    pub crypto_bonus_percent: i64,
    pub stars_bonus_percent: i64,
    pub arz_usd: i64,
    pub arz_trx: i64,
    pub arz_ton: i64,
    pub arz_pol: i64,
    pub arz_nano: i64,
    pub phone_verify_required: bool,
    pub tonpays_enabled: bool,
    #[model(default = "standard")]
    pub tonpays_mode: String,
    pub tonpays_deposit_min: i64,
    pub tonpays_deposit_max: i64,
    pub tonpays_bonus_percent: i64,
    pub ir_gateways: Vec<IrGatewayMethod>,
    pub crypto_currencies: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalancePhoneRequestResponse {
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceAmountRequest {
    #[field(ge = 1)]
    pub amount: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceDepositManualResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub card_number: Option<String>,
    pub card_name: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceDepositManualReceiptResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct BalanceManualReceiptForm {
    pub amount: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub file: UploadFile,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceDepositAutoResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub order_id: Option<i64>,
    pub amount_irt: Option<i64>,
    pub amount_rial: Option<i64>,
    pub card_number: Option<String>,
    pub card_name: Option<String>,
    pub expires_at: Option<i64>,
    pub created_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceAutoCardStatusRequest {
    #[field(ge = 1)]
    pub order_id: i64,
    #[field(ge = 1)]
    pub amount_irt: i64,
    #[field(ge = 1)]
    pub created_at: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceStatusResponse {
    pub ok: bool,
    pub status: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceDepositCryptoRequest {
    #[field(ge = 1)]
    pub amount: i64,
    pub currency: String,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceDepositCryptoResponse {
    pub ok: bool,
    pub order_id: Option<i64>,
    pub wallet_address: Option<String>,
    pub amount_crypto: Option<String>,
    pub amount_irt: Option<i64>,
    pub currency: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceDepositStarsResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub tx_id: Option<i64>,
    pub invoice_no: Option<String>,
    pub amount_irt: Option<i64>,
    pub stars: Option<i64>,
    pub usd_rate_irt: Option<i64>,
    pub star_price_irt: Option<f64>,
    pub invoice_url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceTonPaysInvoiceRequest {
    #[field(ge = 1)]
    pub invoice: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct BalanceTonPaysReceiptForm {
    pub invoice: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    pub file: UploadFile,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TonPaysInvoiceView {
    pub id: i64,
    pub invoice_id: Option<String>,
    pub mode: String,
    pub amount: i64,
    pub final_amount: Option<i64>,
    pub status: String,
    pub status_label: String,
    pub invoice_url: Option<String>,
    pub web_invoice_url: Option<String>,
    pub card_number: Option<String>,
    pub card_name: Option<String>,
    pub receipt_sent: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceTonPaysInvoiceResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub invoice: Option<TonPaysInvoiceView>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceIrGatewayDepositRequest {
    #[field(min_length = 1, max_length = 20)]
    pub gateway: String,
    #[field(ge = 1)]
    pub amount: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceIrGatewayOpenRequest {
    #[field(min_length = 1, max_length = 20)]
    pub gateway: String,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct BalanceIrGatewayPaymentRequest {
    #[field(ge = 1)]
    pub payment: i64,
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct IrGatewayPaymentView {
    pub id: i64,
    pub gateway: String,
    pub gateway_title: String,
    pub order_id: String,
    pub amount: i64,
    pub status: String,
    pub status_label: String,
    pub sandbox: bool,
    pub payment_url: Option<String>,
    pub ref_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct BalanceIrGatewayPaymentResponse {
    pub ok: bool,
    pub message: Option<String>,
    pub payment: Option<IrGatewayPaymentView>,
    pub error: Option<String>,
}
