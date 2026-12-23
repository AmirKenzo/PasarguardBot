use super::markdown::{BOT_DELIMITERS, parse_with, unparse_with};
use super::pystr::{FormatError, py_int_str};
use super::{Entity, EntityKind};

pub fn parse(text: &str) -> Result<(String, Vec<Entity>), FormatError> {
    let (text, mut entities) = parse_with(text, BOT_DELIMITERS)?;
    for entity in &mut entities {
        let EntityKind::TextUrl { url } = &entity.kind else {
            continue;
        };
        let kind = if url == "spoiler" {
            EntityKind::Spoiler
        } else if let Some(rest) = url.strip_prefix("emoji/") {
            let part = rest.split('/').next().unwrap_or_default();
            EntityKind::CustomEmoji {
                document_id: parse_int(part)?,
            }
        } else if let Some(rest) = url.strip_prefix("tg://emoji?id=") {
            let part = rest.split("id=").next().unwrap_or_default();
            let part = part.split('&').next().unwrap_or_default();
            EntityKind::CustomEmoji {
                document_id: parse_int(part)?,
            }
        } else {
            continue;
        };
        entity.kind = kind;
    }
    Ok((text, entities))
}

pub fn unparse(text: &str, entities: &[Entity]) -> Result<String, FormatError> {
    let entities: Vec<Entity> = entities
        .iter()
        .map(|e| {
            let kind = match &e.kind {
                EntityKind::CustomEmoji { document_id } => EntityKind::TextUrl {
                    url: format!("emoji/{document_id}"),
                },
                EntityKind::Spoiler => EntityKind::TextUrl {
                    url: "spoiler".into(),
                },
                other => other.clone(),
            };
            Entity::new(e.offset, e.length, kind)
        })
        .collect();
    unparse_with(text, &entities, BOT_DELIMITERS)
}

fn parse_int(text: &str) -> Result<i64, FormatError> {
    py_int_str(text).ok_or_else(|| {
        FormatError(format!(
            "ValueError: invalid literal for int() with base 10: '{text}'"
        ))
    })
}
