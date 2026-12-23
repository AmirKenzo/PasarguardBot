use std::collections::HashSet;

use pgb_core::i18n::fa_with;
use pgb_panel::PanelDateTime;

use super::base::{ParsedMigration, ParsedPanel, ParsedService, ParsedUser, SourceAdapter, as_int};
use super::sql_dump::{col, iter_insert_rows};

const PASARGUARD_PANEL_TYPE: &str = "pasarguard";

pub const ADAPTER: SourceAdapter = SourceAdapter {
    slug: "ddbot",
    name_key: "migration.ddbot",
    parse,
};

fn as_amount(value: Option<&str>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    let text = value.trim().replace('_', "");
    if let Ok(number) = text.parse::<i64>() {
        return number;
    }
    let plain = text.strip_prefix(['+', '-']).unwrap_or(&text);
    if !plain.is_empty()
        && plain.bytes().any(|b| b.is_ascii_digit())
        && plain.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && plain.bytes().filter(|b| *b == b'.').count() <= 1
    {
        let whole = plain.split('.').next().unwrap_or_default();
        let magnitude = if whole.is_empty() {
            0
        } else {
            whole.parse::<i64>().unwrap_or(0)
        };
        return if text.starts_with('-') {
            -magnitude
        } else {
            magnitude
        };
    }
    match text.parse::<f64>() {
        Ok(number) if number.is_finite() => number.trunc() as i64,
        _ => 0,
    }
}

fn as_timestamp(value: Option<&str>) -> Option<i64> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(number) = value.parse::<i64>() {
        return Some(number);
    }
    if value.parse::<f64>().is_ok() {
        return None;
    }
    PanelDateTime::parse_str(value).map(|parsed| parsed.timestamp())
}

fn username_candidates(values: &[Option<&str>]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let candidate = value.unwrap_or_default().trim();
        if candidate.is_empty() || !seen.insert(candidate) {
            continue;
        }
        out.push(candidate.to_string());
    }
    out
}

fn parse(sql_text: &str) -> Result<ParsedMigration, String> {
    let mut parsed = ParsedMigration::new(ADAPTER.slug, ADAPTER.display_name());
    parse_users(sql_text, &mut parsed)?;
    let accepted = parse_panels(sql_text, &mut parsed)?;
    parse_services(sql_text, &mut parsed, &accepted)?;
    Ok(parsed)
}

fn parse_users(sql_text: &str, parsed: &mut ParsedMigration) -> Result<(), String> {
    for row in iter_insert_rows(sql_text, "user")? {
        let Some(telegram_id) = as_int(col(&row, "id")) else {
            continue;
        };
        parsed.users.push(ParsedUser {
            telegram_id,
            amount: as_amount(col(&row, "balance")),
            time_s: as_timestamp(col(&row, "created_at")),
        });
    }
    Ok(())
}

fn parse_panels(sql_text: &str, parsed: &mut ParsedMigration) -> Result<HashSet<String>, String> {
    let mut accepted = HashSet::new();
    for row in iter_insert_rows(sql_text, "panel")? {
        let source_id = col(&row, "id").unwrap_or_default();
        let panel_type = col(&row, "type").unwrap_or_default().trim().to_lowercase();
        let name = col(&row, "server_name").unwrap_or_default().trim();
        let base_url = col(&row, "server_url")
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/');
        let username = col(&row, "server_username").unwrap_or_default().trim();
        let password = col(&row, "server_password").unwrap_or_default();

        if panel_type != PASARGUARD_PANEL_TYPE
            || source_id.is_empty()
            || base_url.is_empty()
            || username.is_empty()
        {
            parsed.skipped_panels += 1;
            continue;
        }

        accepted.insert(source_id.to_string());
        parsed.panels.push(ParsedPanel {
            source_id: source_id.to_string(),
            name: if name.is_empty() {
                fa_with("migration.ddbot_panel", &[("id", &source_id)])
            } else {
                name.to_string()
            },
            base_url: base_url.to_string(),
            username: username.to_string(),
            password: password.to_string(),
        });
    }
    Ok(accepted)
}

fn parse_services(
    sql_text: &str,
    parsed: &mut ParsedMigration,
    accepted: &HashSet<String>,
) -> Result<(), String> {
    for row in iter_insert_rows(sql_text, "subscription")? {
        let source_panel_id = col(&row, "server_id").filter(|id| accepted.contains(*id));
        let owner_id = as_int(col(&row, "user_id"));
        let candidates = username_candidates(&[col(&row, "username"), col(&row, "uuid")]);

        let (Some(source_panel_id), Some(owner_id)) = (source_panel_id, owner_id) else {
            parsed.skipped_services += 1;
            continue;
        };
        if candidates.is_empty() {
            parsed.skipped_services += 1;
            continue;
        }

        parsed.services.push(ParsedService {
            source_panel_id: source_panel_id.to_string(),
            owner_id,
            username_candidates: candidates,
            created_at: as_timestamp(col(&row, "insert_date")),
            enabled: col(&row, "delete_requested").is_none(),
        });
    }
    Ok(())
}
