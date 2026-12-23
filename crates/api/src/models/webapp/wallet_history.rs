use pgb_domain::models::WalletLedgerEntry;
use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Serialize)]
pub struct WebAppWalletEntry {
    pub id: i64,
    pub delta: i64,
    pub balance_after: Option<i64>,
    pub reason: String,
    pub ref_type: Option<String>,
    pub ref_id: Option<String>,
    pub created_at: i64,
}

impl From<WalletLedgerEntry> for WebAppWalletEntry {
    fn from(row: WalletLedgerEntry) -> Self {
        Self {
            id: row.id,
            delta: row.delta,
            balance_after: row.balance_after,
            reason: row.reason,
            ref_type: row.ref_type,
            ref_id: row.ref_id,
            created_at: row.created_at,
        }
    }
}

#[derive(Debug, Clone, Default, Validate)]
pub struct WebAppWalletHistoryRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 20, ge = 1, le = 50)]
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct WebAppWalletHistoryResponse {
    pub ok: bool,
    pub entries: Vec<WebAppWalletEntry>,
    pub total: i64,
    #[model(default = 1)]
    pub page: i64,
    #[model(default = 20)]
    pub limit: i64,
    pub total_pages: i64,
    pub error: Option<String>,
}
