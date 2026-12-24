//! Shared borrowed request, on-demand read contract, and decision logic for
//! `Action::GrantDataAccess` and `Action::RevokeDataAccess`.
//!
//! Both the in-memory (`World`) and paged (`TickFrame`) executors preserve their
//! own state lookup, pre-allocation charging, cancellation, event construction,
//! and commit boundaries while sharing this single admission decision order:
//! `owner_exists -> grantee_exists -> charge_distinct_check -> owner != grantee`.

/// Data-access permission operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) enum DataPermissionOp {
    Grant,
    Revoke,
}

impl DataPermissionOp {
    pub(in crate::world) const fn distinct_actors_note(self) -> &'static str {
        match self {
            Self::Grant => "data access grant requires distinct owner and grantee",
            Self::Revoke => "data access revoke requires distinct owner and grantee",
        }
    }

    pub(in crate::world) const fn is_grant(self) -> bool {
        matches!(self, Self::Grant)
    }
}

/// Borrowed admission input shared by `GrantDataAccess` and `RevokeDataAccess`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) struct DataPermissionRequest<'a> {
    pub(in crate::world) owner_agent_id: &'a str,
    pub(in crate::world) grantee_agent_id: &'a str,
    pub(in crate::world) op: DataPermissionOp,
}

/// Borrowed rejection outcome with zero heap allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) enum DataPermissionDenied<'a> {
    AgentNotFound(&'a str),
    DistinctActorsRequired(&'static str),
}

/// Admitted data-access permission mutation ready for Hot or Paged installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) struct AdmittedDataPermission<'a> {
    pub(in crate::world) owner_agent_id: &'a str,
    pub(in crate::world) grantee_agent_id: &'a str,
    pub(in crate::world) op: DataPermissionOp,
}

/// On-demand state read and work-charging adapter for Hot and Paged callers.
pub(in crate::world) trait DataPermissionRead {
    type Error;

    fn actor_exists(&mut self, actor: &str) -> Result<bool, Self::Error>;

    /// Charged only after both `owner_agent_id` and `grantee_agent_id` exist,
    /// immediately before comparing them for distinctness.
    fn charge_distinct_check(&mut self, bytes: usize) -> Result<(), Self::Error>;
}

/// Decide admission for `GrantDataAccess` or `RevokeDataAccess` in exact
/// short-circuit order:
/// 1. `owner_agent_id` exists
/// 2. `grantee_agent_id` exists
/// 3. charge distinct-actor comparison work
/// 4. `owner_agent_id != grantee_agent_id`
pub(in crate::world) fn decide<'a, R: DataPermissionRead>(
    read: &mut R,
    request: DataPermissionRequest<'a>,
) -> Result<Result<AdmittedDataPermission<'a>, DataPermissionDenied<'a>>, R::Error> {
    if !read.actor_exists(request.owner_agent_id)? {
        return Ok(Err(DataPermissionDenied::AgentNotFound(
            request.owner_agent_id,
        )));
    }
    if !read.actor_exists(request.grantee_agent_id)? {
        return Ok(Err(DataPermissionDenied::AgentNotFound(
            request.grantee_agent_id,
        )));
    }
    read.charge_distinct_check(request.owner_agent_id.len() + request.grantee_agent_id.len())?;
    if request.owner_agent_id == request.grantee_agent_id {
        return Ok(Err(DataPermissionDenied::DistinctActorsRequired(
            request.op.distinct_actors_note(),
        )));
    }
    Ok(Ok(AdmittedDataPermission {
        owner_agent_id: request.owner_agent_id,
        grantee_agent_id: request.grantee_agent_id,
        op: request.op,
    }))
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "data_permission_admission_tests.rs"]
mod tests;
