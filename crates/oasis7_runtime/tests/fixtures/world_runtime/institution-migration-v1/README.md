# `institution-migration-v1` Content-Addressed Verification Bundle

- **Contract ID:** `institution-migration-v1`
- **Design Reference:** [`doc/world-runtime/runtime/sc32-institution-wasm-vertical-exemplar.design.md`](../../../../doc/world-runtime/runtime/sc32-institution-wasm-vertical-exemplar.design.md) (`DES-WR-SC32-V1`)
- **PRD Obligation:** [`doc/world-runtime/prd.md#kernelgoverned-physics-与-institution-module-边界`](../../../../doc/world-runtime/prd.md#kernelgoverned-physics-与-institution-module-边界) (`AC-43` / `PRD-WORLD_RUNTIME-045`)

## Artifact Layout

Binary `.bin` and `.json` test fixtures reside under the crate-scoped registered fixture directory
[`crates/oasis7_runtime/tests/fixtures/world_runtime/institution-migration-v1/`](../../../../crates/oasis7_runtime/tests/fixtures/world_runtime/institution-migration-v1/):

- `sc32_inst_escrow_exchange_v1.bin`: Canonicalized `wasm32-unknown-unknown` reference `SC-32` institution guest compiled from [`crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_escrow_exchange_v1_template.rs`](../../../../crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_escrow_exchange_v1_template.rs) (`module.sc32.inst_escrow_exchange`, namespace `inst.escrow_exchange`).
- `sc32_inst_escrow_exchange_v1.provenance.json`: Source template SHA-256, canonicalizer version (`strip-custom-sections-v1`), and artifact SHA-256 provenance.
- `sc32_inst_corridor_dividend_charter_v1.bin`: Canonicalized `wasm32-unknown-unknown` `SC-32` Peacetime Co-op Institution #2 (**Corridor Dividend Charter**) guest compiled from [`crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_corridor_dividend_charter_v1_template.rs`](../../../../crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_corridor_dividend_charter_v1_template.rs) (`module.sc32.inst_corridor_dividend_charter`, namespace `inst.corridor_dividend_charter.v1`).
- `sc32_inst_corridor_dividend_charter_v1.provenance.json`: Source template SHA-256, canonicalizer version (`strip-custom-sections-v1`), and artifact SHA-256 provenance for the Corridor Dividend Charter guest.
- `sc32_inst_storm_insurance_pool_v1.bin`: Canonicalized `wasm32-unknown-unknown` `SC-32` Peacetime Co-op Institution #1 (**Storm Insurance Pool**) guest compiled from [`crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_storm_insurance_pool_v1_template.rs`](../../../../crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_storm_insurance_pool_v1_template.rs) (`module.sc32.inst_storm_insurance_pool`, namespace `inst.storm_insurance_pool.v1`).
- `sc32_inst_storm_insurance_pool_v1.provenance.json`: Source template SHA-256, canonicalizer version (`strip-custom-sections-v1`), and artifact SHA-256 provenance for the Storm Insurance Pool guest.
- `sc32_inst_sector_megaproject_syndicate_v1.bin`: Canonicalized `wasm32-unknown-unknown` `SC-32` Peacetime Co-op Institution #3 (**Sector Megaproject Syndicate**) guest compiled from [`crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_sector_megaproject_syndicate_v1_template.rs`](../../../../crates/oasis7_builtin_wasm_modules/_templates/sc32_inst_sector_megaproject_syndicate_v1_template.rs) (`module.sc32.inst_sector_megaproject_syndicate`, namespace `inst.sector_megaproject_syndicate.v1`).
- `sc32_inst_sector_megaproject_syndicate_v1.provenance.json`: Source template SHA-256, canonicalizer version (`strip-custom-sections-v1`), and artifact SHA-256 provenance for the Sector Megaproject Syndicate guest.
- `manifest.json`: Immutable `institution-migration-v1` contract manifest binding the 4-class baseline `SC-32` freeze (`Governance=Kernel keep`, `War=Defer`, `EconomicContract=Compatibility keep`, `Alliance=Compatibility keep`), command surface, and capability slots.
- `report.schema.json`: Machine-validated schema for `InstitutionMigrationReportV1`.

## Governance Non-Preemption Invariant

This fixture bundle strictly proves the technical end-to-end 3-tier vertical exemplar inside isolated test worlds with explicit governed activation certificates (`governance_authority_preempted = false`). In all default/unactivated worlds, both `EconomicContract` and `Alliance` remain `100%` `Compatibility keep`; choosing the single production `SC-32` pilot remains exclusively gated on a future cross-role governance activation proposal.
