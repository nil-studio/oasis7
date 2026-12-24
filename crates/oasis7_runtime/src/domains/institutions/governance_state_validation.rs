//! Admission for the existing rotation-history Serialize validation, not a
//! replacement serializer or an authority assertion. The immutable input stays
//! borrowed; callers retain this scratch owner through the actual hash phase.
use crate::world::effect_event_stage::StageError;
use crate::world::governance::FinalityAdmission as Admission;
use crate::{WorldError, WorldState};
use oasis7_agent_api::world_action::Action;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::governance::MAX_FINALITY_KEY_ROTATION_RECORDS_V1;
use std::mem::size_of;

pub(crate) struct StateRotationValidation<'state> {
    state: &'state WorldState,
    fee: MemoryReservation,
}
impl StateRotationValidation<'_> {
    pub(crate) fn state(&self) -> &WorldState {
        self.state
    }

    /// Keep serializer/error temporaries paid until they have unwound. A bare
    /// original codec error keeps the same error value and takes this charge.
    pub(crate) fn finish<T>(self, result: Result<T, StageError>) -> Result<T, StageError> {
        match result {
            Err(StageError::World(error)) => Err(StageError::PaidWorld {
                error,
                _fee: self.fee,
            }),
            other => other,
        }
    }
}

impl crate::world::World {
    /// `state_depth` is the actual typed WorldState position in the caller's
    /// JSON object. Each pass is one invocation of its retained-history Serde
    /// validators. This neither hashes state nor grants the other Hot fields
    /// an owned-memory qualification.
    pub(crate) fn admit_state_rotation_validation<'state, C: FnMut() -> bool>(
        state: &'state WorldState,
        ctx: &mut ControlPageContext<'_, C>,
        passes: usize,
        state_depth: usize,
    ) -> Result<StateRotationValidation<'state>, StageError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // In the pinned JSON codec ErrorImpl contains its discriminant,
            // Box<str>/IO payload and line/column (five words). The fixed
            // rotation validators emit only literal errors (<96 bytes), not
            // input text. Admit the original literal String, ErrorImpl's
            // message copy and the final WorldError String simultaneously,
            // plus the bounded codec/IO formatter used by the hash writer.
            let fee = ctx.memory_budget().reserve(
                size_of::<WorldError>() + 5 * size_of::<usize>() + 3 * 96 + 128,
                MemoryClass::Ordinary,
            )?;
            let mut work = Admission::paid(ctx)?;
            let result = (|| {
                work.work(1, 0)?;
                for _ in 0..passes {
                    work.work(2, 0)?;
                    // serialize_rotation_records rejects the count before
                    // reading any row. Do not scan malformed oversized maps.
                    if state.governance_finality_key_rotations.len()
                        <= MAX_FINALITY_KEY_ROTATION_RECORDS_V1
                    {
                        for (key, row) in &state.governance_finality_key_rotations {
                            work.work(1, 0)?;
                            if let Action::RotateGovernanceValidatorFinalityKeyV1 {
                                controller_account_id,
                                body,
                                old_key_proof,
                                new_key_proof,
                            } = row.authorized_action.action.as_ref()
                            {
                                // A signed inner context is invalid, but its
                                // authorization validator scans the signature
                                // key/value before rejecting that body. Admit
                                // that actual depth before reading the text.
                                let relative_depth = if body.authorization.signatures.is_empty() {
                                    8
                                } else {
                                    9
                                };
                                let depth =
                                    work.checked(state_depth.checked_add(relative_depth))?;
                                work.depth(depth)?;
                                // record.validate calls body.validate three
                                // times (authorization + both role proofs).
                                // Each body scan is admitted twice: trim and
                                // its equality can each inspect the text.
                                for _ in 0..6 {
                                    work.admitted_body(body)?;
                                }
                                for _ in 0..2 {
                                    work.authorization(&row.authorized_action.authorization)?;
                                }
                                // Unsigned context Eq, controller Eq, proof
                                // hex checks and map-key/body-ID Eq are actual
                                // additional reads, not covered by output IO.
                                work.authorization(&body.authorization)?;
                                work.authorization(&row.authorized_action.authorization)?;
                                work.texts_work(
                                    8,
                                    &[
                                        controller_account_id,
                                        &body.authorization.controller_account_id,
                                        &old_key_proof.signature_hex,
                                        &new_key_proof.signature_hex,
                                        key,
                                        &body.rotation_id,
                                    ],
                                )?;
                            }
                        }
                    }
                    if state.governance_bootstrap_finality_key_rotations.len()
                        <= MAX_FINALITY_KEY_ROTATION_RECORDS_V1
                    {
                        for (key, row) in &state.governance_bootstrap_finality_key_rotations {
                            work.work(1, 0)?;
                            if let Action::RotateGovernanceBootstrapFinalityKeyV1 {
                                controller_account_id,
                                body,
                                old_key_proof,
                                new_key_proof,
                            } = row.authorized_action.action.as_ref()
                            {
                                // A signed inner context is invalid, but its
                                // authorization validator scans the signature
                                // key/value before rejecting that body. Admit
                                // that actual depth before reading the text.
                                let relative_depth = if body.authorization.signatures.is_empty() {
                                    8
                                } else {
                                    9
                                };
                                let depth =
                                    work.checked(state_depth.checked_add(relative_depth))?;
                                work.depth(depth)?;
                                for _ in 0..6 {
                                    work.bootstrap_body(body)?;
                                }
                                for _ in 0..2 {
                                    work.authorization(&row.authorized_action.authorization)?;
                                }
                                work.authorization(&body.authorization)?;
                                work.authorization(&row.authorized_action.authorization)?;
                                work.texts_work(
                                    8,
                                    &[
                                        controller_account_id,
                                        &body.authorization.controller_account_id,
                                        &old_key_proof.signature_hex,
                                        &new_key_proof.signature_hex,
                                        key,
                                        &body.rotation_id,
                                    ],
                                )?;
                            }
                        }
                    }
                }
                Ok(())
            })();
            work.finish(result)?;
            Ok(StateRotationValidation { state, fee })
        })
    }
}
