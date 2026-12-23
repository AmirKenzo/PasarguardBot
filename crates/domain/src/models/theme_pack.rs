use crate::db::ColKind;

model! {
    ThemePack => "theme_packs", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        name: String = "name", ColKind::Text;
        data: String = "data", ColKind::Text;
        source_bot: Option<String> = "source_bot", ColKind::Text;
        created_by: Option<i64> = "created_by", ColKind::Int;
        created_at: i64 = "created_at", ColKind::Int;
        updated_at: i64 = "updated_at", ColKind::Int;
    }
}

model! {
    ThemePackImport => "theme_pack_imports", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        pack_id: Option<i64> = "pack_id", ColKind::Int;
        actor_id: Option<i64> = "actor_id", ColKind::Int;
        pack_name: Option<String> = "pack_name", ColKind::Text;
        mode: String = "mode", ColKind::Text;
        summary: Option<String> = "summary", ColKind::Text;
        backup: String = "backup", ColKind::Text;
        created_at: i64 = "created_at", ColKind::Int;
        restored_at: Option<i64> = "restored_at", ColKind::Int;
    }
}
