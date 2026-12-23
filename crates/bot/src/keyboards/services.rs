use pgb_core::i18n::tr;
use pgb_domain::models::{Panels, Service, Settings};
use pgb_domain::repo::{panels, plans};
use pgb_services::Ctx;
use pgb_services::webapp::panel_settings::{
    panel_button_enabled, panel_has_time_plans, panel_has_volume_plans,
};

use super::common::{
    build_telegram_button_style, keyboard_button_plain, styled_callback_button, styled_copy_button,
    styled_webview_button,
};
use super::markup::{InlineButton, InlineRows};
use crate::plugins::user::support::report_button_data;

#[derive(Debug, Clone, Copy, Default)]
pub struct ServiceButtonsOptions<'a> {
    pub admin: bool,
    pub link: Option<&'a str>,
    pub status: Option<&'a str>,
}

pub async fn create_inline_service_buttons(
    ctx: &Ctx,
    service: &Service,
    panel: &Panels,
    settings: Option<&Settings>,
    options: ServiceButtonsOptions<'_>,
) -> anyhow::Result<InlineRows> {
    let db = &ctx.app.db;
    let fetched = panels::get_panel_by_code(db, panel.code).await?;
    let get_panel = fetched.as_ref().unwrap_or(panel);
    let code = service.code;
    let admin = options.admin;
    let flag = |key: &str| settings.is_some_and(|settings| settings.flag(key));
    let enabled = |attr: &str| panel_button_enabled(get_panel, attr);

    let (change_sub_text, change_sub_style) = keyboard_button_plain(db, "in.ms.change_sub").await;
    let (change_link_text, change_link_style) = keyboard_button_plain(db, "in.ms.change_link").await;
    let (copy_link_text, copy_link_style) = keyboard_button_plain(db, "in.ms.copy_link").await;
    let (info_text, info_style) = keyboard_button_plain(db, "in.ms.info").await;
    let (extra_volume_text, extra_volume_style) = keyboard_button_plain(db, "in.ms.extra_volume").await;
    let (extend_time_text, extend_time_style) = keyboard_button_plain(db, "in.ms.extend_time").await;
    let (extend_service_text, extend_service_style) = keyboard_button_plain(db, "in.ms.extend_service").await;
    let (qrcode_text, qrcode_style) = keyboard_button_plain(db, "in.ms.qrcode").await;
    let (transfer_text, transfer_style) = keyboard_button_plain(db, "in.ms.transfer_config").await;
    let (other_links_text, other_links_style) = keyboard_button_plain(db, "in.ms.other_links").await;
    let (show_clients_text, show_clients_style) = keyboard_button_plain(db, "in.ms.show_clients").await;
    let (usage_chart_text, usage_chart_style) = keyboard_button_plain(db, "in.ms.usage_chart").await;
    let (delete_service_text, delete_service_style) = keyboard_button_plain(db, "in.ms.delete_service").await;
    let (back_text, back_style) = keyboard_button_plain(db, "in.ms.back_to_services").await;

    let link = options.link.unwrap_or("None");
    let change_sub = styled_callback_button(
        change_sub_text,
        format!("ChangeSub:{}:{code}", panel.code),
        change_sub_style,
    );
    let change_link = styled_callback_button(
        change_link_text,
        format!("ChangeLink:{}:{code}", panel.code),
        change_link_style,
    );
    let web = styled_webview_button(info_text, link, info_style);
    let copy_link = styled_copy_button(copy_link_text, link, copy_link_style);

    let mut is_fair_usage_plan = false;
    if let Some(size) = service.package_size.filter(|size| *size != 0) {
        let gb = size as f64 / 1024f64.powi(3);
        if let Some(plan) = plans::get_plan_by_volume_for_display(db, gb, panel.code).await {
            is_fair_usage_plan = matches!(plan.plan_type.as_str(), "fair_usage" | "fair");
        }
    }
    let is_test_service = service.is_test == Some(true);

    let extra_volume = || {
        styled_callback_button(
            extra_volume_text.clone(),
            format!("KharidSize:{code}"),
            extra_volume_style.clone(),
        )
    };
    let extend_time = || {
        styled_callback_button(
            extend_time_text.clone(),
            format!("KharidZaman:{code}"),
            extend_time_style.clone(),
        )
    };
    let extend_service = || {
        styled_callback_button(
            extend_service_text.clone(),
            format!("TamdidVPN_{code}"),
            extend_service_style.clone(),
        )
    };
    let qrcode = || {
        styled_callback_button(
            qrcode_text.clone(),
            format!("getQrcode:{code}"),
            qrcode_style.clone(),
        )
    };
    let transfer = || {
        styled_callback_button(
            transfer_text.clone(),
            format!("TransferConfig:{code}"),
            transfer_style.clone(),
        )
    };
    let other_links = || {
        styled_callback_button(
            other_links_text.clone(),
            format!("othersSubLinks:{code}"),
            other_links_style.clone(),
        )
    };
    let show_clients = || {
        styled_callback_button(
            show_clients_text.clone(),
            format!("showClients:{code}"),
            show_clients_style.clone(),
        )
    };
    let usage_chart = || {
        styled_callback_button(
            usage_chart_text.clone(),
            format!("UsageChart:{code}:7:0"),
            usage_chart_style.clone(),
        )
    };

    let mut active: Vec<InlineButton> = Vec::new();
    if admin {
        if !is_test_service {
            if !is_fair_usage_plan && panel_has_volume_plans(get_panel) {
                active.push(extra_volume());
            }
            if panel_has_time_plans(get_panel) {
                active.push(extend_time());
            }
            active.push(extend_service());
        }
        active.push(qrcode());
        active.push(transfer());
        active.push(other_links());
        if get_panel.kind().supports_client_list() {
            active.push(show_clients());
        }
        if get_panel.kind().supports_usage_chart() {
            active.push(usage_chart());
        }
    } else {
        if !is_test_service {
            if flag("upg_mode")
                && enabled("btn_hajm")
                && !is_fair_usage_plan
                && panel_has_volume_plans(get_panel)
            {
                active.push(extra_volume());
            }
            if flag("extension_mode") && enabled("btn_zaman") && panel_has_time_plans(get_panel) {
                active.push(extend_time());
            }
            if flag("tamdid_mode") && enabled("btn_tamdid") {
                active.push(extend_service());
            }
        }
        if flag("qr_mode") && enabled("btn_qr") {
            active.push(qrcode());
        }
        if flag("transfer_config_mode") && enabled("btn_transfer") {
            active.push(transfer());
        }
        if flag("other_links_mode") && enabled("btn_other_links") {
            active.push(other_links());
        }
        if flag("client_list_mode") && enabled("btn_clients") {
            active.push(show_clients());
        }
        if flag("usage_chart_mode") && enabled("btn_usage_chart") {
            active.push(usage_chart());
        }
    }
    let active_rows: InlineRows = active.chunks(2).map(<[InlineButton]>::to_vec).collect();

    let mut back_rows: InlineRows = Vec::new();
    if admin {
        back_rows.push(vec![styled_callback_button(
            tr("service_admin.toggle", &[]),
            format!("AdminConfigToggle:{code}"),
            None,
        )]);
        back_rows.push(vec![
            styled_callback_button(
                tr("service_admin.volume", &[]),
                format!("AdminConfigVolume:{code}"),
                None,
            ),
            styled_callback_button(
                tr("service_admin.time", &[]),
                format!("AdminConfigTime:{code}"),
                None,
            ),
        ]);
        back_rows.push(vec![styled_callback_button(
            tr("service_admin.delete", &[]),
            format!("DeleteServiceAdmin:{code}"),
            None,
        )]);
        let service_id = service.id.map_or_else(|| "None".to_string(), |id| id.to_string());
        back_rows.push(vec![styled_callback_button(
            tr("service_admin.back_to_list", &[]),
            format!("BackToServiceListAdmin:{service_id}"),
            None,
        )]);
    } else {
        let status = options.status;
        if flag("del_service_mode")
            && enabled("btn_del_service")
            && matches!(status, Some("disabled" | "expired" | "limited"))
        {
            tracing::debug!("Delete Config User Enable For: {code}");
            back_rows.push(vec![styled_callback_button(
                delete_service_text,
                format!("DeleteService:{code}"),
                delete_service_style,
            )]);
        }
        back_rows.push(vec![styled_callback_button(
            back_text,
            "BackToServiceList",
            back_style,
        )]);
    }

    let mut first_row = Vec::new();
    if admin || (flag("change_link_mode") && enabled("btn_change_link")) {
        first_row.push(change_link);
    }
    if admin || (flag("sub_mode") && enabled("btn_change_sub")) {
        first_row.push(change_sub);
    }
    if admin || (flag("copy_link_mode") && enabled("btn_copy_link")) {
        first_row.push(copy_link);
    }

    let mut rows: InlineRows = Vec::new();
    if !first_row.is_empty() {
        rows.push(first_row);
    }
    if admin || (flag("info_mode") && enabled("btn_info")) {
        rows.push(vec![web]);
    }
    if !admin {
        let style = match options.status {
            Some("active" | "on_hold") => Some("success"),
            Some("expired" | "limited") => Some("danger"),
            _ => None,
        };
        rows.push(vec![styled_callback_button(
            tr("support.report_button", &[]),
            report_button_data(code),
            build_telegram_button_style(style, None),
        )]);
    }
    rows.extend(active_rows);
    rows.extend(back_rows);
    Ok(rows)
}
