use sqlx::any::AnyRow;

use crate::db::{DbResult, DbType, SqlValue, get_opt_string};

#[macro_export]
macro_rules! py_str_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $value:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
            Other(String),
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$( $name::$variant, )*];

            pub fn as_str(&self) -> &str {
                match self {
                    $( $name::$variant => $value, )*
                    $name::Other(value) => value.as_str(),
                }
            }

            pub fn parse(value: &str) -> Self {
                match value {
                    $( $value => $name::$variant, )*
                    other => $name::Other(other.to_string()),
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }
    };
}

py_str_enum! {
    pub enum TransactionStatus {
        Pending = "pending",
        Approved = "approved",
        Rejected = "rejected",
        NeedsReceiptFix = "needs_fix",
    }
}

impl DbType for TransactionStatus {
    fn decode(row: &AnyRow, column: &str) -> DbResult<Self> {
        match get_opt_string(row, column)? {
            Some(value) => Ok(Self::parse(&value)),
            None => Err(sqlx::Error::ColumnDecode {
                index: column.to_string(),
                source: "unexpected NULL".into(),
            }),
        }
    }

    fn to_sql(&self) -> SqlValue {
        SqlValue::Text(Some(self.as_str().to_string()))
    }
}

impl From<TransactionStatus> for SqlValue {
    fn from(value: TransactionStatus) -> Self {
        SqlValue::Text(Some(value.as_str().to_string()))
    }
}
