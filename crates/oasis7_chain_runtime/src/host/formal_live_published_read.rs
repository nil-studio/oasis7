//! Pin the current World and anchor together without blocking new publications
//! while an owned World copy is in progress.
use super::{
    FormalReadError, FormalReadResult, PinnedReadCut, PublishedReadCut, PublishedReadState,
};
use std::sync::Arc;

impl PublishedReadState {
    // World contains process-local RefCell state. Pin one immutable cut by
    // handle, then serialize copies of *that* World outside the publisher
    // mutex. A retired cut remains alive only while its readers need it.
    pub(super) fn pin(&self) -> FormalReadResult<PinnedReadCut> {
        self.current
            .lock()
            .map_err(|_| FormalReadError::Internal("formal read publication lock poisoned".into()))?
            .as_ref()
            .cloned()
            .ok_or_else(|| FormalReadError::NotReady("formal read publication is not ready".into()))
    }

    pub(crate) fn current(&self) -> Result<PublishedReadCut, String> {
        self.current_for_read().map_err(|error| error.to_string())
    }

    pub(crate) fn current_for_read(&self) -> FormalReadResult<PublishedReadCut> {
        self.with_current(|cut, publication| {
            drop(publication);
            cut.clone()
        })
    }

    /// Borrow one atomic World/anchor cut for a small local observation. The
    /// callback must not perform network or retained-history reads: publication
    /// holds this same lock. Callers that need an owned cut still use `current`.
    pub(crate) fn observe<T>(
        &self,
        read: impl FnOnce(&PublishedReadCut) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with_current(|cut, _publication| read(cut))
            .map_err(|error| error.to_string())?
    }

    fn with_current<T>(
        &self,
        read: impl FnOnce(&PublishedReadCut, std::sync::MutexGuard<'_, Option<PinnedReadCut>>) -> T,
    ) -> FormalReadResult<T> {
        loop {
            // Never wait for a deep copy with the publication lock held.
            // Once both locks are held, only call the observer if the exact
            // pinned object is still published, even at identical heights.
            let pinned = self.pin()?;
            let cut = pinned
                .lock()
                .map_err(|_| FormalReadError::Internal("formal read cut lock poisoned".into()))?;
            let current = self.current.lock().map_err(|_| {
                FormalReadError::Internal("formal read publication lock poisoned".into())
            })?;
            if current
                .as_ref()
                .is_some_and(|live| Arc::ptr_eq(live, &pinned))
            {
                return Ok(read(&cut, current));
            }
        }
    }
}
