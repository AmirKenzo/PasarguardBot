use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Default, Serialize)]
pub struct WebAppTransactionItem {
    pub id: String,
    pub type_key: String,
    pub currency: Option<String>,
    pub amount: i64,
    pub status: String,
    pub created_at: i64,
    pub emoji: String,
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppTransactionsRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 10, ge = 1, le = 50)]
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppTransactionsResponse {
    pub ok: bool,
    pub transactions: Vec<WebAppTransactionItem>,
    pub total: i64,
    #[model(default = 1)]
    pub page: i64,
    #[model(default = 10)]
    pub limit: i64,
    pub total_pages: i64,
    pub error: Option<String>,
}
