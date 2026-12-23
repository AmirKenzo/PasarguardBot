use serde::Serialize;

use super::common::PanelRequest;
use crate::validate::Validate;

pub const DESTINATION_TYPES: [&str; 2] = ["channel", "supergroup"];

#[derive(Debug, Clone, Serialize)]
pub struct PanelChannelRow {
    pub id: i64,
    pub title: Option<String>,
    pub link: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PanelLogChannelRow {
    pub id: i64,
    pub log_type: String,
    pub chat_id: Option<i64>,
    pub topic_id: Option<i64>,
    pub destination_type: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, crate::Model)]
pub struct PanelChannelsResponse {
    #[model(default = true)]
    pub ok: bool,
    pub error: Option<String>,
    pub channels: Vec<PanelChannelRow>,
    pub log_channels: Vec<PanelLogChannelRow>,
    pub log_types: Vec<String>,
    #[model(default = DESTINATION_TYPES.iter().map(|kind| kind.to_string()).collect::<Vec<_>>())]
    pub destination_types: Vec<String>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelChannelCreateRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub channel_id: i64,
    #[field(min_length = 1, max_length = 100)]
    pub title: String,
    #[field(min_length = 1, max_length = 100)]
    pub link: String,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelChannelDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub channel_id: i64,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelLogChannelSaveRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub log_type: String,
    #[field(default = "channel")]
    pub destination_type: String,
    pub chat_id: i64,
    pub topic_id: Option<i64>,
}

#[derive(Debug, Clone, Validate)]
pub struct PanelLogChannelDeleteRequest {
    #[field(flatten)]
    pub auth: PanelRequest,
    pub log_id: i64,
}
