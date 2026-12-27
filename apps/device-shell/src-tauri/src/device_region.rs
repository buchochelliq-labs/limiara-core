//! The country the device itself is set to: Region in an iPhone's settings.
//!
//! It is a choice its owner made, not where the device is: a source must
//! never derive it from a position, a time zone, a language, the network or
//! a SIM. It stays in the shell. No page can read or set it, and nothing
//! stores or syncs it, or changes a workspace's settings by it.
//!
//! Address lookup uses it while a workspace has chosen no time zone (ADR
//! 0046 §4.3).

use platform_objects::address::country_code;

/// Where a platform says which country it is set to.
#[async_trait::async_trait]
pub trait DeviceRegion: Send + Sync {
    /// The platform's own answer, unchecked; `None` when it has none.
    async fn region(&self) -> Option<String>;
}

/// A platform that does not say.
pub struct NoRegion;

#[async_trait::async_trait]
impl DeviceRegion for NoRegion {
    async fn region(&self) -> Option<String> {
        None
    }
}

/// The device's country as an ISO 3166-1 alpha-2 code; `None` for anything
/// else, such as "001" (the world) or "419" (Latin America).
pub async fn country(source: &dyn DeviceRegion) -> Option<&'static str> {
    country_code(&source.region().await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Says(&'static str);
    #[async_trait::async_trait]
    impl DeviceRegion for Says {
        async fn region(&self) -> Option<String> {
            Some(self.0.to_owned())
        }
    }

    #[tokio::test]
    async fn only_a_country_code_is_a_country() {
        assert_eq!(country(&Says("PT")).await, Some("PT"));
        for not in ["", "pt", "419", "001", "PRT", "pt_PT", "PT\n"] {
            assert_eq!(country(&Says(not)).await, None, "{not:?}");
        }
        assert_eq!(country(&NoRegion).await, None);
    }
}
