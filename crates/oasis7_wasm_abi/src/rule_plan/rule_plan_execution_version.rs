//! Closed single-source-of-truth registry mapping governed execution versions
//! to their `Manifest.content` `RulePlanV1` commitment carrier rules.
//!
//! Unregistered execution versions (including `"v0"` and test fixtures) fail
//! closed and cannot resolve a governed rule-plan carrier.

pub const EXECUTION_VERSION_RULE_PLAN_V1: &str = "oasis7.execution.rule_plan.v1";
pub const MANIFEST_FIELD_RULE_PLAN_V1: &str = "rule_plan_v1";
pub const RULE_PLAN_PHASE_PRE_FIFO_V1: &str = "pre_fifo";

pub const EXECUTION_VERSION_RULE_PLAN_V2: &str = "oasis7.execution.rule_plan.v2";
pub const MANIFEST_FIELD_RULE_PLAN_V2: &str = "rule_plan_v2";
pub const RULE_PLAN_PHASE_MULTI_STAGE_V2: &str = "multi_stage_v2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RulePlanCarrierKindV1 {
    /// Two-field top-level JSON object `{ "digest": "<64-hex sha256>", "byte_length": "<decimal U64>" }`.
    ContentAddressedRefV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutionVersionSpecV1 {
    pub version_id: &'static str,
    pub manifest_field: &'static str,
    pub phase: &'static str,
    pub carrier: RulePlanCarrierKindV1,
}

pub const RULE_PLAN_V1_EXECUTION_SPEC: ExecutionVersionSpecV1 = ExecutionVersionSpecV1 {
    version_id: EXECUTION_VERSION_RULE_PLAN_V1,
    manifest_field: MANIFEST_FIELD_RULE_PLAN_V1,
    phase: RULE_PLAN_PHASE_PRE_FIFO_V1,
    carrier: RulePlanCarrierKindV1::ContentAddressedRefV1,
};

/// Inactive specification for isolated multi-stage validation. Registration
/// affects native manifest accounting and requires a separate cutover.
pub const RULE_PLAN_V2_EXECUTION_SPEC: ExecutionVersionSpecV1 = ExecutionVersionSpecV1 {
    version_id: EXECUTION_VERSION_RULE_PLAN_V2,
    manifest_field: MANIFEST_FIELD_RULE_PLAN_V2,
    phase: RULE_PLAN_PHASE_MULTI_STAGE_V2,
    carrier: RulePlanCarrierKindV1::ContentAddressedRefV1,
};

pub const GOVERNED_EXECUTION_VERSION_SPECS_V1: &[ExecutionVersionSpecV1] =
    &[RULE_PLAN_V1_EXECUTION_SPEC];

/// Look up the immutable carrier specification for a governed execution version.
/// Returns `None` for `"v0"`, test-only `"fixture-v1"`, or any unknown version.
pub fn resolve_execution_version_spec_v1(
    version_id: &str,
) -> Option<&'static ExecutionVersionSpecV1> {
    GOVERNED_EXECUTION_VERSION_SPECS_V1
        .iter()
        .find(|spec| spec.version_id == version_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_wire_id(value: &str) -> bool {
        (1..=256).contains(&value.len())
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    }

    #[test]
    fn registry_entries_are_unique_bounded_and_disjoint_from_module_changes() {
        assert!(!GOVERNED_EXECUTION_VERSION_SPECS_V1.is_empty());
        assert_eq!(
            resolve_execution_version_spec_v1(EXECUTION_VERSION_RULE_PLAN_V1),
            Some(&RULE_PLAN_V1_EXECUTION_SPEC)
        );

        for (i, spec) in GOVERNED_EXECUTION_VERSION_SPECS_V1.iter().enumerate() {
            assert!(valid_wire_id(spec.version_id));
            assert!(valid_wire_id(spec.manifest_field));
            assert!(valid_wire_id(spec.phase));
            assert_ne!(spec.manifest_field, "module_changes");
            assert_eq!(
                resolve_execution_version_spec_v1(spec.version_id),
                Some(spec)
            );
            for earlier in &GOVERNED_EXECUTION_VERSION_SPECS_V1[..i] {
                assert_ne!(earlier.version_id, spec.version_id);
                assert_ne!(earlier.manifest_field, spec.manifest_field);
            }
        }
    }

    #[test]
    fn staged_v2_does_not_change_live_manifest_scans() {
        // Native validation charges once per registered carrier per field.
        assert_eq!(
            GOVERNED_EXECUTION_VERSION_SPECS_V1,
            &[RULE_PLAN_V1_EXECUTION_SPEC]
        );
        let staged = RULE_PLAN_V2_EXECUTION_SPEC;
        assert_eq!(staged.version_id, "oasis7.execution.rule_plan.v2");
        assert_eq!(staged.manifest_field, "rule_plan_v2");
        assert_eq!(staged.phase, "multi_stage_v2");
        assert_eq!(staged.carrier, RulePlanCarrierKindV1::ContentAddressedRefV1);
        assert_eq!(resolve_execution_version_spec_v1(staged.version_id), None);
        assert!(
            !GOVERNED_EXECUTION_VERSION_SPECS_V1
                .iter()
                .any(|s| s.manifest_field == staged.manifest_field)
        );
    }

    #[test]
    fn unregistered_and_test_versions_fail_closed() {
        for rejected in [
            "",
            "v0",
            "fixture-v1",
            "rule_plan_v1",
            "rule_plan_v2",
            "oasis7.execution.rule_plan.v0",
            "oasis7.execution.rule_plan.v2",
            "oasis7.execution.rule_plan.v3",
            "OASIS7.EXECUTION.RULE_PLAN.V1",
            "OASIS7.EXECUTION.RULE_PLAN.V2",
        ] {
            assert_eq!(resolve_execution_version_spec_v1(rejected), None);
        }
    }
}
