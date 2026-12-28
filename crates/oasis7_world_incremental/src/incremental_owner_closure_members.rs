use super::{OwnerKeyKind, OwnerSemanticKeyProbe, U64_SEMANTIC_BYTES, WorldStateOwnerError};
use crate::{
    incremental_field_member::{
        MemberPayloadCodecV1, MemberReadProfileV1, MemberRecordLimitsV1, WorldFieldKeyV1,
        WorldFieldRecordKindV1, read_member_record_profile_v1, read_member_record_v1,
    },
    incremental_projection::{
        FieldDescriptor, FieldDestination, FieldOwner, FieldShape, WORLD_STATE_FIELDS,
    },
    incremental_semantic_key::{SemanticKeyRefV1, read_semantic_key_v1},
    incremental_utf8_output::Utf8Output,
    incremental_world_id_sets::WorldIdSetFieldV1,
    incremental_world_number_maps::WorldNumberMapFieldV1,
    incremental_world_u64::WorldU64FieldV1,
};
use oasis7_formal_protocol::{
    incremental_state::StateNamespaceV1,
    incremental_value::{ValueNodeReader, ValueReadContext},
};
use std::io;

pub(super) fn registered_descriptor(
    owner: FieldOwner,
    namespace: StateNamespaceV1,
    shape: FieldShape,
    name: &str,
) -> Result<Option<(usize, FieldDescriptor)>, WorldStateOwnerError> {
    let mut found = None;
    for (index, field) in WORLD_STATE_FIELDS.iter().copied().enumerate() {
        if field.owner == owner
            && field.name == name
            && field.shape == shape
            && field.destination == FieldDestination::State(namespace)
        {
            if found.is_some() {
                return Err(WorldStateOwnerError::Invalid(
                    "ambiguous WorldState descriptor registration",
                ));
            }
            found = Some((index, field));
        }
    }
    Ok(found)
}

pub(super) fn u64_field(field: FieldDescriptor) -> Option<WorldU64FieldV1> {
    WorldU64FieldV1::ALL
        .into_iter()
        .find(|candidate| candidate.descriptor().ok() == Some(field))
}

pub(super) fn id_set_field(field: FieldDescriptor) -> Option<WorldIdSetFieldV1> {
    WorldIdSetFieldV1::ALL
        .into_iter()
        .find(|candidate| candidate.name() == field.name)
}

pub(super) fn number_map_field(field: FieldDescriptor) -> Option<WorldNumberMapFieldV1> {
    WorldNumberMapFieldV1::ALL
        .into_iter()
        .find(|candidate| candidate.name() == field.name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextByteOwnerField {
    ModuleStates,
    ModuleArtifactOwners,
    NodeIdentityBindings,
    NodeMainTokenAccountBindings,
}

impl TextByteOwnerField {
    fn from_descriptor(field: FieldDescriptor) -> Option<Self> {
        match field.name {
            "module_states" => Some(Self::ModuleStates),
            "module_artifact_owners" => Some(Self::ModuleArtifactOwners),
            "node_identity_bindings" => Some(Self::NodeIdentityBindings),
            "node_main_token_account_bindings" => Some(Self::NodeMainTokenAccountBindings),
            _ => None,
        }
    }

    pub(super) fn descriptor_matches(self, field: FieldDescriptor) -> bool {
        let (name, shape, namespace) = match self {
            Self::ModuleStates => (
                "module_states",
                FieldShape::ByteMap,
                StateNamespaceV1::Business,
            ),
            Self::ModuleArtifactOwners => (
                "module_artifact_owners",
                FieldShape::Map,
                StateNamespaceV1::Business,
            ),
            Self::NodeIdentityBindings => (
                "node_identity_bindings",
                FieldShape::Map,
                StateNamespaceV1::Authorization,
            ),
            Self::NodeMainTokenAccountBindings => (
                "node_main_token_account_bindings",
                FieldShape::Map,
                StateNamespaceV1::Authorization,
            ),
        };
        field.owner == FieldOwner::WorldState
            && field.name == name
            && field.shape == shape
            && field.destination == FieldDestination::State(namespace)
    }

    fn record_kind(self) -> WorldFieldRecordKindV1 {
        if self == Self::ModuleStates {
            WorldFieldRecordKindV1::Bytes
        } else {
            WorldFieldRecordKindV1::Entry
        }
    }

    fn payload_codec(self) -> MemberPayloadCodecV1 {
        if self == Self::ModuleStates {
            MemberPayloadCodecV1::Bytes
        } else {
            MemberPayloadCodecV1::Text
        }
    }

    fn payload_is_text(self) -> bool {
        self != Self::ModuleStates
    }
}

pub(super) fn text_byte_field(field: FieldDescriptor) -> Option<TextByteOwnerField> {
    TextByteOwnerField::from_descriptor(field)
}

pub(super) fn read_typed_member<R: ValueNodeReader>(
    value: &[u8; 32],
    field_key: &WorldFieldKeyV1,
    profile: OwnerMemberProfile,
    values: &mut ValueReadContext<'_, R>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), WorldStateOwnerError> {
    let mut key_probe = OwnerSemanticKeyProbe::new(profile.key_kind, profile.max_record_bytes);
    let mut payload = [0u8; 16];
    let payload_slice_len = usize::try_from(profile.payload_bytes)
        .ok()
        .filter(|len| *len <= payload.len())
        .ok_or(WorldStateOwnerError::Invalid("typed owner payload profile"))?;
    let result = read_member_record_v1(
        value,
        field_key,
        values,
        MemberRecordLimitsV1 {
            semantic_bytes: profile.max_record_bytes,
            payload_bytes: profile.payload_bytes,
            record_bytes: profile.max_record_bytes,
        },
        &mut key_probe,
        &mut &mut payload[..payload_slice_len],
        cancelled,
    );
    if key_probe.invalid {
        return Err(WorldStateOwnerError::Invalid(
            "typed owner semantic key profile",
        ));
    }
    let info = result.map_err(WorldStateOwnerError::Value)?;
    if !key_probe.finish() {
        return Err(WorldStateOwnerError::Invalid(
            "typed owner semantic key framing",
        ));
    }
    if info.codec != profile.codec || info.payload_bytes != profile.payload_bytes {
        return Err(WorldStateOwnerError::Invalid("typed owner payload profile"));
    }
    if profile.codec == MemberPayloadCodecV1::U64 {
        let _value = u64::from_be_bytes(payload[..8].try_into().unwrap());
    } else if profile.codec == MemberPayloadCodecV1::U128 {
        let _value = u128::from_be_bytes(payload);
    } else if profile.codec == MemberPayloadCodecV1::I64 {
        let _value = i64::from_be_bytes(payload[..8].try_into().unwrap());
    }
    Ok(())
}

pub(super) fn read_text_byte_member<R: ValueNodeReader>(
    owner: TextByteOwnerField,
    field: FieldDescriptor,
    key: &WorldFieldKeyV1,
    value: &[u8; 32],
    values: &mut ValueReadContext<'_, R>,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), WorldStateOwnerError> {
    if !owner.descriptor_matches(field) {
        return Err(WorldStateOwnerError::Invalid(
            "text/bytes owner descriptor mismatch",
        ));
    }
    let parsed =
        WorldFieldKeyV1::from_bytes(key.as_bytes()).map_err(WorldStateOwnerError::Invalid)?;
    if parsed.kind != owner.record_kind() {
        return Err(WorldStateOwnerError::Invalid(
            "text/bytes owner record kind",
        ));
    }

    let mut key_probe = OwnerSemanticKeyProbe::new(OwnerKeyKind::Text, max_value_bytes);
    let mut discarded = io::sink();
    let limits = MemberRecordLimitsV1 {
        semantic_bytes: max_value_bytes,
        payload_bytes: max_value_bytes,
        record_bytes: max_value_bytes,
    };
    let info = if owner.payload_is_text() {
        let mut payload_probe = Utf8Output::new(&mut discarded, "typed owner text payload UTF-8");
        let result = read_member_record_v1(
            value,
            key,
            values,
            limits,
            &mut key_probe,
            &mut payload_probe,
            cancelled,
        );
        if key_probe.invalid {
            return Err(WorldStateOwnerError::Invalid(
                "typed owner semantic key profile",
            ));
        }
        if payload_probe.is_invalid() {
            return Err(WorldStateOwnerError::Invalid(
                "typed owner text payload UTF-8",
            ));
        }
        let info = result.map_err(WorldStateOwnerError::Value)?;
        if !payload_probe.is_complete() {
            return Err(WorldStateOwnerError::Invalid(
                "typed owner text payload UTF-8 framing",
            ));
        }
        info
    } else {
        let result = read_member_record_v1(
            value,
            key,
            values,
            limits,
            &mut key_probe,
            &mut discarded,
            cancelled,
        );
        if key_probe.invalid {
            return Err(WorldStateOwnerError::Invalid(
                "typed owner semantic key profile",
            ));
        }
        result.map_err(WorldStateOwnerError::Value)?
    };

    if !key_probe.finish() {
        return Err(WorldStateOwnerError::Invalid(
            "typed owner semantic key framing",
        ));
    }
    if info.codec != owner.payload_codec() {
        return Err(WorldStateOwnerError::Invalid(
            "typed owner text/bytes payload profile",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct OwnerMemberProfile {
    pub(super) key_kind: OwnerKeyKind,
    pub(super) codec: MemberPayloadCodecV1,
    pub(super) payload_bytes: u64,
    pub(super) max_record_bytes: u64,
}

pub(super) fn id_set_key_kind(field: WorldIdSetFieldV1) -> OwnerKeyKind {
    match field {
        WorldIdSetFieldV1::CompletedLogisticsRoutes | WorldIdSetFieldV1::RetiredFactories => {
            OwnerKeyKind::Text
        }
        WorldIdSetFieldV1::SettledLogisticsTransits
        | WorldIdSetFieldV1::SettledFactoryBuilds
        | WorldIdSetFieldV1::SettledRecipeJobs => OwnerKeyKind::Action,
    }
}

pub(super) fn number_map_profile(
    field: WorldNumberMapFieldV1,
) -> (OwnerKeyKind, MemberPayloadCodecV1) {
    let key = if field == WorldNumberMapFieldV1::IndustrySettlementOrders {
        OwnerKeyKind::Action
    } else {
        OwnerKeyKind::Text
    };
    let codec = if matches!(
        field,
        WorldNumberMapFieldV1::ReputationWindowAccumulated
            | WorldNumberMapFieldV1::ReputationScores
    ) {
        MemberPayloadCodecV1::I64
    } else if field == WorldNumberMapFieldV1::MainTokenTreasuryBalances {
        MemberPayloadCodecV1::U128
    } else {
        MemberPayloadCodecV1::U64
    };
    (key, codec)
}

pub(super) fn read_u64_entry<R: ValueNodeReader>(
    scalar: WorldU64FieldV1,
    field: FieldDescriptor,
    key: WorldFieldKeyV1,
    value: &[u8; 32],
    values: &mut ValueReadContext<'_, R>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), WorldStateOwnerError> {
    if scalar.descriptor().ok() != Some(field) {
        return Err(WorldStateOwnerError::Invalid("u64 owner registration"));
    }
    let semantic_len = usize::try_from(U64_SEMANTIC_BYTES)
        .map_err(|_| WorldStateOwnerError::Invalid("u64 semantic key length"))?;
    let mut semantic = [0u8; 64];
    let mut semantic_output = &mut semantic[..semantic_len];
    let payload_len = 8usize;
    let mut payload = [0u8; 8];
    let mut payload_output = &mut payload[..];
    let record_limit = crate::incremental_field_member::FIELD_MEMBER_HEADER_BYTES
        .checked_add(key.as_bytes().len())
        .and_then(|size| size.checked_add(semantic_len))
        .and_then(|size| size.checked_add(payload_len))
        .and_then(|size| u64::try_from(size).ok())
        .ok_or(WorldStateOwnerError::Invalid("u64 record limit overflow"))?;
    let profile = MemberReadProfileV1 {
        codec: MemberPayloadCodecV1::U64,
        semantic_bytes: U64_SEMANTIC_BYTES,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: U64_SEMANTIC_BYTES,
            payload_bytes: 8,
            record_bytes: record_limit,
        },
    };
    let info = read_member_record_profile_v1(
        value,
        &key,
        values,
        profile,
        &mut semantic_output,
        &mut payload_output,
        cancelled,
    )
    .map_err(WorldStateOwnerError::Value)?;
    if info.codec != MemberPayloadCodecV1::U64
        || info.semantic_bytes != U64_SEMANTIC_BYTES
        || info.payload_bytes != 8
        || !semantic_output.is_empty()
        || !payload_output.is_empty()
        || read_semantic_key_v1(&semantic[..semantic_len]) != Ok(SemanticKeyRefV1::Unit)
    {
        return Err(WorldStateOwnerError::Invalid("u64 owner member profile"));
    }
    let _value = u64::from_be_bytes(payload);
    Ok(())
}
