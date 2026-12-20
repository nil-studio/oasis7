//! Compile-time ECS Viewer restrictions, independent of live Viewer support.
//! Runtime deployment settings must never relax the packaged binary's policy.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerBuild {
    General,
    HostedOnly,
}

impl ViewerBuild {
    /// Evaluate test cfgs in the consuming target. They do not propagate to
    /// dependencies, and shared test helpers can be enabled in production.
    pub const fn current(test_build: bool) -> Self {
        // #9730: Cargo tracks option_env! in the artifact fingerprint. A Cargo
        // feature would also be selected by general-purpose --all-features.
        Self::select(option_env!("OASIS7_ECS_VIEWER_MODE"), test_build)
    }

    const fn select(value: Option<&str>, test_build: bool) -> Self {
        match value {
            Some(mode) if !test_build && matches!(mode.as_bytes(), b"hosted") => Self::HostedOnly,
            _ => Self::General,
        }
    }

    pub const fn hosted_only(self) -> bool {
        matches!(self, Self::HostedOnly)
    }

    pub const fn validate_local_start(self) -> Result<(), &'static str> {
        if self.hosted_only() {
            return Err("ECS hosted Viewer cannot start a local world");
        }
        Ok(())
    }

    pub fn validate_connection(
        self,
        world_service: bool,
        generated_world: bool,
    ) -> Result<(), String> {
        match (self, world_service, generated_world) {
            (Self::HostedOnly, false, _) => {
                Err("hosted Viewer requires authenticated world service".into())
            }
            (Self::HostedOnly, true, true) => {
                Err("hosted Viewer cannot use a local world directory".into())
            }
            (Self::General, true, true) => {
                Err("World Service mode cannot use a generated world directory".into())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ViewerBuild::{self, General, HostedOnly};

    #[test]
    fn only_the_explicit_hosted_build_value_enables_specialization() {
        assert_eq!(ViewerBuild::select(Some("hosted"), false), HostedOnly);
        assert_eq!(ViewerBuild::select(Some("hosted"), true), General);
        for value in [None, Some(""), Some("0"), Some("true"), Some("hosted ")] {
            assert_eq!(ViewerBuild::select(value, false), General);
        }
    }

    #[test]
    fn only_general_builds_can_start_offline() {
        assert_eq!(
            HostedOnly.validate_local_start(),
            Err("ECS hosted Viewer cannot start a local world")
        );
        assert!(General.validate_local_start().is_ok());
        for generated in [false, true] {
            assert!(HostedOnly.validate_connection(false, generated).is_err());
            assert!(General.validate_connection(false, generated).is_ok());
        }
        for build in [General, HostedOnly] {
            assert!(build.validate_connection(true, false).is_ok());
            assert!(build.validate_connection(true, true).is_err());
        }
    }
}
