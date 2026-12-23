#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum PanelType {
    #[default]
    PasarGuard,
    Nx,
}

impl PanelType {
    pub const ALL: [Self; 2] = [Self::PasarGuard, Self::Nx];

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PasarGuard => "pasarguard",
            Self::Nx => "nx",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PasarGuard => "PasarGuard",
            Self::Nx => "NX",
        }
    }

    pub fn supports_resellers(self) -> bool {
        match self {
            Self::PasarGuard => true,
            Self::Nx => false,
        }
    }

    pub fn webhook_events(self) -> &'static [&'static str] {
        match self {
            Self::PasarGuard => &[],
            Self::Nx => &[
                "user.quota_reached",
                "user.expired",
                "user.quota_warning",
                "user.expiring",
            ],
        }
    }

    pub fn supports_config_import(self) -> bool {
        match self {
            Self::PasarGuard => false,
            Self::Nx => true,
        }
    }

    pub fn supports_password_login(self) -> bool {
        match self {
            Self::PasarGuard => true,
            Self::Nx => false,
        }
    }

    pub fn required_permissions(self) -> &'static [&'static str] {
        match self {
            Self::PasarGuard => &[],
            Self::Nx => &["users:write", "templates:read", "stats:read"],
        }
    }

    pub fn optional_permissions(self) -> &'static [&'static str] {
        match self {
            Self::PasarGuard => &[],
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
