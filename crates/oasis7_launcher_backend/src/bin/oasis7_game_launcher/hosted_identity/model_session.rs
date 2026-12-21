//! Shared SQLite fixture for hosted account tests.
use super::IdentityService;

#[path = "model_session_tests.rs"]
pub(super) mod model_session_tests;

impl IdentityService {
    /// Shared real SQLite fixture, compiled only into the launcher test binary.
    pub(crate) fn model_executor_test_fixture() -> model_session_tests::Fixture {
        model_session_tests::fixture()
    }
}
