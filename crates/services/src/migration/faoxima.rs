use pgb_core::i18n::fa_with;
use std::collections::{HashMap, HashSet};

use super::base::{
    ParsedMigration, ParsedPanel, ParsedService, ParsedUser, SourceAdapter, as_int, non_empty_candidates,
};
use super::sql_dump::{col, iter_insert_rows};

const ACTIVE_STATUS: &str = "active";

pub const ADAPTER: SourceAdapter = SourceAdapter {
    slug: "faoxima",
    name_key: "migration.faoxima",
    parse,
};

fn parse(sql_text: &str) -> Result<ParsedMigration, String> {
    let mut parsed = ParsedMigration::new(ADAPTER.slug, ADAPTER.display_name());
    parse_users(sql_text, &mut parsed)?;
    let panel_id_by_name = parse_panels(sql_text, &mut parsed)?;
    parse_services(sql_text, &mut parsed, &panel_id_by_name)?;
    Ok(parsed)
}

fn parse_users(sql_text: &str, parsed: &mut ParsedMigration) -> Result<(), String> {
    for row in iter_insert_rows(sql_text, "user")? {
        let Some(telegram_id) = as_int(col(&row, "id")) else {
            continue;
        };
        parsed.users.push(ParsedUser {
            telegram_id,
            amount: as_int(col(&row, "Balance")).unwrap_or(0),
            time_s: None,
        });
    }
    Ok(())
}

fn parse_panels(sql_text: &str, parsed: &mut ParsedMigration) -> Result<HashMap<String, String>, String> {
    let mut name_to_id: HashMap<String, String> = HashMap::new();
    let mut ambiguous: HashSet<String> = HashSet::new();

    for row in iter_insert_rows(sql_text, "marzban_panel")? {
        let source_id = col(&row, "id").unwrap_or_default();
        let name = col(&row, "name_panel").unwrap_or_default().trim();
        let base_url = col(&row, "url_panel")
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/');
        let username = col(&row, "username_panel").unwrap_or_default().trim();
        let password = col(&row, "password_panel").unwrap_or_default();

        if source_id.is_empty() || base_url.is_empty() || username.is_empty() {
            parsed.skipped_panels += 1;
            continue;
        }

        parsed.panels.push(ParsedPanel {
            source_id: source_id.to_string(),
            name: if name.is_empty() {
                fa_with("migration.faoxima_panel", &[("id", &source_id)])
            } else {
                name.to_string()
            },
            base_url: base_url.to_string(),
            username: username.to_string(),
            password: password.to_string(),
        });

        if !name.is_empty() {
            match name_to_id.get(name) {
                Some(existing) if existing != source_id => {
                    ambiguous.insert(name.to_string());
                }
                _ => {
                    name_to_id.insert(name.to_string(), source_id.to_string());
                }
            }
        }
    }

    for name in ambiguous {
        name_to_id.remove(&name);
    }
    Ok(name_to_id)
}

fn parse_services(
    sql_text: &str,
    parsed: &mut ParsedMigration,
    panel_id_by_name: &HashMap<String, String>,
) -> Result<(), String> {
    for row in iter_insert_rows(sql_text, "invoice")? {
        let status = col(&row, "Status").unwrap_or_default().trim().to_lowercase();
        let owner_id = as_int(col(&row, "id_user"));
        let location = col(&row, "Service_location").unwrap_or_default().trim();
        let source_panel_id = panel_id_by_name.get(location);
        let candidates = non_empty_candidates(&[col(&row, "username"), col(&row, "uuid")]);

        let (Some(owner_id), Some(source_panel_id)) = (owner_id, source_panel_id) else {
            parsed.skipped_services += 1;
            continue;
        };
        if status != ACTIVE_STATUS || candidates.is_empty() {
            parsed.skipped_services += 1;
            continue;
        }

        parsed.services.push(ParsedService {
            source_panel_id: source_panel_id.clone(),
            owner_id,
            username_candidates: candidates,
            created_at: as_int(col(&row, "time_sell")),
            enabled: true,
        });
    }
    Ok(())
}
