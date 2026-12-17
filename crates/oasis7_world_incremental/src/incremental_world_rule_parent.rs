//! Shared optional world_rules parent and parameterized Organization/Supply helpers.
pub(crate) use crate::{
    incremental_field_member::*,
    incremental_field_overlay::{WorldFieldOverlayErrorV1, lookup, required_member},
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_projection::WORLD_STATE_FIELDS,
    incremental_semantic_key::SEMANTIC_KEY_DOMAIN,
    incremental_utf8_output::Utf8Output,
};
pub(crate) use oasis7_formal_protocol::{
    incremental_execution::{ExecutionTransaction, RootSetV1},
    incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1},
    incremental_state::{
        MerkleNodeReader, StateDeltaV1, StateEntryV1, StateNamespaceV1, StatePageWriter,
        StateRootV1, StateScanBudget, StateScanContext, StateScanError,
    },
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
pub(crate) use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
pub(crate) use std::{
    cell::RefCell,
    io::{self, Cursor, Write},
};

pub(crate) fn descriptor() -> Result<FieldDescriptor, ValueTreeError> {
    WORLD_STATE_FIELDS
        .iter()
        .copied()
        .find(|field| {
            field.name == "world_rules"
                && field.owner == FieldOwner::WorldState
                && field.shape == FieldShape::Value
                && field.destination == FieldDestination::State(StateNamespaceV1::Authorization)
        })
        .ok_or(ValueTreeError::Invalid("world rules registration"))
}
fn presence<R: ValueNodeReader>(
    root: &[u8; 32],
    key: &WorldFieldKeyV1,
    semantic_bytes: u64,
    values: &mut ValueReadContext<'_, R>,
    record_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<bool, ValueTreeError> {
    let mut bytes = [0u8; 1];
    read_member_record_profile_v1(
        root,
        key,
        values,
        MemberReadProfileV1 {
            codec: MemberPayloadCodecV1::Bool,
            semantic_bytes,
            limits: MemberRecordLimitsV1 {
                semantic_bytes,
                payload_bytes: 1,
                record_bytes,
            },
        },
        &mut std::io::sink(),
        &mut Cursor::new(bytes.as_mut_slice()),
        &mut *cancelled,
    )?;
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    match bytes[0] {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(ValueTreeError::Invalid("world rules presence bool")),
    }
}

pub(crate) fn read_parent_fixed<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<(FieldDescriptor, bool), ValueTreeError> {
    context.check()?;
    let field = descriptor()?;
    let metadata = WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
        .map_err(ValueTreeError::Invalid)?;
    let root = context
        .lookup(&metadata)?
        .ok_or(ValueTreeError::Invalid("world rules missing metadata"))?;
    context.records().presence(&root, &metadata, 0)?;
    let (parent, bytes) = context.key(field, WorldFieldRecordKindV1::Entry, &())?;
    let root = context
        .lookup(&parent)?
        .ok_or(ValueTreeError::Invalid("world rules missing parent"))?;
    let present = presence(
        &root,
        &parent,
        bytes,
        &mut context.values,
        context.record_bytes,
        &mut context.cancelled,
    )?;
    Ok((field, present))
}

pub(crate) fn read_parent_overlay<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
) -> Result<(FieldDescriptor, bool), WorldFieldOverlayErrorV1> {
    let field = descriptor()?;
    let (parent, root, bytes) = required_member(field, transaction, records, error)?;
    let present = presence(
        &root,
        &parent,
        bytes,
        records.values,
        records.record_bytes,
        records.cancelled,
    )?;
    Ok((field, present))
}

#[derive(Clone, Copy)]
pub(crate) struct WorldRuleOuterKeyLabels {
    pub utf8: &'static str,
    pub semantic_domain: &'static str,
    pub key_depth: &'static str,
    pub key_root: &'static str,
    pub static_key_length: &'static str,
    pub static_key_utf8: &'static str,
    pub flat_orphan: &'static str,
    pub map_key_type: &'static str,
    pub truncated: &'static str,
    pub empty: &'static str,
    pub trailing_bytes: &'static str,
    pub prefix_bound: &'static str,
}

pub(crate) trait WorldRuleOuterOwner: Copy {
    const OUTER_LABELS: WorldRuleOuterKeyLabels;
    fn classify_outer_field(name: &str) -> Option<Self>;
}

pub(crate) struct WorldRuleOuterProbe<'a, K: WorldRuleOuterOwner> {
    prefix: [u8; 256],
    used: usize,
    owner: Option<K>,
    other: bool,
    remaining: Option<u64>,
    text: Utf8Output<'a, io::Sink>,
    pub bad: Option<&'static str>,
}

impl<'a, K: WorldRuleOuterOwner> WorldRuleOuterProbe<'a, K> {
    pub fn new(sink: &'a mut io::Sink) -> Self {
        Self {
            prefix: [0; 256],
            used: 0,
            owner: None,
            other: false,
            remaining: None,
            text: Utf8Output::new(sink, K::OUTER_LABELS.utf8),
            bad: None,
        }
    }
    fn fail(&mut self, reason: &'static str) -> io::Error {
        self.bad = Some(reason);
        io::Error::new(io::ErrorKind::InvalidData, reason)
    }
    fn head(&mut self) -> Result<(), &'static str> {
        let labels = K::OUTER_LABELS;
        let bytes = &self.prefix[..self.used];
        let common = bytes.len().min(SEMANTIC_KEY_DOMAIN.len());
        if bytes[..common] != SEMANTIC_KEY_DOMAIN[..common] {
            return Err(labels.semantic_domain);
        }
        let mut p = SEMANTIC_KEY_DOMAIN.len();
        if bytes.len() <= p {
            return Ok(());
        }
        let mut depth = 0;
        while bytes.get(p) == Some(&5) {
            depth += 1;
            p += 1;
            if depth > 16 {
                return Err(labels.key_depth);
            }
        }
        let Some(tag) = bytes.get(p) else {
            return Ok(());
        };
        p += 1;
        if *tag == 0 && depth == 0 {
            self.other = true;
            return Ok(());
        }
        if *tag != 1 {
            return Err(labels.key_root);
        }
        let Some(length) = bytes.get(p..p + 8) else {
            return Ok(());
        };
        p += 8;
        let length = u64::from_be_bytes(length.try_into().unwrap());
        if length > 128 {
            return Err(labels.static_key_length);
        }
        let Some(name) = bytes.get(p..p + length as usize) else {
            return Ok(());
        };
        p += length as usize;
        let name = std::str::from_utf8(name).map_err(|_| labels.static_key_utf8)?;
        let Some(owner) = K::classify_outer_field(name) else {
            self.other = true;
            return Ok(());
        };
        if depth != 1 {
            return Err(labels.flat_orphan);
        }
        let Some(tag) = bytes.get(p) else {
            return Ok(());
        };
        p += 1;
        if *tag != 1 {
            return Err(labels.map_key_type);
        }
        let Some(length) = bytes.get(p..p + 8) else {
            return Ok(());
        };
        self.owner = Some(owner);
        self.remaining = Some(u64::from_be_bytes(length.try_into().unwrap()));
        Ok(())
    }
    pub fn finish(&self) -> Result<Option<K>, ValueTreeError> {
        if let Some(reason) = self.bad {
            return Err(ValueTreeError::Invalid(reason));
        }
        if self.other {
            return Ok(None);
        }
        if self.remaining != Some(0) || !self.text.is_complete() {
            return Err(ValueTreeError::Invalid(K::OUTER_LABELS.truncated));
        }
        self.owner
            .map(Some)
            .ok_or(ValueTreeError::Invalid(K::OUTER_LABELS.empty))
    }
}

impl<K: WorldRuleOuterOwner> Write for WorldRuleOuterProbe<'_, K> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.other {
            return Ok(bytes.len());
        }
        if let Some(remaining) = self.remaining {
            if remaining == 0 {
                return Err(self.fail(K::OUTER_LABELS.trailing_bytes));
            }
            let take = (u128::from(remaining)).min(bytes.len() as u128) as usize;
            let n = self.text.write(&bytes[..take])?;
            self.remaining = Some(remaining - n as u64);
            return Ok(n);
        }
        if self.used == self.prefix.len() {
            return Err(self.fail(K::OUTER_LABELS.prefix_bound));
        }
        self.prefix[self.used] = bytes[0];
        self.used += 1;
        if let Err(reason) = self.head() {
            return Err(self.fail(reason));
        }
        Ok(1)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

macro_rules! define_world_rule_root_access_v1 {
    (
        owner_ty: $OwnerTy:ident,
        record_qual_ty: $RecordQualTy:ty,
        write_ref_fn: $write_ref_fn:path,
        pool_class_msg: $pool_class_msg:expr,
        requires_rules_msg: $requires_rules_msg:expr,
        requires_record_msg: $requires_record_msg:expr,
        root_reference_msg: $root_reference_msg:expr,
        owner_digest_msg: $owner_digest_msg:expr,
        root_binding_msg: $root_binding_msg:expr,
        outer_identity_msg: $outer_identity_msg:expr,
        validate_proof: |$proof_var:ident, $owner_var:ident, $digest_var:ident, $root_var:ident| $validate_expr:expr $(,)?
    ) => {
        pub(super) fn current<'p, M, R, E, C>(
            owner: $OwnerTy<'_>,
            proof: &'p $crate::incremental_world_rule_parent::ReservedValue<$RecordQualTy>,
            tx: &mut $crate::incremental_world_rule_parent::ExecutionTransaction<'_, M>,
            records: &mut $crate::incremental_world_rule_parent::InventoryValueReader<'_, '_, R, C>,
            error: &mut E,
        ) -> Result<
            (
                $crate::incremental_world_rule_parent::WorldFieldKeyV1,
                &'p $crate::incremental_world_rule_parent::StateRootV1,
            ),
            $crate::incremental_world_rule_parent::WorldFieldOverlayErrorV1,
        >
        where
            M: $crate::incremental_world_rule_parent::MerkleNodeReader,
            R: $crate::incremental_world_rule_parent::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_world_rule_parent::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_world_rule_parent::{
                Cursor, MemberPayloadCodecV1, MemberReadProfileV1, MemberRecordLimitsV1,
                MemoryClass, RECORD_ROOT_BYTES, RecordRootRefV1, StateNamespaceV1, ValueTreeError,
                WorldFieldKeyV1, lookup, read_member_record_profile_v1, read_parent_overlay,
            };
            if records.values.class != MemoryClass::Ordinary
                || !tx.uses_budget(records.values.memory)
                || !proof.uses_budget(records.values.memory)
                || !proof.permits_class(records.values.class)
            {
                return Err(ValueTreeError::Invalid($pool_class_msg).into());
            }
            let (_, present) = read_parent_overlay(tx, records, error)?;
            if !present {
                return Err(ValueTreeError::Invalid($requires_rules_msg).into());
            }
            let key = owner.outer().overlay_path(RecordPathV1::Record, records)?;
            let value = lookup(tx, &key.0, records, error)?
                .ok_or(ValueTreeError::Invalid($requires_record_msg))?;
            let _scratch = records
                .values
                .memory
                .reserve(RECORD_ROOT_BYTES + 4096, MemoryClass::Ordinary)
                .map_err(ValueTreeError::Memory)?;
            let mut bytes = [0; RECORD_ROOT_BYTES];
            read_member_record_profile_v1(
                &value,
                &key.0,
                records.values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::RecordRoot,
                    semantic_bytes: key.1,
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes: key.1,
                        payload_bytes: RECORD_ROOT_BYTES as u64,
                        record_bytes: records.record_bytes,
                    },
                },
                &mut std::io::sink(),
                &mut Cursor::new(bytes.as_mut_slice()),
                &mut *records.cancelled,
            )?;
            let reference = RecordRootRefV1::from_canonical_bytes(&bytes)
                .map_err(|_| ValueTreeError::Invalid($root_reference_msg))?;
            let digest = WorldFieldKeyV1::from_bytes(key.0.as_bytes())
                .map_err(ValueTreeError::Invalid)?
                .semantic_key
                .ok_or(ValueTreeError::Invalid($owner_digest_msg))?;
            let root = reference
                .validate_binding(&owner.schema(), &digest, StateNamespaceV1::Authorization)
                .map_err(|_| ValueTreeError::Invalid($root_binding_msg))?;
            {
                let $proof_var = proof;
                let $owner_var = owner;
                let $digest_var = &digest;
                let $root_var = root;
                $validate_expr
            }?;
            if (records.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok((key.0, proof.root()))
        }

        pub(super) fn store<W, C>(
            owner: $OwnerTy<'_>,
            outer: &$crate::incremental_world_rule_parent::WorldFieldKeyV1,
            delta: &$crate::incremental_world_rule_parent::ReservedValue<
                $crate::incremental_world_rule_parent::StateDeltaV1,
            >,
            write: &mut $crate::incremental_world_rule_parent::MemberRecordWriteContext<'_, W, C>,
        ) -> Result<
            $crate::incremental_world_rule_parent::MemberRecordV1,
            $crate::incremental_world_rule_parent::MemberRecordError,
        >
        where
            W: $crate::incremental_world_rule_parent::StatePageWriter,
            C: FnMut() -> bool,
        {
            use $crate::incremental_world_rule_parent::{MemberRecordError, ValueTreeError};
            inner_tree::persist(delta, write)?;
            let row = $write_ref_fn(owner, &delta.after, write)?;
            if row.field_key != *outer {
                return Err(MemberRecordError::Invalid($outer_identity_msg));
            }
            if (write.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok(row)
        }
    };
}
pub(crate) use define_world_rule_root_access_v1;

macro_rules! define_world_rule_record_open_v1 {
    (
        open_fn: $open_fn:ident,
        owner_ty: $OwnerTy:ident,
        family_qual_ty: $FamilyQualTy:ty,
        record_qual_ty: $RecordQualTy:ty,
        inspect_fn: $inspect_fn:path,
        family_pool_msg: $family_pool_msg:expr,
        roots_msg: $roots_msg:expr,
        namespace_msg: $namespace_msg:expr,
        root_binding_msg: $root_binding_msg:expr,
        owner_digest_msg: $owner_digest_msg:expr $(,)?
    ) => {
        pub fn $open_fn<M, R, E, C>(
            owner: $OwnerTy<'_>,
            roots: &$crate::incremental_world_rule_parent::RootSetV1,
            parent: &$crate::incremental_world_rule_parent::ReservedValue<$FamilyQualTy>,
            context: &mut $crate::incremental_world_rule_parent::WorldFieldReadContextV1<
                '_,
                M,
                R,
                E,
                C,
            >,
        ) -> Result<
            Option<$crate::incremental_world_rule_parent::ReservedValue<$RecordQualTy>>,
            $crate::incremental_world_rule_parent::ValueTreeError,
        >
        where
            M: $crate::incremental_world_rule_parent::MerkleNodeReader,
            R: $crate::incremental_world_rule_parent::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_world_rule_parent::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_world_rule_parent::{
                StateNamespaceV1, ValueTreeError, WorldFieldKeyV1,
            };
            context.check()?;
            if !parent.uses_budget(context.values.memory)
                || !parent.permits_class(context.values.class)
            {
                return Err(ValueTreeError::Invalid($family_pool_msg));
            }
            parent.validate_binding(
                &roots
                    .digest()
                    .map_err(|_| ValueTreeError::Invalid($roots_msg))?,
            )?;
            let auth = roots
                .state
                .iter()
                .find(|root| root.namespace == StateNamespaceV1::Authorization)
                .ok_or(ValueTreeError::Invalid($namespace_msg))?;
            if context.root != auth {
                return Err(ValueTreeError::Invalid($root_binding_msg));
            }
            let Some(child) = $inspect_fn(owner, context)? else {
                context.check()?;
                return Ok(None);
            };
            let (key, _) = owner.outer().fixed_path(RecordPathV1::Record, context)?;
            let digest = WorldFieldKeyV1::from_bytes(key.as_bytes())
                .map_err(ValueTreeError::Invalid)?
                .semantic_key
                .ok_or(ValueTreeError::Invalid($owner_digest_msg))?;
            let proof = closure::from_family(
                owner,
                digest,
                &child,
                context.values.memory,
                context.values.class,
            )?;
            context.check()?;
            Ok(Some(proof))
        }
    };
}
pub(crate) use define_world_rule_record_open_v1;

macro_rules! define_world_rule_family_v1 {
    (
        qualification_ty: $QualTy:ident,
        readmit_fn: $readmit_fn:ident,
        qualify_fn: $qualify_fn:ident,
        qualify_body_fn: $qualify_body_fn:path,
        binding_msg: $binding_msg:expr,
        readmit_msg: $readmit_msg:expr,
        closure_msg: $closure_msg:expr,
        cells_msg: $cells_msg:expr,
        scan_msg: $scan_msg:expr,
        owner_index: |$owner_var:ident| $index_expr:expr $(,)?
    ) => {
        #[derive(Debug)]
        pub struct $QualTy {
            roots: [u8; 32],
            records: [u64; 2],
            present: bool,
            class: $crate::incremental_world_rule_parent::MemoryClass,
        }
        impl $QualTy {
            pub fn validate_binding(
                &self,
                roots: &[u8; 32],
            ) -> Result<(), $crate::incremental_world_rule_parent::ValueTreeError> {
                if self.roots != *roots {
                    return Err(
                        $crate::incremental_world_rule_parent::ValueTreeError::Invalid(
                            $binding_msg,
                        ),
                    );
                }
                Ok(())
            }
            pub fn record_counts(&self) -> [u64; 2] {
                self.records
            }
            pub fn rules_present(&self) -> bool {
                self.present
            }
            pub(super) fn permits_class(
                &self,
                requested: $crate::incremental_world_rule_parent::MemoryClass,
            ) -> bool {
                $crate::incremental_qualification_class::allows(self.class, requested)
            }
        }

        pub fn $readmit_fn(
            source: &$crate::incremental_world_rule_parent::ReservedValue<$QualTy>,
            memory: &$crate::incremental_world_rule_parent::MemoryBudget,
        ) -> Result<
            $crate::incremental_world_rule_parent::ReservedValue<$QualTy>,
            $crate::incremental_world_rule_parent::ValueTreeError,
        > {
            use $crate::incremental_world_rule_parent::{MemoryClass, ValueTreeError};
            if !source.uses_budget(memory) || source.class != MemoryClass::Recovery {
                return Err(ValueTreeError::Invalid($readmit_msg));
            }
            let retained = memory.reserve(std::mem::size_of::<$QualTy>(), MemoryClass::Ordinary)?;
            Ok(retained.retain($QualTy {
                roots: source.roots,
                records: source.records,
                present: source.present,
                class: MemoryClass::Ordinary,
            }))
        }

        fn invalid() -> $crate::incremental_world_rule_parent::ValueTreeError {
            $crate::incremental_world_rule_parent::ValueTreeError::Invalid($closure_msg)
        }

        fn outer<M, R, E, C>(
            entry: &$crate::incremental_world_rule_parent::StateEntryV1,
            context: &mut $crate::incremental_world_rule_parent::WorldFieldReadContextV1<
                '_,
                M,
                R,
                E,
                C,
            >,
            inner_scan: &mut $crate::incremental_world_rule_parent::StateScanBudget,
            cells: &mut u64,
            max_payload: u64,
        ) -> Result<Option<usize>, $crate::incremental_world_rule_parent::ValueTreeError>
        where
            M: $crate::incremental_world_rule_parent::MerkleNodeReader,
            R: $crate::incremental_world_rule_parent::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_world_rule_parent::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_world_rule_parent::{
                Cursor, FIELD_MEMBER_HEADER_BYTES, MemberPayloadCodecV1, MemberReadProfileV1,
                MemberRecordLimitsV1, RECORD_ROOT_BYTES, RecordRootRefV1, StateNamespaceV1,
                ValueReadContext, ValueTreeError, WorldFieldKeyV1, WorldFieldReadContextV1,
                WorldFieldRecordKindV1, descriptor, read_member_record_header_v1,
                read_member_record_profile_v1,
            };
            if !entry.key.starts_with(b"oasis7.iws.world-field-key.v1\0") {
                return Ok(None);
            }
            let binding =
                WorldFieldKeyV1::from_bytes(&entry.key).map_err(ValueTreeError::Invalid)?;
            if binding.name != "world_rules" {
                return Ok(None);
            }
            let key = WorldFieldKeyV1::new(descriptor()?, binding.kind, binding.semantic_key)
                .map_err(ValueTreeError::Invalid)?;
            if key.as_bytes() != entry.key || entry.namespace != StateNamespaceV1::Authorization {
                return Err(invalid());
            }
            if binding.kind == WorldFieldRecordKindV1::Metadata {
                return Ok(None);
            }
            if binding.kind != WorldFieldRecordKindV1::Entry {
                return Err(invalid());
            }
            let info = read_member_record_header_v1(
                &entry.value,
                &key,
                &mut context.values,
                MemberRecordLimitsV1 {
                    semantic_bytes: context.semantic_bytes,
                    payload_bytes: context.record_bytes,
                    record_bytes: context.record_bytes,
                },
                &mut context.cancelled,
            )?;
            let root = context.values.load_root(&entry.value)?;
            let mut sink = std::io::sink();
            let mut probe = outer_key::OuterProbe::new(&mut sink);
            let result = context.values.read_range(
                &root,
                (FIELD_MEMBER_HEADER_BYTES + key.as_bytes().len()) as u64,
                info.semantic_bytes,
                &mut probe,
                &mut context.cancelled,
            );
            if let Some(reason) = probe.bad {
                return Err(ValueTreeError::Invalid(reason));
            }
            result?;
            let Some(owner) = probe.finish()? else {
                return Ok(None);
            };
            if info.codec != MemberPayloadCodecV1::RecordRoot
                || info.payload_bytes != RECORD_ROOT_BYTES as u64
            {
                return Err(invalid());
            }
            let mut bytes = [0; RECORD_ROOT_BYTES];
            read_member_record_profile_v1(
                &entry.value,
                &key,
                &mut context.values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::RecordRoot,
                    semantic_bytes: info.semantic_bytes,
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes: context.semantic_bytes,
                        payload_bytes: RECORD_ROOT_BYTES as u64,
                        record_bytes: context.record_bytes,
                    },
                },
                &mut std::io::sink(),
                &mut Cursor::new(bytes.as_mut_slice()),
                &mut context.cancelled,
            )?;
            let reference = RecordRootRefV1::from_canonical_bytes(&bytes).map_err(|_| invalid())?;
            let owner_digest = binding.semantic_key.ok_or_else(invalid)?;
            let child = reference
                .validate_binding(
                    &owner.schema(),
                    &owner_digest,
                    StateNamespaceV1::Authorization,
                )
                .map_err(|_| invalid())?;
            let mut inner = WorldFieldReadContextV1 {
                root: child,
                state: context.state,
                values: ValueReadContext {
                    source: context.values.source,
                    memory: context.values.memory,
                    class: context.values.class,
                    io: &mut *context.values.io,
                },
                key_work: &mut *context.key_work,
                semantic_bytes: context.semantic_bytes,
                record_bytes: context.record_bytes,
                take_state_error: &mut context.take_state_error,
                cancelled: &mut context.cancelled,
            };
            $qualify_body_fn(
                owner,
                owner_digest,
                &mut inner,
                inner_scan,
                cells,
                max_payload,
            )?;
            let $owner_var = owner;
            Ok(Some($index_expr))
        }

        pub fn $qualify_fn<M, R, E, C>(
            roots: &$crate::incremental_world_rule_parent::RootSetV1,
            context: &mut $crate::incremental_world_rule_parent::WorldFieldReadContextV1<
                '_,
                M,
                R,
                E,
                C,
            >,
            outer_scan: &mut $crate::incremental_world_rule_parent::StateScanBudget,
            inner_scan: &mut $crate::incremental_world_rule_parent::StateScanBudget,
            cells: &mut u64,
            max_payload: u64,
        ) -> Result<
            $crate::incremental_world_rule_parent::ReservedValue<$QualTy>,
            $crate::incremental_world_rule_parent::ValueTreeError,
        >
        where
            M: $crate::incremental_world_rule_parent::MerkleNodeReader,
            R: $crate::incremental_world_rule_parent::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_world_rule_parent::ValueTreeError>,
            C: FnMut() -> bool,
        {
            use $crate::incremental_world_rule_parent::{
                RefCell, StateNamespaceV1, StateScanContext, StateScanError, ValueReadContext,
                ValueTreeError, WorldFieldReadContextV1, read_parent_fixed,
            };
            roots.validate().map_err(|_| invalid())?;
            context.check()?;
            let auth = roots
                .state
                .iter()
                .find(|root| root.namespace == StateNamespaceV1::Authorization)
                .ok_or_else(invalid)?;
            if context.root != auth {
                return Err(invalid());
            }
            let (_, present) = read_parent_fixed(context)?;
            let memory = context.values.memory;
            let class = context.values.class;
            let state = context.state;
            let retained = memory.reserve(std::mem::size_of::<$QualTy>(), class)?;
            let cancelled = RefCell::new(&mut context.cancelled);
            let mut records = [0u64; 2];
            for root in &roots.state {
                let mut local = WorldFieldReadContextV1 {
                    root,
                    state,
                    values: ValueReadContext {
                        source: context.values.source,
                        memory,
                        class,
                        io: &mut *context.values.io,
                    },
                    key_work: &mut *context.key_work,
                    semantic_bytes: context.semantic_bytes,
                    record_bytes: context.record_bytes,
                    take_state_error: &mut context.take_state_error,
                    cancelled: || (cancelled.borrow_mut())(),
                };
                let result = StateScanContext {
                    source: state,
                    memory,
                    class,
                    io: &mut *outer_scan,
                }
                .visit_entries(
                    root,
                    |entry| {
                        *cells = cells
                            .checked_sub(1)
                            .ok_or(ValueTreeError::ResourceLimited($cells_msg))?;
                        if let Some(index) =
                            outer(entry, &mut local, inner_scan, cells, max_payload)?
                        {
                            records[index] = records[index].checked_add(1).ok_or_else(invalid)?;
                        }
                        Ok(())
                    },
                    || (cancelled.borrow_mut())(),
                );
                let original = (local.take_state_error)();
                if (cancelled.borrow_mut())() {
                    return Err(ValueTreeError::Cancelled);
                }
                if let Some(error) = original {
                    return Err(error);
                }
                match result {
                    Ok(_) => {}
                    Err(StateScanError::Visitor(error)) => return Err(error),
                    Err(StateScanError::Memory(error)) => {
                        return Err(ValueTreeError::Memory(error));
                    }
                    Err(StateScanError::Cancelled) => return Err(ValueTreeError::Cancelled),
                    Err(StateScanError::ResourceLimited) => {
                        return Err(ValueTreeError::ResourceLimited($scan_msg));
                    }
                    Err(StateScanError::Invalid(_) | StateScanError::Tree(_)) => {
                        return Err(invalid());
                    }
                }
            }
            if !present && records != [0; 2] {
                return Err(invalid());
            }
            let digest = roots.digest().map_err(|_| invalid())?;
            if (cancelled.borrow_mut())() {
                return Err(ValueTreeError::Cancelled);
            }
            Ok(retained.retain($QualTy {
                roots: digest,
                records,
                present,
                class,
            }))
        }

        pub(super) fn advanced(
            roots: [u8; 32],
            records: [u64; 2],
            present: bool,
            memory: &$crate::incremental_world_rule_parent::MemoryBudget,
            class: $crate::incremental_world_rule_parent::MemoryClass,
        ) -> Result<
            $crate::incremental_world_rule_parent::ReservedValue<$QualTy>,
            $crate::incremental_world_rule_parent::ValueTreeError,
        > {
            Ok(memory
                .reserve(std::mem::size_of::<$QualTy>(), class)?
                .retain($QualTy {
                    roots,
                    records,
                    present,
                    class,
                }))
        }
    };
}
pub(crate) use define_world_rule_family_v1;
