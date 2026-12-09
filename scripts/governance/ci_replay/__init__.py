"""Language-neutral dual-corpus CI replay harness and independent obligation auditor."""

from .normalizer import (
    CANONICAL_OUTPUT_SCHEMA_VERSION,
    normalize_replay_output,
    normalize_v0_planner_output,
)
from .obligation_auditor import (
    AUDIT_REPORT_SCHEMA_VERSION,
    audit_corpus,
    audit_sample,
    validate_compile_unit_evidence,
)
from .replay_runner import (
    extract_rolling_corpus,
    run_compare,
    run_v0_selfcheck,
)

__all__ = [
    "AUDIT_REPORT_SCHEMA_VERSION",
    "CANONICAL_OUTPUT_SCHEMA_VERSION",
    "audit_corpus",
    "audit_sample",
    "extract_rolling_corpus",
    "normalize_replay_output",
    "normalize_v0_planner_output",
    "run_compare",
    "run_v0_selfcheck",
    "validate_compile_unit_evidence",
]
