//! Borrowed visual contract parsing. No mutation is installed or authorized.
use super::*;
use oasis7_domain_types::geometry::GeoPos;
use serde_json::Value;
use std::fmt;

#[derive(Debug)]
pub enum VisualParseError<'a, E> {
    Work(E),
    Invalid {
        kind: &'static str,
        detail: VisualParseDetail<'a>,
    },
    // GeoPos only receives three verified numeric scalars below. Its error
    // formats a fixed field name and one f64; it cannot capture an input graph.
    Position {
        kind: &'static str,
        error: serde_json::Error,
    },
}
#[derive(Debug)]
pub enum VisualParseDetail<'a> {
    Required(&'static str),
    TooLong(&'static str, usize),
    Missing(&'static str),
    Unknown(&'a str),
    Shape(&'static str),
    ModuleMismatch(&'a str, &'a str),
}
impl<E: fmt::Debug> fmt::Display for VisualParseError<'_, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Work(error) => write!(f, "{error:?}"),
            Self::Position { kind, error } => {
                write!(f, "invalid {kind} module visual payload: {error}")
            }
            Self::Invalid { kind, detail } => {
                write!(f, "invalid {kind} module visual payload: ")?;
                match detail {
                    VisualParseDetail::Required(field) => write!(f, "{field} is required"),
                    VisualParseDetail::TooLong(field, n) => {
                        write!(f, "{field} exceeds maximum of {n} bytes")
                    }
                    VisualParseDetail::Missing(field) => write!(f, "missing field `{field}`"),
                    VisualParseDetail::Unknown(field) => write!(f, "unknown field `{field}`"),
                    VisualParseDetail::Shape(expected) => write!(f, "expected {expected}"),
                    VisualParseDetail::ModuleMismatch(entity, emitter) => write!(
                        f,
                        "entity module_id {entity} does not match emitter module_id {emitter}"
                    ),
                }
            }
        }
    }
}
#[derive(Debug)]
pub enum ModuleVisualAnchorRef<'a> {
    Agent(&'a str),
    Location(&'a str),
    Absolute(GeoPos),
}
#[derive(Debug)]
pub struct ModuleVisualEntityRef<'a> {
    pub entity_id: &'a str,
    pub module_id: &'a str,
    pub kind: &'a str,
    pub label: Option<&'a str>,
    pub anchor: ModuleVisualAnchorRef<'a>,
}
#[derive(Debug)]
pub enum ModuleVisualMutationRef<'a> {
    Upsert(ModuleVisualEntityRef<'a>),
    Remove(&'a str),
}
impl ModuleVisualMutationRef<'_> {
    /// Ordinary DTO construction. A bounded consumer must admit these exact
    /// strings before calling this method; borrowing alone is not a charge.
    pub fn into_owned(self) -> ModuleVisualMutation {
        match self {
            Self::Remove(id) => ModuleVisualMutation::Remove(id.to_owned()),
            Self::Upsert(entity) => ModuleVisualMutation::Upsert(ModuleVisualEntity {
                entity_id: entity.entity_id.to_owned(),
                module_id: entity.module_id.to_owned(),
                kind: entity.kind.to_owned(),
                label: entity.label.map(str::to_owned),
                anchor: match entity.anchor {
                    ModuleVisualAnchorRef::Agent(id) => ModuleVisualAnchor::Agent {
                        agent_id: id.to_owned(),
                    },
                    ModuleVisualAnchorRef::Location(id) => ModuleVisualAnchor::Location {
                        location_id: id.to_owned(),
                    },
                    ModuleVisualAnchorRef::Absolute(pos) => ModuleVisualAnchor::Absolute { pos },
                },
            }),
        }
    }
}
// This parser replaces the old private payload schema; the actual shared DTO
// and anchor variants remain exhaustively coupled to its owned conversion.
const _: fn(&ModuleVisualEntity) = |ModuleVisualEntity {
                                        entity_id: _,
                                        module_id: _,
                                        kind: _,
                                        label: _,
                                        anchor: _,
                                    }| {};
fn invalid<'a, E>(kind: &'static str, detail: VisualParseDetail<'a>) -> VisualParseError<'a, E> {
    VisualParseError::Invalid { kind, detail }
}
fn charge<E>(
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
    visits: u64,
    bytes: usize,
    depth: usize,
) -> Result<(), VisualParseError<'static, E>> {
    work(visits, bytes as u64, depth).map_err(VisualParseError::Work)
}
fn fields<'a, E, const N: usize>(
    value: &'a Value,
    names: [&'static str; N],
    strict: bool,
    kind: &'static str,
    depth: usize,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<[Option<&'a Value>; N], VisualParseError<'a, E>> {
    charge(work, 1, 0, depth)?;
    let mut out = [None; N];
    match value {
        Value::Object(map) => {
            charge(work, map.len() as u64, 0, depth)?;
            for (key, value) in map {
                let mut found = false;
                for (index, name) in names.iter().enumerate() {
                    charge(work, 1, key.len().saturating_add(name.len()), depth)?;
                    if key == name {
                        out[index] = Some(value);
                        found = true;
                        break;
                    }
                }
                if strict && !found {
                    return Err(invalid(kind, VisualParseDetail::Unknown(key)));
                }
            }
        }
        Value::Array(values) => {
            if values.len() > N {
                return Err(invalid(
                    kind,
                    VisualParseDetail::Shape("a fixed-length struct"),
                ));
            }
            charge(work, values.len() as u64, 0, depth)?;
            for (slot, value) in out.iter_mut().zip(values) {
                *slot = Some(value);
            }
        }
        _ => {
            return Err(invalid(
                kind,
                VisualParseDetail::Shape("an object or struct sequence"),
            ));
        }
    }
    Ok(out)
}
fn required<'a, E>(
    value: Option<&'a Value>,
    name: &'static str,
    kind: &'static str,
) -> Result<&'a Value, VisualParseError<'a, E>> {
    value.ok_or_else(|| invalid(kind, VisualParseDetail::Missing(name)))
}
fn string<'a, E>(
    value: Option<&'a Value>,
    name: &'static str,
    kind: &'static str,
    depth: usize,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<&'a str, VisualParseError<'a, E>> {
    let value = required(value, name, kind)?;
    let Value::String(value) = value else {
        return Err(invalid(kind, VisualParseDetail::Shape("a string")));
    };
    charge(work, 3, value.len().saturating_mul(3), depth)?;
    Ok(value)
}
fn bounded<'a, E>(
    value: &'a str,
    name: &'static str,
    maximum: usize,
    nonempty: bool,
    kind: &'static str,
) -> Result<&'a str, VisualParseError<'a, E>> {
    if nonempty && value.trim().is_empty() {
        return Err(invalid(kind, VisualParseDetail::Required(name)));
    }
    if value.len() > maximum {
        return Err(invalid(kind, VisualParseDetail::TooLong(name, maximum)));
    }
    Ok(value.trim())
}
fn anchor<'a, E>(
    value: &'a Value,
    kind: &'static str,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<ModuleVisualAnchorRef<'a>, VisualParseError<'a, E>> {
    let [tag, data] = fields(value, ["type", "data"], false, kind, 3, work)?;
    let tag = string(tag, "type", kind, 4, work)?;
    let data = required(data, "data", kind)?;
    // The original adjacently tagged enum decodes its struct variants through
    // Content's struct-variant visitor, which accepts objects but not sequence
    // bodies. Ordinary payload/GeoPos structs retain their sequence forms.
    if !data.is_object() {
        return Err(invalid(
            kind,
            VisualParseDetail::Shape("an anchor struct variant object"),
        ));
    }
    match tag {
        "agent" => {
            let [id] = fields(data, ["agent_id"], false, kind, 4, work)?;
            Ok(ModuleVisualAnchorRef::Agent(string(
                id, "agent_id", kind, 5, work,
            )?))
        }
        "location" => {
            let [id] = fields(data, ["location_id"], false, kind, 4, work)?;
            Ok(ModuleVisualAnchorRef::Location(string(
                id,
                "location_id",
                kind,
                5,
                work,
            )?))
        }
        "absolute" => {
            let [pos] = fields(data, ["pos"], false, kind, 4, work)?;
            let pos = required(pos, "pos", kind)?;
            let values = fields(pos, ["x_cm", "y_cm", "z_cm"], false, kind, 5, work)?;
            for (value, name) in values.into_iter().zip(["x_cm", "y_cm", "z_cm"]) {
                if !required(value, name, kind)?.is_number() {
                    return Err(invalid(
                        kind,
                        VisualParseDetail::Shape("a numeric coordinate"),
                    ));
                }
            }
            // Do not reimplement exact integer-float conversion or its legacy
            // edge behavior. All untagged candidates are scalar Numbers now.
            charge(work, 4, 1024, 6)?;
            let pos = GeoPos::deserialize(pos)
                .map_err(|error| VisualParseError::Position { kind, error })?;
            Ok(ModuleVisualAnchorRef::Absolute(pos))
        }
        _ => Err(invalid(
            kind,
            VisualParseDetail::Shape("an agent, location, or absolute anchor"),
        )),
    }
}
/// Borrows all strings and preserves legacy accepted payload forms. The
/// callback accounts this operation's visits/bytes/depth continuously. A caller
/// claiming bounded allocations also retains a 1 KiB transient diagnostic
/// slot before entry for GeoPos's fixed numeric-error formatting; no arbitrary
/// input graph reaches that scalar decoder.
pub fn parse_module_visual_emit_borrowed<'a, E>(
    event: &'a ModuleEmitEvent,
    work: &mut impl FnMut(u64, u64, usize) -> Result<(), E>,
) -> Result<Option<ModuleVisualMutationRef<'a>>, VisualParseError<'a, E>> {
    charge(work, 1, event.kind.len(), 0)?;
    let kind = match event.kind.as_str() {
        MODULE_VISUAL_ENTITY_UPSERTED_KIND | "ModuleVisualEntityUpserted" => {
            MODULE_VISUAL_ENTITY_UPSERTED_KIND
        }
        MODULE_VISUAL_ENTITY_REMOVED_KIND | "ModuleVisualEntityRemoved" => {
            MODULE_VISUAL_ENTITY_REMOVED_KIND
        }
        _ => return Ok(None),
    };
    charge(work, 3, event.module_id.len().saturating_mul(3), 1)?;
    let module = bounded(
        &event.module_id,
        "module_id",
        MAX_IDENTIFIER_BYTES,
        true,
        kind,
    )?;
    if kind == MODULE_VISUAL_ENTITY_REMOVED_KIND {
        let [id] = fields(&event.payload, ["entity_id"], true, kind, 1, work)?;
        let id = string(id, "entity_id", kind, 2, work)?.trim();
        if id.is_empty() {
            return Err(invalid(
                "entity_id",
                VisualParseDetail::Required("entity_id"),
            ));
        }
        return Ok(Some(ModuleVisualMutationRef::Remove(id)));
    }
    let [entity] = fields(&event.payload, ["entity"], true, kind, 1, work)?;
    let [id, owner, entity_kind, label, anchor_value] = fields(
        required(entity, "entity", kind)?,
        ["entity_id", "module_id", "kind", "label", "anchor"],
        true,
        kind,
        2,
        work,
    )?;
    let id = string(id, "entity_id", kind, 3, work)?;
    let owner = string(owner, "module_id", kind, 3, work)?;
    let entity_kind = string(entity_kind, "kind", kind, 3, work)?;
    let label = match label {
        None | Some(Value::Null) => None,
        value => Some(string(value, "label", kind, 3, work)?),
    };
    // Match the old decode-before-validation ordering, including anchor errors.
    let anchor = anchor(required(anchor_value, "anchor", kind)?, kind, work)?;
    let id = bounded(id, "entity_id", MAX_IDENTIFIER_BYTES, true, kind)?;
    let owner = bounded(owner, "module_id", MAX_IDENTIFIER_BYTES, true, kind)?;
    let entity_kind = bounded(entity_kind, "kind", MAX_IDENTIFIER_BYTES, false, kind)?;
    let label = label
        .map(|value| bounded(value, "label", MAX_EXPECTED_VALUE_BYTES, false, kind))
        .transpose()?
        .filter(|v| !v.is_empty());
    if owner != module {
        return Err(invalid(
            kind,
            VisualParseDetail::ModuleMismatch(owner, module),
        ));
    }
    Ok(Some(ModuleVisualMutationRef::Upsert(
        ModuleVisualEntityRef {
            entity_id: id,
            module_id: owner,
            kind: if entity_kind.is_empty() {
                "artifact"
            } else {
                entity_kind
            },
            label,
            anchor,
        },
    )))
}
