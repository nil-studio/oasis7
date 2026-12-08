//! Concrete manifest DATA for the original install/activate change set.
//! This does not admit an Action, shadow modules, or publish governance.
#[cfg(test)]
#[path = "paged_tick_install_manifest_tests.rs"]
mod tests;
use crate::world::paged_actions::PagedActionError;
use oasis7_wasm_abi::{ModuleDeactivation, ModuleManifest, ModuleUpgrade};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickWorldManifest},
    manifest::Manifest,
};
use serde::{Serialize, Serializer, ser::SerializeMap};

#[derive(Serialize)]
struct Activation<'a> {
    module_id: &'a str,
    version: &'a str,
}

// Exact original ModuleChangeSet fields. Nested manifests use their original
// serializer; the regression oracle constructs the complete original struct.
#[derive(Serialize)]
struct InstallChanges<'a> {
    register: &'a [&'a ModuleManifest],
    activate: &'a [Activation<'a>],
    deactivate: &'a [ModuleDeactivation],
    upgrade: &'a [ModuleUpgrade],
}

struct Content<'a> {
    original: &'a serde_json::Map<String, serde_json::Value>,
    changes: InstallChanges<'a>,
}
impl Serialize for Content<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count =
            self.original.len() + usize::from(!self.original.contains_key("module_changes"));
        let mut map = serializer.serialize_map(Some(count))?;
        for (key, value) in self.original {
            if key != "module_changes" {
                map.serialize_entry(key, value)?;
            }
        }
        map.serialize_entry("module_changes", &self.changes)?;
        map.end()
    }
}

#[derive(Serialize)]
struct UpdatedManifest<'a> {
    version: u64,
    content: Content<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum InstallManifestFailure {
    ContentMustBeObject,
}

/// Build the concrete original install manifest without an unfunded JSON DOM.
/// The existing canonical serializer and generated Manifest reader own every
/// intermediate byte/value graph under this same continuing context.
pub(super) fn prepare<C: FnMut() -> bool>(
    original: &Manifest,
    module: &ModuleManifest,
    register: bool,
    activate: bool,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Result<OwnedTickWorldManifest, InstallManifestFailure>, PagedActionError> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        ctx.visit_tick_world_manifest_hash_source(original, 0)?;
        ctx.visit_tick_module_manifest_hash_source(module, 0)?;
        let serde_json::Value::Object(content) = &original.content else {
            return Ok(Err(InstallManifestFailure::ContentMustBeObject));
        };
        let modules = [module];
        let activations = [Activation {
            module_id: &module.module_id,
            version: &module.version,
        }];
        let projected = UpdatedManifest {
            version: original.version.saturating_add(1),
            content: Content {
                original: content,
                changes: InstallChanges {
                    register: if register { &modules } else { &[] },
                    activate: if activate { &activations } else { &[] },
                    deactivate: &[],
                    upgrade: &[],
                },
            },
        };
        let bytes = ctx.canonical_bytes(&projected, maximum)?;
        let manifest = ctx.decode_tick_world_manifest(&bytes, maximum)?;
        Ok(Ok(manifest))
    })
}
