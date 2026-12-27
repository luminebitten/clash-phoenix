use phoenix_config_render::CoreDialect;

/// A core the app can run. Settings store [`Self::id`], which is also the name of the executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClashCore {
    Mihomo,
    MihomoAlpha,
    ClashRs,
    ClashRsAlpha,
    Meow,
    MeowAlpha,
}

/// The project a core is built from. Its stable and alpha builds share releases and artwork.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoreFamily {
    Mihomo,
    ClashRs,
    Meow,
}

impl CoreFamily {
    pub(crate) const fn dialect(self) -> CoreDialect {
        match self {
            Self::Mihomo => CoreDialect::Mihomo,
            Self::ClashRs => CoreDialect::ClashRs,
            Self::Meow => CoreDialect::Meow,
        }
    }
}

impl ClashCore {
    pub const ALL: [Self; 6] = [
        Self::Mihomo,
        Self::MihomoAlpha,
        Self::ClashRs,
        Self::ClashRsAlpha,
        Self::Meow,
        Self::MeowAlpha,
    ];

    /// The only core shipped with the app; the others are downloaded on demand.
    pub const BUNDLED: Self = Self::Mihomo;

    /// The service approves cores by these names, listed in `phoenix_service::CORE_NAMES`.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Mihomo => "phoenix-mihomo",
            Self::MihomoAlpha => "phoenix-mihomo-alpha",
            Self::ClashRs => "phoenix-clash-rs",
            Self::ClashRsAlpha => "phoenix-clash-rs-alpha",
            Self::Meow => "phoenix-meow",
            Self::MeowAlpha => "phoenix-meow-alpha",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|core| core.id() == id.trim())
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Mihomo => "Mihomo",
            Self::MihomoAlpha => "Mihomo Alpha",
            Self::ClashRs => "Clash Rust",
            Self::ClashRsAlpha => "Clash Rust Alpha",
            Self::Meow => "Meow",
            Self::MeowAlpha => "Meow Alpha",
        }
    }

    pub const fn family(self) -> CoreFamily {
        match self {
            Self::Mihomo | Self::MihomoAlpha => CoreFamily::Mihomo,
            Self::ClashRs | Self::ClashRsAlpha => CoreFamily::ClashRs,
            Self::Meow | Self::MeowAlpha => CoreFamily::Meow,
        }
    }

    pub const fn is_alpha(self) -> bool {
        matches!(self, Self::MihomoAlpha | Self::ClashRsAlpha | Self::MeowAlpha)
    }

    pub fn is_bundled(self) -> bool {
        self == Self::BUNDLED
    }
}

#[cfg(test)]
mod tests {
    use super::ClashCore;

    #[test]
    fn every_core_is_found_by_its_own_id_and_approved_by_the_service() {
        for core in ClashCore::ALL {
            assert_eq!(ClashCore::from_id(core.id()), Some(core));
            assert!(phoenix_service::CORE_NAMES.contains(&core.id()), "{}", core.id());
        }
        assert_eq!(phoenix_service::CORE_NAMES.len(), ClashCore::ALL.len());
        assert_eq!(ClashCore::from_id("sing-box"), None);
    }
}
