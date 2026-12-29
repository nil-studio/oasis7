use crate::{
    incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext},
    incremental_semantic_key::SemanticKeyBudget,
};
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueReadContext};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};

pub(crate) fn ordinary_value_read_context<'a, R>(
    source: &'a R,
    memory: &'a MemoryBudget,
    io: &'a mut ValueIoBudget,
) -> ValueReadContext<'a, R> {
    ValueReadContext {
        source,
        memory,
        class: MemoryClass::Ordinary,
        io,
    }
}

pub(crate) fn member_write_context<'a, W>(
    sink: &'a mut W,
    memory: &'a MemoryBudget,
    io: &'a mut ValueIoBudget,
    key_work: &'a mut SemanticKeyBudget,
    limits: MemberRecordLimitsV1,
) -> MemberRecordWriteContext<'a, W, fn() -> bool> {
    fn never_cancel() -> bool {
        false
    }
    MemberRecordWriteContext {
        sink,
        memory,
        io,
        key_work,
        limits,
        cancelled: never_cancel,
    }
}
