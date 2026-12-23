pub const BALANCE_FLOW_MSG_STEP: &str = "balance_flow_msg_id";
pub const DIRECT_PAY_ACTIVE_KEY: &str = "direct_pay_active";
pub const STEP_CONF_NUMBER: &str = "conf_number";

pub const STEP_CART_B_CART: &str = "cart_b_cart";
pub const STEP_CART_B_CART_AMOUNT: &str = "cart_b_cart_amount";
pub const STEP_CART_B_CART2: &str = "cart_b_cart2";
pub const STEP_MABLAGH_SHARJ: &str = "mablagh_sharj";
pub const STEP_AUTO_CARD_2: &str = "AutoCardToCard_2";
pub const STEP_CRYPTO_TRX_2: &str = "CryptoPayments_TRX_2";
pub const STEP_CRYPTO_USDT_TRC20_2: &str = "CryptoPayments_USDT_2";
pub const STEP_CRYPTO_USDT_TON_2: &str = "CryptoPayments_USDT_TON_2";
pub const STEP_CRYPTO_USDT_BEP20_2: &str = "CryptoPayments_USDT_BEP20_2";
pub const STEP_CRYPTO_TON_2: &str = "CryptoPayments_TON_2";
pub const STEP_CRYPTO_POL_2: &str = "CryptoPayments_POL_2";
pub const STEP_CRYPTO_NANO_2: &str = "CryptoPayments_NANO_2";
pub const STEP_STARS_2: &str = "StarsPayment_2";
pub const STEP_TONPAYS_2: &str = "TonPaysPayment_2";
pub const STEP_TONPAYS_RECEIPT: &str = "TonPaysPayment_receipt";
pub const STEP_IR_GATEWAY_2: &str = "IrGatewayPayment_2";
pub const STEP_HOME: &str = "home";
pub const STEP_START: &str = "start";

pub const BALANCE_FLOW_CANCEL_STEPS: [&str; 15] = [
    STEP_CART_B_CART_AMOUNT,
    STEP_CART_B_CART2,
    STEP_MABLAGH_SHARJ,
    STEP_AUTO_CARD_2,
    STEP_CRYPTO_TRX_2,
    STEP_CRYPTO_USDT_TRC20_2,
    STEP_CRYPTO_USDT_TON_2,
    STEP_CRYPTO_USDT_BEP20_2,
    STEP_CRYPTO_TON_2,
    STEP_CRYPTO_POL_2,
    STEP_CRYPTO_NANO_2,
    STEP_STARS_2,
    STEP_TONPAYS_2,
    STEP_TONPAYS_RECEIPT,
    STEP_IR_GATEWAY_2,
];

pub const NAV_COMMAND_PREFIXES: [&str; 2] = ["/start", "/panel"];

pub const CALLBACK_AUTO_CARD: &str = "AutoCardToCard";
pub const CALLBACK_CRYPTO: &str = "CryptoPayments";
pub const CALLBACK_CRYPTO_TRX: &str = "CryptoPayments_TRX";
pub const CALLBACK_CRYPTO_USDT_TRC20: &str = "CryptoPayments_USDT";
pub const CALLBACK_CRYPTO_USDT_TON: &str = "CryptoPayments_USDT_TON";
pub const CALLBACK_CRYPTO_USDT_BEP20: &str = "CryptoPayments_USDT_BEP20";
pub const CALLBACK_CRYPTO_TON: &str = "CryptoPayments_TON";
pub const CALLBACK_CRYPTO_POL: &str = "CryptoPayments_POL";
pub const CALLBACK_CRYPTO_NANO: &str = "CryptoPayments_NANO";
pub const CALLBACK_STARS: &str = "StarsPayment";
pub const CALLBACK_CART_PAYMENT: &str = "cart_payment";
pub const CALLBACK_CART_PAYMENT_SENDPHOTO: &str = "cart_payment_sendphoto";
pub const CALLBACK_FLOW_CANCEL: &str = "balance_flow_cancel";
pub const CALLBACK_RETURN_HOME: &[u8] = b"balance_return_home";
pub const CALLBACK_BACK_TO_BALANCE: &str = "back_to_balance";
pub const CALLBACK_CART_B_CART: &str = "cart_b_cart";
pub const CALLBACK_TONPAYS: &str = "TonPaysPayment";
pub const CALLBACK_TONPAYS_CHECK_PREFIX: &str = "tonpays_check:";
pub const CALLBACK_TONPAYS_CARD_PREFIX: &str = "tonpays_card:";
pub const CALLBACK_TONPAYS_RECEIPT_PREFIX: &str = "tonpays_receipt:";
pub const TONPAYS_RECEIPT_DATA_KEY: &str = "tonpays_receipt_invoice";
pub const CALLBACK_IR_GATEWAY_PREFIX: &str = "irgw_pay:";
pub const CALLBACK_IR_GATEWAY_CHECK_PREFIX: &str = "irgw_check:";
pub const IR_GATEWAY_KEY_DATA: &str = "irgw_key";

pub const CHARGE_COMMAND: &str = "/charge";
