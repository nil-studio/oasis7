"""Zero-trust carrier-dispatched release admission package for Oasis7 CI."""

from .release_admission import (
    SUPPORTED_CARRIER_KINDS,
    admit_release,
    compute_manifest_sha256,
    compute_source_tree_sha256,
    main,
    scan_for_compiled_binaries,
    verify_step_a,
    verify_step_b,
    verify_step_c,
    verify_step_d,
)

__all__ = [
    "SUPPORTED_CARRIER_KINDS",
    "admit_release",
    "compute_manifest_sha256",
    "compute_source_tree_sha256",
    "main",
    "scan_for_compiled_binaries",
    "verify_step_a",
    "verify_step_b",
    "verify_step_c",
    "verify_step_d",
]
