//! Charged page observation shared by closed typed-family validators.
//! This tracker has no schema/authority knowledge. Only the owning validator
//! can decide that its complete typed closure has been traversed successfully.
pub(crate) use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::MemoryBudget;
pub(crate) use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use std::sync::Arc;
pub(crate) use std::{cell::RefCell, collections::BTreeSet};

#[derive(Clone, Copy)]
pub(crate) struct TrackingLabels {
    pub(crate) allowance: &'static str,
    pub(crate) hash: &'static str,
    pub(crate) page_limit: &'static str,
    pub(crate) state_bound: &'static str,
    pub(crate) state_digest: &'static str,
    pub(crate) state_tracking: &'static str,
    pub(crate) value_admission: &'static str,
}

pub(crate) struct Tracking<'a, W> {
    pub(crate) pages: ReservedValue<RefCell<BTreeSet<[u8; 32]>>>,
    max: usize,
    class: MemoryClass,
    sink: Option<&'a mut W>,
    pub(crate) error: Option<ValueTreeError>,
    labels: TrackingLabels,
}
impl<'a, W: ValueNodeWriter> Tracking<'a, W> {
    pub(crate) fn new(
        memory: &MemoryBudget,
        class: MemoryClass,
        max: usize,
        sink: Option<&'a mut W>,
        labels: TrackingLabels,
    ) -> Result<Self, ValueTreeError> {
        let bytes = max
            .checked_mul(128)
            .and_then(|n| n.checked_add(4096))
            .ok_or(ValueTreeError::ResourceLimited(labels.allowance))?;
        let retained = memory.reserve(bytes, class)?;
        Ok(Self {
            pages: retained.retain(RefCell::new(BTreeSet::new())),
            max,
            class,
            sink,
            error: None,
            labels,
        })
    }

    fn note(
        &mut self,
        id: [u8; 32],
        bytes: &[u8],
        memory: &MemoryBudget,
    ) -> Result<(), ValueTreeError> {
        if *blake3::hash(bytes).as_bytes() != id {
            return Err(ValueTreeError::Invalid(self.labels.hash));
        }
        if self.pages.borrow().contains(&id) {
            return Ok(());
        }
        if self.pages.borrow().len() >= self.max {
            return Err(ValueTreeError::ResourceLimited(self.labels.page_limit));
        }
        if let Some(sink) = self.sink.as_mut() {
            let charge = memory.reserve(bytes.len(), self.class)?;
            sink.put_node(id, charge.retain(bytes.to_vec()))?;
        }
        self.pages.borrow_mut().insert(id);
        Ok(())
    }
}
pub(crate) struct State<'a, 's, M, W> {
    pub(crate) source: &'a M,
    pub(crate) tracking: &'a RefCell<Tracking<'s, W>>,
    pub(crate) memory: &'a MemoryBudget,
}
impl<M: MerkleNodeReader, W: ValueNodeWriter> MerkleNodeReader for State<'_, '_, M, W> {
    type Node = M::Node;
    fn allocation_class(&self) -> Option<MemoryClass> {
        self.source.allocation_class()
    }
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        self.source.allocation_budget()
    }
    fn read_node(&self, digest: &str, max: usize) -> Result<Option<Self::Node>, String> {
        let page = self.source.read_node(digest, max)?;
        if let Some(page) = page.as_ref() {
            let result = if page.as_ref().len() > max {
                Err(ValueTreeError::Invalid(
                    self.tracking.borrow().labels.state_bound,
                ))
            } else {
                let hash = blake3::hash(page.as_ref());
                if hash.to_hex().as_str() != digest {
                    Err(ValueTreeError::Invalid(
                        self.tracking.borrow().labels.state_digest,
                    ))
                } else {
                    self.tracking
                        .borrow_mut()
                        .note(*hash.as_bytes(), page.as_ref(), self.memory)
                }
            };
            if let Err(error) = result {
                self.tracking.borrow_mut().error = Some(error);
                return Err(self.tracking.borrow().labels.state_tracking.into());
            }
        }
        Ok(page)
    }
}
pub(crate) struct Values<'a, 's, R, W> {
    pub(crate) source: &'a R,
    pub(crate) tracking: &'a RefCell<Tracking<'s, W>>,
}
impl<R: ValueNodeReader, W: ValueNodeWriter> ValueNodeReader for Values<'_, '_, R, W> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        let page = self.source.read_node(id, max, memory, class)?;
        if page.len() > max || page.capacity() > page.reserved_bytes() || !page.uses_budget(memory)
        {
            return Err(ValueTreeError::Invalid(
                self.tracking.borrow().labels.value_admission,
            ));
        }
        self.tracking.borrow_mut().note(*id, &page, memory)?;
        Ok(page)
    }
}
pub(crate) struct NoSink;
impl ValueNodeWriter for NoSink {
    fn put_node(&mut self, _: [u8; 32], _: ReservedValue<Vec<u8>>) -> Result<(), ValueTreeError> {
        unreachable!("mark does not write")
    }
}

macro_rules! define_qualified_family_pages_v1 {
    (
        pages_ty: $PagesTy:ident,
        qualification_ty: $QualTy:ty,
        work_ty: $WorkTy:ident<$lt:lifetime> {
            $(pub $work_field:ident : $work_field_ty:ty),+ $(,)?
        },
        mark_fn: $mark_fn:ident,
        transfer_fn: $transfer_fn:ident,
        labels: $labels:expr,
        qualify: |$roots:ident, $ctx:ident, $work:ident| $qualify_expr:expr $(,)?
    ) => {
        pub struct $PagesTy {
            pages: $crate::incremental_family_page_tracking::ReservedValue<
                $crate::incremental_family_page_tracking::RefCell<
                    $crate::incremental_family_page_tracking::BTreeSet<[u8; 32]>,
                >,
            >,
            qualification: $crate::incremental_family_page_tracking::ReservedValue<$QualTy>,
        }
        impl $PagesTy {
            pub fn visit_pages<E>(
                &self,
                mut visitor: impl FnMut(&[u8; 32]) -> Result<(), E>,
            ) -> Result<(), E> {
                for page in self.pages.borrow().iter() {
                    visitor(page)?;
                }
                Ok(())
            }
            pub fn contains(&self, page: &[u8; 32]) -> bool {
                self.pages.borrow().contains(page)
            }
            pub fn page_count(&self) -> usize {
                self.pages.borrow().len()
            }
            pub fn qualification(
                &self,
            ) -> &$crate::incremental_family_page_tracking::ReservedValue<$QualTy> {
                &self.qualification
            }
        }
        pub struct $WorkTy<$lt> {
            $(pub $work_field: $work_field_ty,)+
        }
        fn collect<M, R, E, C, W>(
            $roots: &$crate::incremental_family_page_tracking::RootSetV1,
            context: &mut $crate::incremental_field_read::WorldFieldReadContextV1<'_, M, R, E, C>,
            $work: &mut $WorkTy<'_>,
            sink: Option<&mut W>,
        ) -> Result<$PagesTy, $crate::incremental_family_page_tracking::ValueTreeError>
        where
            M: $crate::incremental_family_page_tracking::MerkleNodeReader,
            R: $crate::incremental_family_page_tracking::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_family_page_tracking::ValueTreeError>,
            C: FnMut() -> bool,
            W: $crate::incremental_family_page_tracking::ValueNodeWriter,
        {
            use $crate::incremental_family_page_tracking::{
                RefCell, State, Tracking, ValueReadContext, ValueTreeError, Values,
            };
            context.check()?;
            let memory = context.values.memory;
            let tracking = RefCell::new(Tracking::new(
                memory,
                context.values.class,
                $work.max_pages,
                sink,
                $labels,
            )?);
            let state = State { source: context.state, tracking: &tracking, memory };
            let values = Values { source: context.values.source, tracking: &tracking };
            let qualification = {
                let mut tracked_context = $crate::incremental_field_read::WorldFieldReadContextV1 {
                    root: context.root,
                    state: &state,
                    values: ValueReadContext {
                        source: &values,
                        memory,
                        class: context.values.class,
                        io: &mut *context.values.io,
                    },
                    key_work: &mut *context.key_work,
                    semantic_bytes: context.semantic_bytes,
                    record_bytes: context.record_bytes,
                    take_state_error: || {
                        tracking.borrow_mut().error.take().or_else(&mut context.take_state_error)
                    },
                    cancelled: &mut context.cancelled,
                };
                let $ctx = &mut tracked_context;
                $qualify_expr
            }?;
            if (context.cancelled)() {
                return Err(ValueTreeError::Cancelled);
            }
            if let Some(error) = tracking.borrow_mut().error.take() {
                return Err(error);
            }
            Ok($PagesTy { pages: tracking.into_inner().pages, qualification })
        }
        pub fn $mark_fn<M, R, E, C>(
            roots: &$crate::incremental_family_page_tracking::RootSetV1,
            context: &mut $crate::incremental_field_read::WorldFieldReadContextV1<'_, M, R, E, C>,
            work: &mut $WorkTy<'_>,
        ) -> Result<$PagesTy, $crate::incremental_family_page_tracking::ValueTreeError>
        where
            M: $crate::incremental_family_page_tracking::MerkleNodeReader,
            R: $crate::incremental_family_page_tracking::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_family_page_tracking::ValueTreeError>,
            C: FnMut() -> bool,
        {
            collect::<M, R, E, C, $crate::incremental_family_page_tracking::NoSink>(
                roots, context, work, None,
            )
        }
        pub fn $transfer_fn<M, R, E, C, W>(
            roots: &$crate::incremental_family_page_tracking::RootSetV1,
            context: &mut $crate::incremental_field_read::WorldFieldReadContextV1<'_, M, R, E, C>,
            work: &mut $WorkTy<'_>,
            sink: &mut W,
        ) -> Result<$PagesTy, $crate::incremental_family_page_tracking::ValueTreeError>
        where
            M: $crate::incremental_family_page_tracking::MerkleNodeReader,
            R: $crate::incremental_family_page_tracking::ValueNodeReader,
            W: $crate::incremental_family_page_tracking::ValueNodeWriter,
            E: FnMut() -> Option<$crate::incremental_family_page_tracking::ValueTreeError>,
            C: FnMut() -> bool,
        {
            collect(roots, context, work, Some(sink))
        }
    };
}
pub(crate) use define_qualified_family_pages_v1;

macro_rules! define_value_read_family_pages_v1 {
    (
        pages_ty: $PagesTy:ident,
        qualification_ty: $QualTy:ty,
        context_ty: $ContextTy:ident,
        work_ty: $WorkTy:ty,
        qualify_fn: $qualify_fn:path,
        mark_fn: $mark_fn:ident,
        transfer_fn: $transfer_fn:ident,
        labels: $labels:expr $(,)?
    ) => {
        pub struct $PagesTy {
            pages: $crate::incremental_family_page_tracking::ReservedValue<
                $crate::incremental_family_page_tracking::RefCell<
                    $crate::incremental_family_page_tracking::BTreeSet<[u8; 32]>,
                >,
            >,
            qualification: $crate::incremental_family_page_tracking::ReservedValue<$QualTy>,
        }
        impl $PagesTy {
            pub fn visit_pages<E>(
                &self,
                mut visitor: impl FnMut(&[u8; 32]) -> Result<(), E>,
            ) -> Result<(), E> {
                for page in self.pages.borrow().iter() {
                    visitor(page)?;
                }
                Ok(())
            }
            pub fn page_count(&self) -> usize {
                self.pages.borrow().len()
            }
            pub fn contains(&self, id: &[u8; 32]) -> bool {
                self.pages.borrow().contains(id)
            }
            pub fn qualification(
                &self,
            ) -> &$crate::incremental_family_page_tracking::ReservedValue<$QualTy> {
                &self.qualification
            }
        }
        fn collect<M, R, E, C, W>(
            roots: &$crate::incremental_family_page_tracking::RootSetV1,
            context: &mut $ContextTy<'_, M, R, E, C>,
            work: &mut $WorkTy,
            max_pages: usize,
            sink: Option<&mut W>,
        ) -> Result<$PagesTy, $crate::incremental_family_page_tracking::ValueTreeError>
        where
            M: $crate::incremental_family_page_tracking::MerkleNodeReader,
            R: $crate::incremental_family_page_tracking::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_family_page_tracking::ValueTreeError>,
            C: FnMut() -> bool,
            W: $crate::incremental_family_page_tracking::ValueNodeWriter,
        {
            use $crate::incremental_family_page_tracking::{
                MemoryClass, RefCell, State, Tracking, ValueReadContext, ValueTreeError, Values,
            };
            if (context.cancelled)() {
                return Err(ValueTreeError::Cancelled);
            }
            let memory = context.values.memory;
            let tracking = RefCell::new(Tracking::new(
                memory,
                MemoryClass::Ordinary,
                max_pages,
                sink,
                $labels,
            )?);
            let state = State {
                source: context.state,
                tracking: &tracking,
                memory,
            };
            let values = Values {
                source: context.values.source,
                tracking: &tracking,
            };
            let qualification = $qualify_fn(
                roots,
                &mut $ContextTy {
                    state: &state,
                    values: ValueReadContext {
                        source: &values,
                        memory,
                        class: context.values.class,
                        io: &mut *context.values.io,
                    },
                    key_work: &mut *context.key_work,
                    semantic_bytes: context.semantic_bytes,
                    record_bytes: context.record_bytes,
                    max_payload_bytes: context.max_payload_bytes,
                    outer_scan: &mut *context.outer_scan,
                    take_state_error: || {
                        tracking
                            .borrow_mut()
                            .error
                            .take()
                            .or_else(&mut context.take_state_error)
                    },
                    cancelled: &mut context.cancelled,
                },
                work,
            )?;
            if (context.cancelled)() {
                return Err(ValueTreeError::Cancelled);
            }
            Ok($PagesTy {
                pages: tracking.into_inner().pages,
                qualification,
            })
        }
        pub fn $mark_fn<M, R, E, C>(
            roots: &$crate::incremental_family_page_tracking::RootSetV1,
            context: &mut $ContextTy<'_, M, R, E, C>,
            work: &mut $WorkTy,
            max_pages: usize,
        ) -> Result<$PagesTy, $crate::incremental_family_page_tracking::ValueTreeError>
        where
            M: $crate::incremental_family_page_tracking::MerkleNodeReader,
            R: $crate::incremental_family_page_tracking::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_family_page_tracking::ValueTreeError>,
            C: FnMut() -> bool,
        {
            collect::<M, R, E, C, $crate::incremental_family_page_tracking::NoSink>(
                roots, context, work, max_pages, None,
            )
        }
        pub fn $transfer_fn<M, R, E, C, W>(
            roots: &$crate::incremental_family_page_tracking::RootSetV1,
            context: &mut $ContextTy<'_, M, R, E, C>,
            work: &mut $WorkTy,
            max_pages: usize,
            sink: &mut W,
        ) -> Result<$PagesTy, $crate::incremental_family_page_tracking::ValueTreeError>
        where
            M: $crate::incremental_family_page_tracking::MerkleNodeReader,
            R: $crate::incremental_family_page_tracking::ValueNodeReader,
            E: FnMut() -> Option<$crate::incremental_family_page_tracking::ValueTreeError>,
            C: FnMut() -> bool,
            W: $crate::incremental_family_page_tracking::ValueNodeWriter,
        {
            collect(roots, context, work, max_pages, Some(sink))
        }
    };
}
pub(crate) use define_value_read_family_pages_v1;

#[cfg(test)]
mod tests {
    use super::*;

    struct Sink;
    impl ValueNodeWriter for Sink {
        fn put_node(
            &mut self,
            _: [u8; 32],
            bytes: ReservedValue<Vec<u8>>,
        ) -> Result<(), ValueTreeError> {
            assert_eq!(bytes.as_slice(), b"page");
            Ok(())
        }
    }

    #[test]
    fn transfer_copy_uses_the_selected_recovery_class() {
        let memory = MemoryBudget::new(1 << 20, 1 << 20).unwrap();
        {
            let mut sink = Sink;
            let mut tracking = Tracking::new(
                &memory,
                MemoryClass::Recovery,
                1,
                Some(&mut sink),
                TrackingLabels {
                    allowance: "test allowance",
                    hash: "test hash",
                    page_limit: "test page limit",
                    state_bound: "test state bound",
                    state_digest: "test state digest",
                    state_tracking: "test tracking",
                    value_admission: "test value admission",
                },
            )
            .unwrap();
            let id = *blake3::hash(b"page").as_bytes();
            tracking.note(id, b"page", &memory).unwrap();
            assert!(tracking.pages.borrow().contains(&id));
        }
        assert_eq!(memory.used(), 0);
    }
}
