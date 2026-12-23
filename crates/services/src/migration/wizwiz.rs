use pgb_core::i18n::fa_with;
use std::collections::HashSet;

use super::base::{
    ParsedMigration, ParsedPanel, ParsedService, ParsedUser, SourceAdapter, as_int, non_empty_candidates,
};
use super::sql_dump::{col, iter_insert_rows};

const PASARGUARD_PANEL_TYPE: &str = "pasarguard";

pub const ADAPTER: SourceAdapter = SourceAdapter {
    slug: "wizwiz",
    name_key: "migration.wizwiz",
    parse,
};

fn parse(sql_text: &str) -> Result<ParsedMigration, String> {
    let mut parsed = ParsedMigration::new(ADAPTER.slug, ADAPTER.display_name());
    parse_users(sql_text, &mut parsed)?;
    let accepted = parse_panels(sql_text, &mut parsed)?;
    parse_services(sql_text, &mut parsed, &accepted)?;
    Ok(parsed)
}

fn parse_users(sql_text: &str, parsed: &mut ParsedMigration) -> Result<(), String> {
    for row in iter_insert_rows(sql_text, "users")? {
        let Some(telegram_id) = as_int(col(&row, "userid")) else {
            continue;
        };
        parsed.users.push(ParsedUser {
            telegram_id,
            amount: as_int(col(&row, "wallet")).unwrap_or(0),
            time_s: as_int(col(&row, "date")),
        });
    }
    Ok(())
}

fn parse_panels(sql_text: &str, parsed: &mut ParsedMigration) -> Result<HashSet<String>, String> {
    let mut accepted = HashSet::new();
    for row in iter_insert_rows(sql_text, "server_config")? {
        let source_id = col(&row, "id").unwrap_or_default();
        let panel_type = col(&row, "type").unwrap_or_default().trim().to_lowercase();
        let base_url = col(&row, "panel_url")
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/');
        let username = col(&row, "username").unwrap_or_default().trim();
        let password = col(&row, "password").unwrap_or_default();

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
            name: fa_with("migration.wizwiz_panel", &[("id", &source_id)]),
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
    for row in iter_insert_rows(sql_text, "orders_list")? {
        let server_id = col(&row, "server_id");
        let owner_id = as_int(col(&row, "userid"));
        let candidates = non_empty_candidates(&[col(&row, "remark"), col(&row, "uuid"), col(&row, "token")]);

        let (Some(server_id), Some(owner_id)) = (server_id.filter(|id| accepted.contains(*id)), owner_id)
        else {
            parsed.skipped_services += 1;
            continue;
        };
        if candidates.is_empty() {
            parsed.skipped_services += 1;
            continue;
        }

        parsed.services.push(ParsedService {
            source_panel_id: server_id.to_string(),
            owner_id,
            username_candidates: candidates,
            created_at: as_int(col(&row, "date")),
            enabled: col(&row, "status").unwrap_or("0").trim() == "1",
        });
    }
    Ok(())
}
