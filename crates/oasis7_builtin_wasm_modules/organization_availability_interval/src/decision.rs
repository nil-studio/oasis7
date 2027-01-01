//! One interval after receipt, system, policy and controller checks. Pin the
//! event, registration, clock, staged prefix and paid cursors across steps.
//! Keys intern exact bytes per walk, with 0 reserved for the empty string.
//! The host verifies all bindings, manifest sources and certificate authority,
//! propagates read failures, retains reservations and publishes atomically.
use serde::{Deserialize, Serialize};

type Key = u64;
const UNKNOWN: &str = "availability_unknown";
const INVALID_ASSET: &str = "organization_manifest_asset_source_invalid";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    enabled: u64,
    registered_through: u64,
    // Effective last interval for the embedded organization, including extends.
    #[serde(deserialize_with = "Option::deserialize")]
    accounted_through: Option<u64>,
    // Latest staged watermark for the requested organization.
    #[serde(deserialize_with = "Option::deserialize")]
    staged_through: Option<u64>,
}

impl Coverage {
    fn expected_from(&self) -> u64 {
        self.enabled
            .max(self.registered_through)
            .max(self.accounted_through.unwrap_or_default())
            .max(self.staged_through.unwrap_or_default())
            .saturating_add(1)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Record { from: u64 },
    Finalize {},
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Unknown,
    Certified,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Last {
    evidence: Evidence,
    through: u64,
    binding: Key,
    receipt: Key,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Deposit {
    organization: Key,
    material: Key,
    amount: i64,
    held: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Sparse preparation charges the requested ID and reads its last row
    // first. If IDs differ, read the embedded ID too. Then read staged time.
    TargetRead {
        requested: Key,
        registered: Key,
    },
    Select {
        request: Request,
        event_binding: Key,
        through: u64,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        coverage: Option<Coverage>,
    },
    // Both passes charge the embedded organization length before comparison.
    Asset {
        registered: Key,
        organization: Key,
        collecting: bool,
    },
    // Charge ID + material + organization before each receipt. A null
    // command denotes any command other than DepositOrganizationEstate.
    Receipt {
        id: Key,
        result: Key,
        asset: Deposit,
        #[serde(deserialize_with = "Option::deserialize")]
        command: Option<Deposit>,
    },
    ReceiptsEnd {},
    Contributor {
        present: bool,
    },
    AssetsEnd {
        collecting: bool,
    },
    ManifestHashed {},
    // After looking up the requested organization's expected root and
    // charging its length. Hold the computed root reservation through Record.
    Roots {
        actual: Key,
        expected: Key,
    },
    Proposal {
        #[serde(deserialize_with = "Option::deserialize")]
        derived: Option<u64>,
        claimed: u64,
    },
    AuthorityVerified {},
    CertificateHashed {
        from: u64,
        through: u64,
        now: u64,
        world_writes: bool,
        notice: bool,
        remedy: bool,
        event_binding: Key,
        registration_receipt: Key,
        certificate_hash: Key,
    },
    // After the unconditional registration binding + receipt charge, even
    // without a previous target. Through includes the latest staged extend.
    FinalizeCharged {
        expected_from: u64,
        through: u64,
        event_binding: Key,
        registration_binding: Key,
        registration_receipt: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        target_last: Option<Last>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied {
        reason: &'static str,
    },
    ReadAccountedThenStaged,
    ReadStaged,
    ReadAsset,
    ReadReceipt,
    ReadContributor,
    CountAsset,
    ReserveAndRescan,
    InsertAsset,
    HashManifest,
    ReadExpectedRoot,
    HashPreimage,
    VerifyAuthority,
    HashCertificate,
    ChargeFinalization {
        expected_from: u64,
    },
    // Both effects set the registration watermark to through.
    Extend {
        through: u64,
        pause: &'static str,
    },
    Append {
        from: u64,
        through: u64,
        world_writes: bool,
        notice: bool,
        remedy: bool,
        evidence: Evidence,
        binding: Key,
        registration_receipt: Key,
        certificate_hash: Key,
        pause: Option<&'static str>,
    },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn select(request: Request, binding: Key, end: u64, now: u64, row: Option<Coverage>) -> Decision {
    if matches!(request, Request::Record { .. }) && binding == 0 {
        return deny("world_binding_required");
    }
    let Some(row) = row else {
        return deny("organization_continuity_not_enabled");
    };
    let expected_from = row.expected_from();
    match request {
        Request::Record { from } => {
            if from != expected_from
                || end < from
                || end > now
                || end.saturating_sub(from).saturating_add(1) > 10_000
            {
                deny("availability_interval_not_contiguous_or_bounded")
            } else {
                Decision::ReadAsset
            }
        }
        Request::Finalize {} if end == now && end >= expected_from => {
            Decision::ChargeFinalization { expected_from }
        }
        Request::Finalize {} => deny("availability_unknown_finalization_not_current_or_contiguous"),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::TargetRead { requested, registered } if requested == registered => ReadStaged,
        I::TargetRead { .. } => ReadAccountedThenStaged,
        I::Select { request, event_binding, through, now, coverage } => {
            select(request, event_binding, through, now, coverage)
        }
        I::Asset { registered, organization, .. } if registered != organization => ReadAsset,
        I::Asset { collecting: false, .. } => ReadReceipt,
        I::Asset { collecting: true, .. } => InsertAsset,
        I::Receipt { id, result, asset, command } => {
            if result != id || command.as_ref() != Some(&asset) {
                ReadReceipt
            } else if id == 0 || asset.material == 0 || asset.amount <= 0 {
                deny(INVALID_ASSET)
            } else {
                ReadContributor
            }
        }
        I::ReceiptsEnd {} => deny("organization_manifest_source_receipt_missing"),
        I::Contributor { present: false } => deny(INVALID_ASSET),
        I::Contributor { present: true } => CountAsset,
        I::AssetsEnd { collecting: false } => ReserveAndRescan,
        // Host pays insertion lookups by (embedded ID, outer key) then
        // scans in that order. The manifest preimage contains the ID twice.
        I::AssetsEnd { collecting: true } => HashManifest,
        I::ManifestHashed {} => ReadExpectedRoot,
        I::Roots { actual, expected } if actual != expected => deny("organization_manifest_drift"),
        I::Roots { .. } => HashPreimage,
        I::Proposal { derived: None, .. } => deny("organization_availability_proposal_id_invalid"),
        I::Proposal { derived, claimed } if derived != Some(claimed) => {
            deny("organization_availability_proposal_id_mismatch")
        }
        I::Proposal { .. } => VerifyAuthority,
        I::AuthorityVerified {} => HashCertificate,
        I::CertificateHashed {
            from,
            through,
            now,
            world_writes,
            notice,
            remedy,
            event_binding,
            registration_receipt,
            certificate_hash,
        } => Append {
            from,
            through,
            world_writes,
            notice,
            remedy,
            evidence: Evidence::Certified,
            binding: event_binding,
            registration_receipt,
            certificate_hash,
            pause: if through < now {
                Some(UNKNOWN)
            } else if !(world_writes && notice && remedy) {
                Some("service_unavailable")
            } else {
                None
            },
        },
        I::FinalizeCharged {
            expected_from,
            through,
            event_binding,
            registration_binding,
            registration_receipt,
            target_last,
        } => {
            if target_last.is_some_and(|row| {
                row.evidence == Evidence::Unknown
                    && row.through.saturating_add(1) == expected_from
                    && row.binding == registration_binding
                    && row.receipt == registration_receipt
            }) {
                Extend { through, pause: UNKNOWN }
            } else {
                Append {
                    from: expected_from,
                    through,
                    world_writes: false,
                    notice: false,
                    remedy: false,
                    evidence: Evidence::Unknown,
                    binding: event_binding,
                    registration_receipt,
                    certificate_hash: 0,
                    pause: Some(UNKNOWN),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Evidence, Input as I, Last, Request::*, decide, deny, select};
    use serde_json::json;

    fn coverage() -> Option<super::Coverage> {
        Some(super::Coverage {
            enabled: 4,
            registered_through: 5,
            accounted_through: Some(7),
            staged_through: Some(6),
        })
    }

    #[test]
    fn record_binding_before_missing_registration() {
        let step = select(Record { from: 1 }, 0, 1, 1, None);
        assert_eq!(step, deny("world_binding_required"));
        let missing = select(Finalize {}, 0, 1, 1, None);
        assert_eq!(missing, deny("organization_continuity_not_enabled"));
    }

    #[test]
    fn record_limit_inclusive_and_contiguous() {
        let run = |from, end| select(Record { from }, 1, end, 20_000, coverage());
        assert_eq!(run(8, 10_007), ReadAsset);
        assert!(matches!(run(8, 10_008), Denied { .. }));
        assert!(matches!(run(7, 10), Denied { .. }));
    }

    #[test]
    fn finalize_has_no_record_limit_and_requires_a_charge() {
        let run = |end| select(Finalize {}, 1, end, 20_000, coverage());
        assert_eq!(run(20_000), ChargeFinalization { expected_from: 8 });
        assert!(matches!(run(19_999), Denied { .. }));
    }

    #[test]
    fn maximum_staged_watermark_saturates() {
        let mut row = coverage().unwrap();
        row.staged_through = Some(u64::MAX);
        assert_eq!(row.expected_from(), u64::MAX);
        let step = I::TargetRead { requested: 1, registered: 2 };
        assert_eq!(decide(step), ReadAccountedThenStaged);
    }

    #[test]
    fn no_early_asset_error_before_receipt_match() {
        let asset = json!({"organization":1,"material":0,"amount":0,"held":true});
        let run = |result: u64| {
            let step = json!({
                "kind":"receipt","id":2,"result":result,"asset":asset,"command":asset
            });
            decide(serde_json::from_value(step).unwrap())
        };
        assert_eq!(run(3), ReadReceipt);
        assert_eq!(run(2), deny(super::INVALID_ASSET));
    }

    #[test]
    fn lag_precedes_unavailable_and_current_can_clear_pause() {
        let run = |through: u64, remedy: bool| {
            let step = json!({"kind":"certificate_hashed","from":8,"through":through,"now":10,
                "world_writes":true,"notice":true,"remedy":remedy,"event_binding":2,
                "registration_receipt":3,"certificate_hash":4});
            let result = decide(serde_json::from_value(step).unwrap());
            serde_json::to_value(result).unwrap()["pause"].clone()
        };
        assert_eq!(run(9, false), "availability_unknown");
        assert_eq!(run(10, false), "service_unavailable");
        assert!(run(10, true).is_null());
    }

    #[test]
    fn extension_matches_registration_but_append_uses_event_binding() {
        let run = |evidence, binding| decide(I::FinalizeCharged {
            expected_from: 8,
            through: 12,
            event_binding: 1,
            registration_binding: 2,
            registration_receipt: 3,
            target_last: Some(Last { evidence, through: 7, binding, receipt: 3 }),
        });
        assert!(matches!(run(Evidence::Unknown, 2), Extend { through: 12, .. }));
        assert!(matches!(run(Evidence::Certified, 2), Append { binding: 1, .. }));
        assert!(matches!(run(Evidence::Unknown, 1), Append { certificate_hash: 0, .. }));
    }
}
