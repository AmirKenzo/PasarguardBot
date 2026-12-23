use serde::Serialize;

use crate::validate::Validate;

#[derive(Debug, Clone, Default, Validate)]
pub struct PanelRequest {
    pub session_token: Option<String>,
    pub init_data: Option<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PagedRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = 1, ge = 1)]
    pub page: i64,
    #[field(default = 25, ge = 1, le = 100)]
    pub limit: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, crate::Model)]
pub struct PageMeta {
    pub total: i64,
    #[model(default = 1)]
    pub page: i64,
    #[model(default = 25)]
    pub limit: i64,
    pub total_pages: i64,
}

pub fn page_meta(total: i64, page: i64, limit: i64) -> PageMeta {
    let limit = limit.max(1);
    PageMeta {
        total,
        page,
        limit,
        total_pages: (total + limit - 1).div_euclid(limit),
    }
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ActionResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
}
