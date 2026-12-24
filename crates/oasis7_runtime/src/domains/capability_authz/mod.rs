//! Capability authorization bounded context: live grant projection,
//! authority/parent/audience validation, and trusted command staging.

use crate::World;
use crate::world::capability_authorization;

mod catalog;
pub(crate) mod command_projection;
pub(crate) mod effect_receipt_projection;
pub(crate) mod transaction;
mod validation;
