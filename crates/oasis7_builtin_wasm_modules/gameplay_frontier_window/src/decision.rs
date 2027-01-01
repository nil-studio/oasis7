//! Private ledger proposals only. Bind every step to the same paid snapshot,
//! operation, original request, coordinate key "x:y:z" and prior result.
//! Preserve raw strings with injective handles. Fingerprints are host-verified
//! over the original survey or transfer struct, or the original consume tuple
//! including tick. Check the corresponding raw request index before validation.
//! Replay returns the saved object, never the current site or window.
//!
//! Journal wrapper only: on a prior survey request, enter Anchor in retry
//! mode before Start. RetrySurvey uses the saved issue tick and sensor=true.
//! Recheck the fingerprint without fresh link or sensor reads or journal write.
//! Fresh requests keep the wrapper's on-site, link and pack evidence reads.
//!
//! DeriveSite uses four bytes of the bound native digest. The host binds the
//! original site ID and stores the admission receipt before the site. Keep
//! private terms out of public views. Issue marks the site surveyed and uses
//! its stored ID, coordinates and anomaly, binding the raw explorer and step.
//! Transfer replaces just the holder and allowance. Consume and Expire update
//! lifecycle then publish the baseline if a site exists. Receipt flags survive
//! a missing site. Store receipts last. The host owns evidence, authorization,
//! privacy, conservation and atomic publication. Failed reads abort the batch.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Admit,
    Survey,
    Transfer,
    Consume,
    Expire,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    FirstExtractionBatch,
    MicroDepotAnchor,
    DuoRdSampleLock,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    active: bool,
    expires: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        active: bool,
        op: Op,
    },
    Core {
        present: bool,
    },
    Anchor {
        active: bool,
        frontier: [i32; 3],
        anchor: [i32; 3],
        retry: bool,
    },
    Link {
        present: bool,
    },
    Admission {
        found: bool,
    },
    Seed {
        prefix: [u8; 4],
    },
    Receipt {
        op: Op,
        fingerprint: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved: Option<u64>,
    },
    Identity {
        op: Op,
        request_blank: bool,
        owner_bytes: u64,
        trimmed_bytes: u64,
    },
    ConsumeRequest {
        blank: bool,
    },
    Terms {
        sensor: bool,
        settled: u64,
        duration: u64,
    },
    Site {
        #[serde(deserialize_with = "Option::deserialize")]
        surveyed: Option<bool>,
        expires: u64,
    },
    Window {
        op: Op,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        record: Option<Window>,
    },
    Holder {
        op: Op,
        holder: u64,
        actor: u64,
    },
    Recipient {
        holder: u64,
        recipient: u64,
        remaining: u8,
    },
    Eligibility {
        eligible: bool,
        expires: u64,
    },
    Step {
        allowed: Step,
        requested: Step,
        now: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct PrivateTerms {
    hidden_anomaly_kind: &'static str,
    hidden_mineral_band: &'static str,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidContinuation,
    LegacyRuleModeDisabled,
    ReadCore,
    ChunkAlreadyActiveCore,
    ReadAnchor,
    NonAdjacentLeapfrogRejected,
    RetrySurvey,
    ReadLink,
    LogisticsOrCommsLinkMissing,
    ReadAdmission,
    DeriveSite,
    Admitted {
        coarse_silhouette: &'static str,
        public_hazard_tier: &'static str,
        private: PrivateTerms,
        deep_survey_settled: bool,
        public_baseline_published: bool,
    },
    ReadReceipt,
    Replay,
    SemanticConflict,
    CheckIdentity,
    CheckConsumeRequest,
    CheckTerms,
    InvalidWindowDuration,
    SensorPackRequired,
    ArithmeticOverflow,
    ReadSite {
        expires: u64,
    },
    ChunkNotAdmitted,
    SiteAlreadySurveyed,
    Issued {
        expires_at_tick: u64,
        transfer_remaining: u8,
    },
    ReadWindow,
    PioneerWindowNotFound,
    PioneerWindowNotActive,
    PioneerWindowExpired,
    CheckHolder,
    NotWindowHolder,
    CheckRecipient,
    SelfTransferRejected,
    TransferLimitExhausted,
    CheckEligibility,
    RecipientIneligibleForFrontierStep,
    Transferred {
        expires_at_tick: u64,
        transfer_remaining: u8,
    },
    CheckStep,
    AllowedStepMismatch,
    Consumed {
        executed_step: Step,
        consumed_at_tick: u64,
        tenure_or_sovereignty_granted: bool,
        public_baseline_published: bool,
    },
    Expired {
        expired_at_tick: u64,
        public_baseline_published: bool,
    },
    Unchanged,
}

fn derive_site([kind, band, shape, hazard]: [u8; 4]) -> Decision {
    let (anomaly, tier) = match kind & 3 {
        0 if hazard & 1 == 0 => ("high_radiation_rare_pocket", "elevated_radiation_warning"),
        0 => ("high_radiation_rare_pocket", "severe_radiation_hazard"),
        1 => ("cryo_ice_fracture", "nominal_baseline"),
        2 => ("dormant_beacon_hulk", "nominal_baseline"),
        _ => ("thermal_vent_cluster", "thermal_pulse_advisory"),
    };
    Decision::Admitted {
        coarse_silhouette: match shape % 3 {
            0 => "compact_cluster",
            1 => "fractured_ridge",
            _ => "dense_metallic_echo",
        },
        public_hazard_tier: tier,
        private: PrivateTerms {
            hidden_anomaly_kind: anomaly,
            hidden_mineral_band: match band % 3 {
                0 => "standard_yield",
                1 => "enriched_vein",
                _ => "prime_motherlode",
            },
        },
        deep_survey_settled: false,
        public_baseline_published: false,
    }
}

fn window(op: Op, now: u64, record: Option<Window>) -> Decision {
    use self::Decision::*;
    let Some(record) = record else {
        return PioneerWindowNotFound;
    };
    match op {
        Op::Expire if now < record.expires => PioneerWindowNotActive,
        Op::Expire if !record.active => Unchanged,
        Op::Expire => Expired {
            expired_at_tick: now,
            public_baseline_published: true,
        },
        Op::Consume | Op::Transfer if !record.active => PioneerWindowNotActive,
        Op::Consume | Op::Transfer if now >= record.expires => PioneerWindowExpired,
        Op::Consume | Op::Transfer => CheckHolder,
        _ => InvalidContinuation,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::Op::*;
    match input {
        I::Start { active: false, .. } => LegacyRuleModeDisabled,
        I::Start { op: Admit, .. } => ReadCore,
        I::Start { op: Expire, .. } => ReadWindow,
        I::Start { .. } => ReadReceipt,
        I::Core { present: true } => ChunkAlreadyActiveCore,
        I::Core { present: false } => ReadAnchor,
        I::Anchor {
            active,
            frontier,
            anchor,
            retry,
        } => {
            let axis = |i: usize| u64::from(frontier[i].abs_diff(anchor[i]));
            if !active || axis(0) + axis(1) + axis(2) != 1 {
                NonAdjacentLeapfrogRejected
            } else if retry {
                RetrySurvey
            } else {
                ReadLink
            }
        }
        I::Link { present: false } => LogisticsOrCommsLinkMissing,
        I::Link { present: true } => ReadAdmission,
        I::Admission { found: true } => Replay,
        I::Admission { found: false } => DeriveSite,
        I::Seed { prefix } => derive_site(prefix),
        I::Receipt {
            op,
            fingerprint,
            saved,
        } => match (op, saved) {
            (Admit | Expire, _) => InvalidContinuation,
            (_, Some(key)) if key == fingerprint => Replay,
            (_, Some(_)) => SemanticConflict,
            (Consume, None) => CheckConsumeRequest,
            _ => CheckIdentity,
        },
        I::Identity {
            op,
            request_blank,
            owner_bytes,
            trimmed_bytes,
        } => {
            let invalid = request_blank || trimmed_bytes == 0 || trimmed_bytes != owner_bytes;
            match op {
                Survey if invalid => InvalidWindowDuration,
                Survey => CheckTerms,
                Transfer if invalid => RecipientIneligibleForFrontierStep,
                Transfer => ReadWindow,
                _ => InvalidContinuation,
            }
        }
        I::ConsumeRequest { blank: true } => PioneerWindowNotActive,
        I::ConsumeRequest { blank: false } => ReadWindow,
        I::Terms { sensor: false, .. } => SensorPackRequired,
        I::Terms { duration: 0, .. } => InvalidWindowDuration,
        I::Terms {
            settled, duration, ..
        } => match settled.checked_add(duration) {
            Some(expires) => ReadSite { expires },
            None => ArithmeticOverflow,
        },
        I::Site { surveyed: None, .. } => ChunkNotAdmitted,
        I::Site {
            surveyed: Some(true),
            ..
        } => SiteAlreadySurveyed,
        I::Site { expires, .. } => Issued {
            expires_at_tick: expires,
            transfer_remaining: 1,
        },
        I::Window { op, now, record } => window(op, now, record),
        I::Holder { holder, actor, .. } if holder != actor => NotWindowHolder,
        I::Holder { op: Transfer, .. } => CheckRecipient,
        I::Holder { op: Consume, .. } => CheckStep,
        I::Holder { .. } => InvalidContinuation,
        I::Recipient {
            holder, recipient, ..
        } if holder == recipient => SelfTransferRejected,
        I::Recipient { remaining: 0, .. } => TransferLimitExhausted,
        I::Recipient { .. } => CheckEligibility,
        I::Eligibility {
            eligible: false, ..
        } => RecipientIneligibleForFrontierStep,
        I::Eligibility { expires, .. } => Transferred {
            expires_at_tick: expires,
            transfer_remaining: 0,
        },
        I::Step {
            allowed,
            requested,
            now,
        } => {
            if allowed != requested {
                return AllowedStepMismatch;
            }
            Consumed {
                executed_step: requested,
                consumed_at_tick: now,
                tenure_or_sovereignty_granted: false,
                public_baseline_published: true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::Op::*;
    use super::{Decision, Op, Window, decide};
    use serde_json::json;

    #[test]
    fn mode_and_admission_checks_precede_even_a_saved_site() {
        for op in [Admit, Survey, Transfer, Consume, Expire] {
            let start = I::Start { active: false, op };
            assert_eq!(decide(start), LegacyRuleModeDisabled);
        }
        assert_eq!(decide(I::Core { present: true }), ChunkAlreadyActiveCore);
        assert_eq!(decide(I::Core { present: false }), ReadAnchor);
        let missing = I::Link { present: false };
        assert_eq!(decide(missing), LogisticsOrCommsLinkMissing);
        assert_eq!(decide(I::Link { present: true }), ReadAdmission);
        assert_eq!(decide(I::Admission { found: true }), Replay);
        assert_eq!(decide(I::Admission { found: false }), DeriveSite);
    }

    #[test]
    fn only_a_face_can_admit_or_retry_even_at_coordinate_limits() {
        let test = |active, frontier, retry| {
            decide(I::Anchor {
                active,
                frontier,
                anchor: [i32::MIN, 0, 0],
                retry,
            })
        };
        let face = [i32::MIN, 0, -1];
        assert_eq!(test(true, face, false), ReadLink);
        assert_eq!(test(true, face, true), RetrySurvey);
        assert_eq!(test(false, face, true), NonAdjacentLeapfrogRejected);
        for xyz in [[i32::MIN, 1, 1], [i32::MAX; 3], [i32::MIN, 0, 0]] {
            assert_eq!(test(true, xyz, false), NonAdjacentLeapfrogRejected);
        }
    }

    #[test]
    fn public_tier_and_private_band_use_independent_bytes() {
        let seed = |prefix| serde_json::to_value(decide(I::Seed { prefix })).unwrap();
        let severe = seed([4, 5, 4, 3]);
        assert_eq!(severe["public_hazard_tier"], "severe_radiation_hazard");
        assert_eq!(severe["coarse_silhouette"], "fractured_ridge");
        let private = &severe["private"];
        assert_eq!(private["hidden_mineral_band"], "prime_motherlode");
        assert!(severe.get("hidden_mineral_band").is_none());
        assert_eq!(severe["public_baseline_published"], false);
        let tier = |id| seed([id, 0, 0, 0])["public_hazard_tier"].clone();
        assert_eq!(tier(0), "elevated_radiation_warning");
        assert_eq!(tier(1), "nominal_baseline");
        assert_eq!(tier(2), "nominal_baseline");
        assert_eq!(tier(3), "thermal_pulse_advisory");
    }

    #[test]
    fn semantic_replay_precedes_identity_and_current_window_reads() {
        let lookup = |op, saved| {
            decide(I::Receipt {
                op,
                fingerprint: 9,
                saved,
            })
        };
        for op in [Survey, Transfer, Consume] {
            assert_eq!(lookup(op, Some(9)), Replay);
            assert_eq!(lookup(op, Some(8)), SemanticConflict);
        }
        assert_eq!(lookup(Survey, None), CheckIdentity);
        assert_eq!(lookup(Consume, None), CheckConsumeRequest);
    }

    #[test]
    fn owner_whitespace_and_blank_request_denials_are_operation_specific() {
        let identity = |op, request_blank, trimmed_bytes| {
            decide(I::Identity {
                op,
                request_blank,
                owner_bytes: 3,
                trimmed_bytes,
            })
        };
        assert_eq!(identity(Survey, false, 2), InvalidWindowDuration);
        assert_eq!(identity(Survey, true, 3), InvalidWindowDuration);
        assert_eq!(identity(Survey, false, 3), CheckTerms);
        let denied = RecipientIneligibleForFrontierStep;
        assert_eq!(identity(Transfer, false, 0), denied);
        assert_eq!(identity(Transfer, false, 3), ReadWindow);
        let blank = I::ConsumeRequest { blank: true };
        assert_eq!(decide(blank), PioneerWindowNotActive);
    }

    #[test]
    fn sensor_precedes_duration_and_overflow_before_site() {
        let terms = |sensor, duration| {
            decide(I::Terms {
                sensor,
                settled: u64::MAX - 1,
                duration,
            })
        };
        assert_eq!(terms(false, 0), SensorPackRequired);
        assert_eq!(terms(true, 0), InvalidWindowDuration);
        assert_eq!(terms(true, 2), ArithmeticOverflow);
        assert_eq!(terms(true, 1), ReadSite { expires: u64::MAX });
        let expires = 8;
        let site = |surveyed| decide(I::Site { surveyed, expires });
        assert_eq!(site(None), ChunkNotAdmitted);
        assert_eq!(site(Some(true)), SiteAlreadySurveyed);
        assert_eq!(
            site(Some(false)),
            Issued {
                expires_at_tick: 8,
                transfer_remaining: 1,
            }
        );
    }

    fn lookup(op: Op, active: bool, now: u64) -> Decision {
        let expires = 8;
        let record = Some(Window { active, expires });
        decide(I::Window { op, now, record })
    }

    #[test]
    fn use_checks_lifecycle_before_deadline_and_expire_reverses_order() {
        for op in [Consume, Transfer] {
            assert_eq!(lookup(op, false, 8), PioneerWindowNotActive);
            assert_eq!(lookup(op, true, 8), PioneerWindowExpired);
            assert_eq!(lookup(op, true, 7), CheckHolder);
        }
        assert_eq!(lookup(Expire, false, 7), PioneerWindowNotActive);
        assert_eq!(lookup(Expire, false, 8), Unchanged);
        assert_eq!(
            lookup(Expire, true, 9),
            Expired {
                expired_at_tick: 9,
                public_baseline_published: true,
            }
        );
    }

    #[test]
    fn holder_and_self_checks_before_allowance_and_eligibility() {
        let holder = 7;
        let check = |op, actor| decide(I::Holder { op, holder, actor });
        assert_eq!(check(Transfer, 6), NotWindowHolder);
        assert_eq!(check(Transfer, 7), CheckRecipient);
        assert_eq!(check(Consume, 7), CheckStep);
        let give = |recipient, remaining| {
            decide(I::Recipient {
                holder: 7,
                recipient,
                remaining,
            })
        };
        assert_eq!(give(7, 0), SelfTransferRejected);
        assert_eq!(give(8, 0), TransferLimitExhausted);
        assert_eq!(give(8, 1), CheckEligibility);
    }

    #[test]
    fn transfer_exhausts_allowance_without_resetting_expiry() {
        let expires = 680;
        let transfer = |eligible| decide(I::Eligibility { eligible, expires });
        assert_eq!(transfer(false), RecipientIneligibleForFrontierStep);
        assert_eq!(
            transfer(true),
            Transferred {
                expires_at_tick: 680,
                transfer_remaining: 0,
            }
        );
    }

    #[test]
    fn consumption_publishes_only_the_baseline_and_never_grants_tenure() {
        let mut action = json!({
            "kind":"step","allowed":"micro_depot_anchor",
            "requested":"micro_depot_anchor","now":600
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({
                "kind":"consumed","executed_step":"micro_depot_anchor","consumed_at_tick":600,
                "tenure_or_sovereignty_granted":false,"public_baseline_published":true
            })
        );
        action["requested"] = json!("duo_rd_sample_lock");
        let step = serde_json::from_value(action.clone()).unwrap();
        assert_eq!(decide(step), AllowedStepMismatch);
        action["hidden_anomaly_kind"] = json!(1);
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
