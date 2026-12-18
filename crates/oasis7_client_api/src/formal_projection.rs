//! Visibility-aware commitments re-exported from `oasis7_domain_types` plus terminal v2 payload.
use crate::world_service::FormalProjectionCommitHeaderV1;
pub use oasis7_domain_types::formal_projection::*;
use serde::{Deserialize, Serialize};

#[path = "formal_projection_terminal_v2.rs"]
mod terminal_v2;
pub use terminal_v2::ClosedTaskFormalProjectionV2;

/// Committed journal era and retention bounds extracted from `FormalProjectionCommitHeaderV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectionRangeMetadata {
    pub event_id_era: u64,
    pub journal_retention_floor: u64,
    pub journal_high_watermark: u64,
}

impl ProjectionRangeMetadata {
    pub fn from_commit_header(header: &FormalProjectionCommitHeaderV1) -> Self {
        Self {
            event_id_era: header.event_id_era,
            journal_retention_floor: header.journal_retention_floor,
            journal_high_watermark: header.journal_high_watermark,
        }
    }

    pub fn from_optional_commit_header(
        header: Option<&FormalProjectionCommitHeaderV1>,
    ) -> Result<Self, &'static str> {
        header
            .map(Self::from_commit_header)
            .ok_or("formal Changes projection lacks retention metadata")
    }
}

impl FormalProjectionCommitHeaderV1 {
    pub fn range_metadata(&self) -> ProjectionRangeMetadata {
        ProjectionRangeMetadata::from_commit_header(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_range_metadata_extracts_header_or_reports_missing_retention_metadata() {
        assert_eq!(
            ProjectionRangeMetadata::from_optional_commit_header(None),
            Err("formal Changes projection lacks retention metadata")
        );
        let header = FormalProjectionCommitHeaderV1 {
            authority_generation: 1,
            permission_generation: 2,
            event_id_era: 3,
            journal_retention_floor: 10,
            journal_high_watermark: 25,
            governance_membership: None,
        };
        let expected = ProjectionRangeMetadata {
            event_id_era: 3,
            journal_retention_floor: 10,
            journal_high_watermark: 25,
        };
        assert_eq!(header.range_metadata(), expected);
        assert_eq!(
            ProjectionRangeMetadata::from_optional_commit_header(Some(&header)),
            Ok(expected)
        );
    }
}
