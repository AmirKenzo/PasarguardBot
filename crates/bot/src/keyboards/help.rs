use pgb_core::i18n::tr;
use pgb_domain::repo::help_buttons;
use pgb_services::Ctx;

use super::common::{build_help_button, styled_webview_button};
use super::markup::{InlineButton, InlineRows};
use crate::shared::utils::miniapp::{miniapp_deeplink, miniapp_ready};

pub const HELP_BUTTONS_PANEL_PATH: &str = "/panel/help-buttons";

fn default_download_rows() -> InlineRows {
    vec![
        vec![InlineButton::inline(
            tr("help.downloads_header", &[]),
            "no_action",
        )],
        vec![
            InlineButton::inline("Hiddify", "Download_hiddifyapp"),
            InlineButton::inline("V2rayNG", "Download_v2rayng"),
        ],
        vec![
            InlineButton::inline("V2rayN", "Download_v2rayn"),
            InlineButton::inline("Nekoray (Throne)", "Download_Throne"),
        ],
        vec![
            InlineButton::inline("Streisand", "IOS_streisand"),
            InlineButton::inline("FairVPN", "IOS_fairvpn"),
        ],
        vec![InlineButton::inline("Happ Android", "Download_happandroid")],
    ]
}

pub async fn get_help_buttons(ctx: &Ctx, user_id: Option<i64>) -> InlineRows {
    let db = &ctx.app.db;
    let mut rows: InlineRows = Vec::new();
    let mut current_row = Vec::new();
    let mut previous: Option<i64> = None;
    for button in help_buttons::get_all_buttons(db).await {
        let Some(built) = build_help_button(&button) else {
            continue;
        };
        if previous.is_some_and(|prev| button.button_number != prev + 1) && !current_row.is_empty() {
            rows.push(std::mem::take(&mut current_row));
        }
        current_row.push(built);
        previous = Some(button.button_number);
    }
    if !current_row.is_empty() {
        rows.push(current_row);
    }

    if rows.is_empty() && help_buttons::download_app_get_all(db, false).await.is_empty() {
        rows = default_download_rows();
    }
    let webapp_url = &ctx.app.config.webapp_url;
    if user_id.is_some_and(|id| id != 0 && ctx.app.config.admin_ids.contains(&id))
        && miniapp_ready(webapp_url)
    {
        rows.push(vec![styled_webview_button(
            tr("help.settings_button", &[]),
            miniapp_deeplink(webapp_url, HELP_BUTTONS_PANEL_PATH),
            None,
        )]);
    }
    rows
}
