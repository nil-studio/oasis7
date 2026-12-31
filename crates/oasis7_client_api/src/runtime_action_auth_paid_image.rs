//! The original signing JSON, with a retained output charge.
//! This is DATA only; the caller must still validate the proof and policy.
use super::*;
use crate::world_service_correlation::prepay_json_source_scan_v1;
use oasis7_wasm_abi::{CanonicalCborStreamError as Error, CapabilityCanonicalWorkV1};
use std::io::{self, Write};

pub struct PaidMainTokenSigningImageV1<C> {
    bytes: Vec<u8>,
    _fee: C,
}

impl<C> PaidMainTokenSigningImageV1<C> {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl<C> AsRef<[u8]> for PaidMainTokenSigningImageV1<C> {
    fn as_ref(&self) -> &[u8] {
        self.bytes()
    }
}

// The source is a fixed borrowed signing envelope, never arbitrary caller
// Serialize. Both JSON passes use the same codec and its original field order.
struct Sink<'a, A> {
    source: &'a A,
    maximum: usize,
    count: usize,
    output: Option<Vec<u8>>,
    first: Option<Error>,
}

impl<A: CapabilityCanonicalWorkV1> Write for Sink<'_, A> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.first.is_some() {
            return Err(io::ErrorKind::Other.into());
        }
        for part in bytes.chunks(8192) {
            if let Err(error) = self.source.charge_work(1, part.len() as u64) {
                self.first = Some(error);
                return Err(io::ErrorKind::Other.into());
            }
            let Some(next) = self
                .count
                .checked_add(part.len())
                .filter(|n| *n <= self.maximum)
            else {
                self.first = Some(Error::ResourceLimited("main token signing image bound"));
                return Err(io::ErrorKind::WriteZero.into());
            };
            if let Some(output) = &mut self.output {
                output.extend_from_slice(part);
            }
            self.count = next;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn pass<T: Serialize, A: CapabilityCanonicalWorkV1>(
    envelope: &T,
    sink: &mut Sink<'_, A>,
) -> Result<(), Error> {
    // Prepay string-escape scanning before serde_json's internal traversal;
    // the sink then charges the actual emitted bytes. No second field list.
    if !prepay_json_source_scan_v1(envelope, &mut |v, b| sink.source.charge_work(v, b))? {
        return Err(Error::Invalid("main token signing field trace"));
    }
    let result = serde_json::to_writer(&mut *sink, envelope);
    if let Some(error) = sink.first.take() {
        return Err(error);
    }
    result.map_err(|_| Error::Invalid("main token signing JSON"))?;
    sink.source.charge_work(0, 0)
}

fn encode<T: Serialize, A: CapabilityCanonicalWorkV1>(
    envelope: &T,
    maximum: usize,
    source: &A,
) -> Result<PaidMainTokenSigningImageV1<A::Charge>, Error> {
    // A bounded allowance for serde_json's fixed writer-error diagnostics
    // (no custom formatting hooks on these signing DTOs).
    const JSON_ERROR_SCRATCH: usize = 1024;
    source.charge_work(1, JSON_ERROR_SCRATCH as u64)?;
    let _scratch = source.reserve(JSON_ERROR_SCRATCH)?;
    let mut count = Sink {
        source,
        maximum,
        count: 0,
        output: None,
        first: None,
    };
    pass(envelope, &mut count)?;
    let n = count.count;
    let layout = std::mem::size_of::<PaidMainTokenSigningImageV1<A::Charge>>()
        .checked_add(n)
        .ok_or(Error::ResourceLimited("main token signing image layout"))?;
    source.charge_work(1, layout as u64)?;
    let fee = source.reserve(layout)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(n)
        .map_err(|_| Error::ResourceLimited("main token signing image allocation"))?;
    if bytes.capacity() != n {
        return Err(Error::ResourceLimited(
            "main token signing image exact capacity",
        ));
    }
    let mut output = Sink {
        source,
        maximum: n,
        count: 0,
        output: Some(bytes),
        first: None,
    };
    pass(envelope, &mut output)?;
    if output.count != n {
        return Err(Error::Invalid("main token signing image length changed"));
    }
    Ok(PaidMainTokenSigningImageV1 {
        bytes: output.output.take().expect("signing image output"),
        _fee: fee,
    })
}

/// Construct the exact legacy signing bytes for a parsed public
/// key and a borrowed action, with a caller-owned continuing meter. A signing
/// image does not establish signature validity, account binding or authority.
pub fn build_paid_main_token_signing_image_v1<A: CapabilityCanonicalWorkV1>(
    action: &runtime::Action,
    account_id: &str,
    public_key: &[u8; 32],
    maximum: usize,
    source: &A,
) -> Result<PaidMainTokenSigningImageV1<A::Charge>, Error> {
    build_paid_main_token_signing_image_with_context_v1(
        action, account_id, None, None, public_key, maximum, source,
    )
}

pub fn build_paid_main_token_signing_image_with_context_v1<A: CapabilityCanonicalWorkV1>(
    action: &runtime::Action,
    account_id: &str,
    chain_id: Option<&str>,
    controller_nonce: Option<u64>,
    public_key: &[u8; 32],
    maximum: usize,
    source: &A,
) -> Result<PaidMainTokenSigningImageV1<A::Charge>, Error> {
    if !source.is_metered() {
        return Err(Error::Invalid(
            "main token signing image requires metered source",
        ));
    }
    source.charge_work(1, 0)?;
    if !main_token_action_auth_required(action) {
        return Err(Error::Invalid("unsupported main token signing action"));
    }
    for part in account_id.as_bytes().chunks(8192) {
        source.charge_work(1 + part.len() as u64, part.len() as u64)?;
    }
    if let Some(raw_chain_id) = chain_id {
        for part in raw_chain_id.as_bytes().chunks(8192) {
            source.charge_work(1 + part.len() as u64, part.len() as u64)?;
        }
    }
    let account_id = account_id.trim();
    if account_id.is_empty() {
        return Err(Error::Invalid("empty main token signing account"));
    }
    source.charge_work(1, 96)?;
    let mut key_text = [0u8; 64];
    hex::encode_to_slice(public_key, &mut key_text)
        .map_err(|_| Error::Invalid("main token signing key encoding"))?;
    let key_text = std::str::from_utf8(&key_text).expect("ASCII hex");
    if let Some(transfer) = MainTokenTransferSigningData::from_runtime_action(action) {
        let envelope = crate::signing::transfer_signing_envelope(transfer, account_id, key_text);
        return encode(&envelope, maximum, source);
    }
    let envelope = main_token_signing_envelope_with_context(
        action,
        account_id,
        key_text,
        chain_id,
        controller_nonce,
    )
    .map_err(|_| Error::Invalid("unsupported main token signing action"))?;
    encode(&envelope, maximum, source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
    use oasis7_wasm_abi::{CanonicalCborAllocator, CanonicalCborWorkV1};
    use std::cell::{Cell, RefMut};

    struct Meter {
        pool: MemoryBudget,
        calls: Cell<usize>,
        fail_at: usize,
        peak: Cell<usize>,
    }

    impl Meter {
        fn new(limit: usize, fail_at: usize) -> Self {
            Self {
                pool: MemoryBudget::new(limit, 0).unwrap(),
                calls: Cell::new(0),
                fail_at,
                peak: Cell::new(0),
            }
        }
    }

    impl CanonicalCborAllocator for Meter {
        type Charge = MemoryReservation;
        fn reserve(&self, n: usize) -> Result<Self::Charge, Error> {
            let fee = self
                .pool
                .reserve(n, MemoryClass::Ordinary)
                .map_err(|_| Error::ResourceLimited("test memory"))?;
            self.peak.set(self.peak.get().max(self.pool.used()));
            Ok(fee)
        }

        fn charge_work(&self, _: u64, _: u64) -> Result<(), Error> {
            let call = self.calls.get() + 1;
            self.calls.set(call);
            if call == self.fail_at {
                return Err(Error::Cancelled);
            }
            Ok(())
        }
    }

    impl CapabilityCanonicalWorkV1 for Meter {
        type Loan<'a> = RefMut<'a, CanonicalCborWorkV1>;
        fn is_metered(&self) -> bool {
            true
        }

        fn loan_canonical_work(&self) -> Self::Loan<'_> {
            unreachable!("JSON never borrows CBOR counters")
        }
    }

    fn actions() -> Vec<runtime::Action> {
        vec![
            runtime::Action::TransferMainToken {
                from_account_id: "source".into(),
                to_account_id: "destination".into(),
                amount: 9,
                nonce: 3,
                asset_id: Some("main_token".into()),
                memo: Some("中文\n\0\\\"".repeat(128)),
                chain_id: Some("chain".into()),
                network_id: Some("network".into()),
                tx_version: Some(2),
                tx_type: Some("asset_transfer".into()),
                valid_until_unix_ms: Some(500),
                max_fee: Some(2),
                fee_asset_id: None,
                application_payload_hash: None,
                client_request_id: Some("request".into()),
                priority_tip: None,
            },
            runtime::Action::ClaimMainTokenVesting {
                bucket_id: "bucket".into(),
                beneficiary: "source".into(),
                nonce: 9,
                priority_tip: None,
                max_fee: None,
            },
            runtime::Action::InitializeMainTokenGenesis {
                allocations: vec![runtime::MainTokenGenesisAllocationPlan {
                    bucket_id: "bucket".into(),
                    ratio_bps: 10000,
                    recipient: "source".into(),
                    ..Default::default()
                }],
            },
            runtime::Action::DistributeMainTokenTreasury {
                proposal_id: 5,
                distribution_id: "dist".into(),
                bucket_id: "bucket".into(),
                distributions: vec![runtime::MainTokenTreasuryDistribution {
                    account_id: "source".into(),
                    amount: 9,
                }],
            },
            runtime::Action::TopUpRestrictedStarterClaimLiveopsPool {
                controller_account_id: "source".into(),
                top_up_id: "top-up".into(),
                amount: 2,
            },
            runtime::Action::UpdateRestrictedStarterClaimAdminRegistry {
                controller_account_id: "source".into(),
                next_admin_account_ids: vec!["a".into(), "b".into()],
            },
            runtime::Action::FundMainTokenTreasury {
                funding_id: "fund-1".into(),
                funder_account_id: "source".into(),
                target_bucket_id: "ecosystem_pool".into(),
                amount: 25,
                nonce: 1,
                memo: Some("bootstrap-topup".into()),
                priority_tip: None,
                max_fee: None,
            },
        ]
    }

    #[test]
    fn all_six_original_images_keep_exact_bytes_and_retained_peak() {
        let key = [0xAB; 32];
        for action in actions() {
            let expected =
                build_main_token_action_signing_payload(&action, "source", &hex::encode(key))
                    .unwrap();
            let source = Meter::new(usize::MAX, usize::MAX);
            let image = build_paid_main_token_signing_image_v1(
                &action,
                " source ",
                &key,
                expected.len(),
                &source,
            )
            .unwrap();
            assert_eq!(image.bytes(), expected);
            assert_eq!(
                source.pool.used(),
                expected.len()
                    + std::mem::size_of::<PaidMainTokenSigningImageV1<MemoryReservation>>()
            );
            let peak = source.peak.get();
            drop(image);
            assert_eq!(source.pool.used(), 0);
            let exact = Meter::new(peak, usize::MAX);
            let image = build_paid_main_token_signing_image_v1(
                &action,
                "source",
                &key,
                expected.len(),
                &exact,
            )
            .unwrap();
            drop(image);
            assert_eq!(exact.pool.used(), 0);
            let short = Meter::new(peak - 1, usize::MAX);
            assert!(matches!(
                build_paid_main_token_signing_image_v1(
                    &action,
                    "source",
                    &key,
                    expected.len(),
                    &short,
                ),
                Err(Error::ResourceLimited(_))
            ));
            assert_eq!(short.pool.used(), 0);
            assert!(matches!(
                build_paid_main_token_signing_image_v1(
                    &action,
                    "source",
                    &key,
                    expected.len() - 1,
                    &exact,
                ),
                Err(Error::ResourceLimited(_))
            ));
            assert_eq!(exact.pool.used(), 0);
        }
    }

    #[test]
    fn cancellation_keeps_original_cause_and_returns_all_fees() {
        let action = actions().pop().unwrap();
        let key = [7; 32];
        let source = Meter::new(usize::MAX, usize::MAX);
        drop(
            build_paid_main_token_signing_image_v1(&action, "source", &key, 4096, &source).unwrap(),
        );
        for fail_at in 1..=source.calls.get() {
            let stopped = Meter::new(usize::MAX, fail_at);
            assert!(matches!(
                build_paid_main_token_signing_image_v1(&action, "source", &key, 4096, &stopped,),
                Err(Error::Cancelled)
            ));
            assert_eq!(stopped.calls.get(), fail_at);
            assert_eq!(stopped.pool.used(), 0);
        }
    }

    #[test]
    fn paid_proof_verification_matches_all_six_and_threshold() {
        let private = "11".repeat(32);
        let public = hex::encode(
            SigningKey::from_bytes(&[0x11; 32])
                .verifying_key()
                .to_bytes(),
        );
        let private2 = "22".repeat(32);
        let public2 = hex::encode(
            SigningKey::from_bytes(&[0x22; 32])
                .verifying_key()
                .to_bytes(),
        );
        let mut cases = Vec::new();
        for mut action in actions() {
            let account = if let runtime::Action::TransferMainToken {
                from_account_id, ..
            } = &mut action
            {
                *from_account_id = format!("oc:pk:{public}");
                from_account_id.clone()
            } else {
                "source".to_owned()
            };
            let proof =
                sign_main_token_runtime_action_auth(&action, &account, &public, &private).unwrap();
            if matches!(
                &action,
                runtime::Action::InitializeMainTokenGenesis { .. }
                    | runtime::Action::FundMainTokenTreasury { .. }
            ) {
                let threshold = sign_threshold_main_token_runtime_action_auth(
                    &action,
                    &account,
                    2,
                    &[(&public, &private), (&public2, &private2)],
                )
                .unwrap();
                cases.push((action.clone(), threshold));
            }
            cases.push((action, proof));
        }
        for (action, proof) in cases {
            let expected = verify_main_token_runtime_action_auth(&action, &proof).unwrap();
            let source = Meter::new(usize::MAX, usize::MAX);
            let verified = verify_main_token_runtime_action_auth_with_work_v1(
                &action,
                &proof,
                16 << 20,
                &source,
            )
            .unwrap();
            assert_eq!(verified.verified(), &expected);
            assert!(source.pool.used() > 0);
            let peak = source.peak.get();
            let calls = source.calls.get();
            drop(verified);
            assert_eq!(source.pool.used(), 0);
            let exact = Meter::new(peak, usize::MAX);
            drop(
                verify_main_token_runtime_action_auth_with_work_v1(
                    &action,
                    &proof,
                    16 << 20,
                    &exact,
                )
                .unwrap(),
            );
            assert_eq!(exact.pool.used(), 0);
            let short = Meter::new(peak - 1, usize::MAX);
            assert!(matches!(
                verify_main_token_runtime_action_auth_with_work_v1(
                    &action,
                    &proof,
                    16 << 20,
                    &short,
                ),
                Err(PaidMainTokenAuthErrorV1::Work(Error::ResourceLimited(_)))
            ));
            assert_eq!(short.pool.used(), 0);
            for fail_at in [1, calls / 2, calls] {
                let stopped = Meter::new(usize::MAX, fail_at);
                assert!(matches!(
                    verify_main_token_runtime_action_auth_with_work_v1(
                        &action,
                        &proof,
                        16 << 20,
                        &stopped,
                    ),
                    Err(PaidMainTokenAuthErrorV1::Work(Error::Cancelled))
                ));
                assert_eq!(stopped.pool.used(), 0);
            }
            let mut bad = proof.clone();
            if let Some(signature) = bad.signature.as_mut() {
                signature.push('0');
            } else {
                bad.participant_signatures[1] = bad.participant_signatures[0].clone();
            }
            let expected = verify_main_token_runtime_action_auth(&action, &bad).unwrap_err();
            let source = Meter::new(usize::MAX, usize::MAX);
            let refusal = verify_main_token_runtime_action_auth_with_work_v1(
                &action,
                &bad,
                16 << 20,
                &source,
            )
            .unwrap_err();
            let PaidMainTokenAuthErrorV1::Protocol(refusal) = refusal else {
                panic!("expected legacy protocol refusal");
            };
            assert_eq!(refusal.error(), &expected);
            assert!(source.pool.used() > 0);
            drop(refusal);
            assert_eq!(source.pool.used(), 0);
        }
    }
}
