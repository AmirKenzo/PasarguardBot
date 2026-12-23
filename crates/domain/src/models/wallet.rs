use crate::db::ColKind;

model! {
    Wallet => "wallets", pk = ["id"] {
        id: i64 = "id", ColKind::Int;
        address: String = "address", ColKind::Text;
        r#type: String = "type", ColKind::Text;
        api_key: Option<String> = "api_key", ColKind::Text;
    }
}
