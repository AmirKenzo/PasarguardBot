#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum PanelType {
    #[default]
    PasarGuard,
    Nx,
    Xui,
}

impl PanelType {
    pub const ALL: [Self; 3] = [Self::PasarGuard, Self::Nx, Self::Xui];

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PasarGuard => "pasarguard",
            Self::Nx => "nx",
            Self::Xui => "xui",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PasarGuard => "PasarGuard",
            Self::Nx => "NX",
            Self::Xui => "3x-ui",
        }
    }

    pub fn supports_resellers(self) -> bool {
        match self {
            Self::PasarGuard => true,
            Self::Nx | Self::Xui => false,
        }
    }

    pub fn webhook_events(self) -> &'static [&'static str] {
        match self {
            Self::PasarGuard | Self::Xui => &[],
            Self::Nx => &[
                "user.quota_reached",
                "user.expired",
                "user.quota_warning",
                "user.expiring",
            ],
        }
    }

    pub fn supports_webhook(self) -> bool {
        match self {
            Self::PasarGuard | Self::Nx => true,
            Self::Xui => false,
        }
    }

    pub fn supports_usage_chart(self) -> bool {
        match self {
            Self::PasarGuard | Self::Nx => true,
            Self::Xui => false,
        }
    }

    pub fn supports_client_list(self) -> bool {
        match self {
            Self::PasarGuard | Self::Nx => true,
            Self::Xui => false,
        }
    }

    pub fn supports_node_prefixes(self) -> bool {
        match self {
            Self::PasarGuard | Self::Nx => true,
            Self::Xui => false,
        }
    }

    pub fn supports_config_import(self) -> bool {
        match self {
            Self::Nx => true,
            Self::PasarGuard | Self::Xui => false,
        }
    }

    pub fn supports_password_login(self) -> bool {
        match self {
            Self::PasarGuard => true,
            Self::Nx | Self::Xui => false,
        }
    }

    pub fn required_permissions(self) -> &'static [&'static str] {
        match self {
            Self::PasarGuard => &[],
            Self::Nx => &["users:write", "templates:read", "stats:read"],
            Self::Xui => &["admin"],
        }
    }

    pub fn optional_permissions(self) -> &'static [&'static str] {
        match self {
            Self::PasarGuard | Self::Xui => &[],
            Self::Nx => &["nodes:read"],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_names_read_back() {
        for kind in PanelType::ALL {
            assert_eq!(PanelType::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(PanelType::parse("other"), None);
    }
}
