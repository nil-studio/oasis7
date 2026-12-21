use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::encode_canonical_cbor;

/// The largest command payload the ABI admits before a module is invoked.
pub const MAX_MODULE_COMMAND_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ModuleSchemaDeclarations {
    #[serde(default)]
    pub commands: Vec<ModuleCommandDeclaration>,
}

impl ModuleSchemaDeclarations {
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// Agent-facing projection of a command declared by an active module.
///
/// This is a declaration DTO rather than a capability grant: consumers may
/// use it for schema discovery, but it does not authorize invocation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ModuleCommandCatalogEntry {
    pub module_id: String,
    pub module_version: String,
    pub namespace: String,
    pub name: String,
    pub schema_version: u32,
    pub schema_hash: String,
    pub max_payload_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleCommandDeclaration {
    pub namespace: String,
    pub name: String,
    pub schema_version: u32,
    pub schema_hash: String,
    pub max_payload_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleCommandEnvelope {
    pub namespace: String,
    pub name: String,
    pub schema_version: u32,
    pub schema_hash: String,
    pub payload: Vec<u8>,
}

impl ModuleCommandEnvelope {
    /// Encode the envelope using RFC 8949 deterministic CBOR map ordering.
    pub fn encode_canonical(&self) -> Result<Vec<u8>, ModuleCommandValidationError> {
        encode_canonical_cbor(self)
    }

    /// Decode only canonical CBOR: decoding and re-encoding must be byte exact.
    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, ModuleCommandValidationError> {
        let envelope: Self = ciborium::de::from_reader(bytes)
            .map_err(|error| ModuleCommandValidationError::CanonicalDecoding(error.to_string()))?;
        let canonical = envelope.encode_canonical()?;
        if canonical != bytes {
            return Err(ModuleCommandValidationError::NonCanonicalEncoding);
        }
        Ok(envelope)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleCommandValidationError {
    InvalidNamespace(String),
    ReservedNamespace(String),
    InvalidName(String),
    InvalidSchemaVersion,
    InvalidSchemaHash(String),
    InvalidPayloadBound(u64),
    InvalidPayloadSize(usize),
    DuplicateDeclaration {
        namespace: String,
        name: String,
        schema_version: u32,
    },
    UnknownDeclaration {
        namespace: String,
        name: String,
        schema_version: u32,
    },
    SchemaHashMismatch,
    PayloadExceedsDeclaration {
        actual: usize,
        max: u64,
    },
    CanonicalEncoding(String),
    CanonicalDecoding(String),
    NonCanonicalEncoding,
}

impl fmt::Display for ModuleCommandValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNamespace(value) => {
                write!(formatter, "invalid command namespace: {value}")
            }
            Self::ReservedNamespace(value) => {
                write!(formatter, "reserved command namespace: {value}")
            }
            Self::InvalidName(value) => write!(formatter, "invalid command name: {value}"),
            Self::InvalidSchemaVersion => {
                formatter.write_str("schema version must be greater than zero")
            }
            Self::InvalidSchemaHash(value) => write!(
                formatter,
                "schema hash must be lowercase SHA-256 hex: {value}"
            ),
            Self::InvalidPayloadBound(value) => write!(
                formatter,
                "payload bound is outside 1..={MAX_MODULE_COMMAND_PAYLOAD_BYTES}: {value}"
            ),
            Self::InvalidPayloadSize(value) => write!(
                formatter,
                "payload size is outside 1..={MAX_MODULE_COMMAND_PAYLOAD_BYTES}: {value}"
            ),
            Self::DuplicateDeclaration {
                namespace,
                name,
                schema_version,
            } => write!(
                formatter,
                "duplicate declaration {namespace}:{name}@{schema_version}"
            ),
            Self::UnknownDeclaration {
                namespace,
                name,
                schema_version,
            } => write!(
                formatter,
                "unknown declaration {namespace}:{name}@{schema_version}"
            ),
            Self::SchemaHashMismatch => {
                formatter.write_str("schema hash does not match declaration")
            }
            Self::PayloadExceedsDeclaration { actual, max } => write!(
                formatter,
                "payload size {actual} exceeds declaration bound {max}"
            ),
            Self::CanonicalEncoding(error) => {
                write!(formatter, "canonical CBOR encoding failed: {error}")
            }
            Self::CanonicalDecoding(error) => {
                write!(formatter, "canonical CBOR decoding failed: {error}")
            }
            Self::NonCanonicalEncoding => formatter.write_str("CBOR encoding is not canonical"),
        }
    }
}

impl std::error::Error for ModuleCommandValidationError {}

pub fn validate_module_command_declarations(
    declarations: &ModuleSchemaDeclarations,
) -> Result<(), ModuleCommandValidationError> {
    let mut seen = BTreeSet::new();
    for declaration in &declarations.commands {
        validate_namespace(&declaration.namespace)?;
        validate_name(&declaration.name)?;
        if declaration.schema_version == 0 {
            return Err(ModuleCommandValidationError::InvalidSchemaVersion);
        }
        validate_schema_hash(&declaration.schema_hash)?;
        if declaration.max_payload_bytes == 0
            || declaration.max_payload_bytes > MAX_MODULE_COMMAND_PAYLOAD_BYTES as u64
        {
            return Err(ModuleCommandValidationError::InvalidPayloadBound(
                declaration.max_payload_bytes,
            ));
        }
        let key = (
            declaration.namespace.as_str(),
            declaration.name.as_str(),
            declaration.schema_version,
        );
        if !seen.insert(key) {
            return Err(ModuleCommandValidationError::DuplicateDeclaration {
                namespace: declaration.namespace.clone(),
                name: declaration.name.clone(),
                schema_version: declaration.schema_version,
            });
        }
    }
    Ok(())
}

pub fn validate_module_command_envelope(
    envelope: &ModuleCommandEnvelope,
    declarations: &ModuleSchemaDeclarations,
) -> Result<(), ModuleCommandValidationError> {
    validate_module_command_declarations(declarations)?;
    validate_namespace(&envelope.namespace)?;
    validate_name(&envelope.name)?;
    if envelope.schema_version == 0 {
        return Err(ModuleCommandValidationError::InvalidSchemaVersion);
    }
    validate_schema_hash(&envelope.schema_hash)?;
    if envelope.payload.is_empty() {
        return Err(ModuleCommandValidationError::InvalidPayloadSize(0));
    }
    if envelope.payload.len() > MAX_MODULE_COMMAND_PAYLOAD_BYTES {
        return Err(ModuleCommandValidationError::InvalidPayloadSize(
            envelope.payload.len(),
        ));
    }

    let declaration = declarations.commands.iter().find(|declaration| {
        declaration.namespace == envelope.namespace
            && declaration.name == envelope.name
            && declaration.schema_version == envelope.schema_version
    });
    let declaration =
        declaration.ok_or_else(|| ModuleCommandValidationError::UnknownDeclaration {
            namespace: envelope.namespace.clone(),
            name: envelope.name.clone(),
            schema_version: envelope.schema_version,
        })?;
    if declaration.schema_hash != envelope.schema_hash {
        return Err(ModuleCommandValidationError::SchemaHashMismatch);
    }
    if envelope.payload.len() > declaration.max_payload_bytes as usize {
        return Err(ModuleCommandValidationError::PayloadExceedsDeclaration {
            actual: envelope.payload.len(),
            max: declaration.max_payload_bytes,
        });
    }
    Ok(())
}

fn validate_namespace(namespace: &str) -> Result<(), ModuleCommandValidationError> {
    if namespace == "core"
        || namespace.starts_with("core.")
        || namespace == "kernel"
        || namespace.starts_with("kernel.")
    {
        return Err(ModuleCommandValidationError::ReservedNamespace(
            namespace.to_string(),
        ));
    }
    if namespace.is_empty()
        || namespace
            .split('.')
            .any(|segment| !is_local_identifier(segment))
    {
        return Err(ModuleCommandValidationError::InvalidNamespace(
            namespace.to_string(),
        ));
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), ModuleCommandValidationError> {
    if !is_local_identifier(name) {
        return Err(ModuleCommandValidationError::InvalidName(name.to_string()));
    }
    Ok(())
}

fn is_local_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(character) if character.is_ascii_lowercase())
        && chars.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
        })
}

fn validate_schema_hash(hash: &str) -> Result<(), ModuleCommandValidationError> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|character| character.is_ascii_digit() || (b'a'..=b'f').contains(&character))
    {
        return Err(ModuleCommandValidationError::InvalidSchemaHash(
            hash.to_string(),
        ));
    }
    Ok(())
}
