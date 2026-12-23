use serde::Serialize;
use serde_json::{Map, Value};

use super::common::PanelRequest;
use crate::validate::Validate;

pub use pgb_services::theme::pack::{
    ButtonInfo as ThemePackButtonInfo, ImportInfo as ThemePackImportInfo,
    LibraryEntry as ThemePackLibraryEntry, PackItem as ThemePackItem, SectionInfo as ThemePackSection,
    TextInfo as ThemePackTextInfo,
};

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ThemePackOverviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub packs: Vec<ThemePackLibraryEntry>,
    pub texts: Vec<ThemePackTextInfo>,
    pub buttons: Vec<ThemePackButtonInfo>,
    pub text_sections: Vec<ThemePackSection>,
    pub button_sections: Vec<String>,
    pub layout_customized: bool,
    pub last_import: Option<ThemePackImportInfo>,
}

#[derive(Debug, Clone, Validate)]
pub struct ThemePackCreateRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default = "", max_length = 100)]
    pub name: String,
    #[field(default, max_length = 2000)]
    pub text_keys: Vec<String>,
    #[field(default, max_length = 2000)]
    pub button_keys: Vec<String>,
    #[field(default = false)]
    pub include_layout: bool,
    #[field(default = true)]
    pub include_icons: bool,
    #[field(default = false)]
    pub include_defaults: bool,
}

#[derive(Debug, Clone, Validate)]
pub struct ThemePackIdRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(ge = 1)]
    pub pack_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct ThemePackSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(ge = 1)]
    pub pack_id: Option<i64>,
    #[field(default = "", max_length = 100)]
    pub name: String,
    #[field(default)]
    pub pack: Map<String, Value>,
    #[field(default = false)]
    pub strict: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ThemePackSaveResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub pack_id: Option<i64>,
    pub dropped: Vec<ThemePackItem>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ThemePackDetailResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub pack: Option<ThemePackLibraryEntry>,
    pub data: Map<String, Value>,
    pub file_name: String,
}

#[derive(Debug, Clone, Validate)]
pub struct ThemePackPreviewRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(ge = 1)]
    pub pack_id: Option<i64>,
    pub pack: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ThemePackPreviewResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub name: String,
    pub source: Map<String, Value>,
    pub items: Vec<ThemePackItem>,
}

#[derive(Debug, Clone, Validate)]
pub struct ThemePackApplyRequest {
    #[field(flatten)]
    pub source: ThemePackPreviewRequest,
    #[field(max_length = 2000)]
    pub item_ids: Option<Vec<String>>,
    #[field(default = "merge", max_length = 10)]
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct ThemePackApplyResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub applied: i64,
    pub reset: i64,
    pub import_id: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct ThemePackCurrentRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    #[field(default, max_length = 2000)]
    pub text_keys: Vec<String>,
    #[field(default, max_length = 2000)]
    pub button_keys: Vec<String>,
    #[field(default = false)]
    pub include_layout: bool,
}
