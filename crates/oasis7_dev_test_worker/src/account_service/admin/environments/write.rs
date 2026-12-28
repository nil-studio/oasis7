//! Form and private command contracts. Neither one grants authority on its own.
use super::{
    AdminHttpContext, AdminJwk, AdminTrust, BTreeMap, Catalog, Deserialize, NOT_FOUND, Page,
    ReadScope, Role, Selection, Serialize, UNAVAILABLE, bounded,
};
use crate::account_service::{
    admin::{VerifiedAdmin, issue_csrf_token, verify_csrf_token},
    admin_http::parse_body,
    config::{AdminRole, key},
    dynamic::{AuditAction, MAX_CREDENTIAL_MATERIAL_BYTES},
};

pub(in crate::account_service) mod target;

const INVALID: &str = "invalid_arguments";
const DENIED: &str = "admin_forbidden";
const FORM: &str = "application/x-www-form-urlencoded";
type Result<T> = std::result::Result<T, &'static str>;
type Fields = BTreeMap<String, String>;

// Deliberately no Debug on types containing credentials or CSRF material.
pub(in crate::account_service) struct Form {
    pub action: AuditAction,
    pub environment: String,
    pub operation_id: String,
    pub expected_generation: u64,
    pub csrf_token: String,
}

/// Submitted by the browser. Always take the path and request metadata from HTTP.
pub(in crate::account_service) struct Post<'a> {
    pub context: &'a AdminHttpContext<'a>,
    pub path_and_query: &'a str,
    pub content_type: &'a str,
    pub body: &'a str,
}

/// Authenticate these fields together with the scope in the private adapter.
/// No browser token, caller-selected secret binding or proxy header goes to the site.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::account_service) struct Change {
    action: AuditAction,
    operation_id: String,
    expected_generation: u64,
    environment: String,
    arguments: Fields,
}

impl Change {
    pub(in crate::account_service) fn operation_id(&self) -> &str {
        &self.operation_id
    }

    #[cfg(test)]
    pub(in crate::account_service) fn action(&self) -> AuditAction {
        self.action
    }

    pub(super) fn matches_receipt(
        &self,
        receipt: &crate::account_service::dynamic::AuditReceipt,
    ) -> bool {
        let field = match self.action {
            AuditAction::UpsertGrant | AuditAction::SetGrantEnabled => "grant_ref",
            _ => "account_ref",
        };
        self.operation_id == receipt.operation_id
            && self.action == receipt.action
            && self.expected_generation == receipt.from_generation
            && self.arguments.get(field) == Some(&receipt.target_ref)
    }

    fn validate(&self, environment: &str) -> Result<()> {
        if self.environment != environment
            || self.expected_generation == 0
            || !valid_operation(&self.operation_id)
        {
            return Err(INVALID);
        }
        let keys = action_fields(self.action)?;
        if self.arguments.len() != keys.len() {
            return Err(INVALID);
        }
        for &name in keys {
            let value = self.arguments.get(name).ok_or(INVALID)?;
            let valid = match name {
                "sealed_material" => {
                    !value.is_empty() && value.len() <= MAX_CREDENTIAL_MATERIAL_BYTES
                }
                "disabled" | "enabled" => matches!(value.as_str(), "true" | "false"),
                "expires_at_unix" => positive(value).is_ok(),
                _ => bounded(value, 128),
            };
            if !valid {
                return Err(INVALID);
            }
        }
        Ok(())
    }
}

pub(super) fn positive(raw: &str) -> Result<u64> {
    let number = raw.parse::<u64>().map_err(|_| INVALID)?;
    if number == 0 || number.to_string() != raw {
        return Err(INVALID);
    }
    Ok(number)
}

pub(in crate::account_service) fn valid_operation(value: &str) -> bool {
    value.strip_prefix("gw-").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && id.bytes().any(|b| b != b'0')
    })
}

/// Closed sets on both sides of RPC. New credentials are sealed only on the target.
/// Existing site bootstrap and migration remain distinct operator actions.
pub(super) fn action_fields(action: AuditAction) -> Result<&'static [&'static str]> {
    use AuditAction::*;
    match action {
        CreateAccount => Ok(&[
            "account_ref",
            "account_id",
            "alias",
            "provider",
            "sealed_material",
        ]),
        RotateCredential => Ok(&["account_ref", "sealed_material"]),
        UpdateAlias => Ok(&["account_ref", "alias"]),
        SetAccountDisabled => Ok(&["account_ref", "disabled"]),
        UpsertGrant => Ok(&[
            "grant_ref",
            "caller_id",
            "account_ref",
            "expires_at_unix",
            "enabled",
        ]),
        SetGrantEnabled => Ok(&["grant_ref", "enabled"]),
        MigrateFromStatic => Err(DENIED),
    }
}

// Keep the existing bounded actor field. Separate legacy email:/sub: identifiers
// and keep ownership stable across disable/restore on the same site and service.
pub(super) fn actor(
    issuer: &str,
    subject: &str,
    environment: &str,
    service: &str,
) -> Result<String> {
    let identity = serde_json::to_vec(&(
        "account-gateway-actor-v1",
        issuer,
        subject,
        environment,
        service,
    ))
    .map_err(|_| UNAVAILABLE)?;
    Ok(format!("gateway:{}", blake3::hash(&identity).to_hex()))
}

impl Selection<'_> {
    fn csrf_context(
        &self,
        action: AuditAction,
        generation: u64,
        operation: &str,
        now: u64,
    ) -> Result<(String, VerifiedAdmin)> {
        if self.role != Role::Maintainer {
            return Err(DENIED);
        }
        if self.access_expires <= now || !self.env.available(now) {
            return Err(UNAVAILABLE);
        }
        action_fields(action)?;
        if generation == 0 || !valid_operation(operation) {
            return Err(INVALID);
        }
        let context = serde_json::to_string(&(
            "account-gateway-form-v1",
            &self.registry.origin,
            &self.registry.audience,
            self.registry.revision,
            self.env.lifecycle_version,
            &self.env.binding,
            &self.env.service_key_sha256,
            action,
            generation,
            operation,
        ))
        .map_err(|_| UNAVAILABLE)?;
        let principal_id = actor(
            &self.registry.issuer,
            &self.subject,
            &self.env.id,
            &self.env.service_id,
        )?;
        Ok((
            context,
            VerifiedAdmin {
                principal_id,
                role: AdminRole::Admin,
            },
        ))
    }

    /// Use a distinct server nonce for each form, the signed snapshot's generation,
    /// and a dedicated gateway CSRF secret independent of site credentials.
    pub(in crate::account_service) fn issue_form(
        &self,
        csrf_key: &str,
        action: AuditAction,
        generation: u64,
        nonce: [u8; 16],
        now: u64,
    ) -> Result<Form> {
        let operation_id = format!("gw-{:032x}", u128::from_be_bytes(nonce));
        let (context, admin) = self.csrf_context(action, generation, &operation_id, now)?;
        validate_key(csrf_key)?;
        Ok(Form {
            action,
            environment: self.env.id.clone(),
            operation_id,
            expected_generation: generation,
            csrf_token: issue_csrf_token(csrf_key, &context, &admin, now)?,
        })
    }
}

pub(super) fn validate_key(secret: &str) -> Result<()> {
    if key(secret) && secret.bytes().any(|b| b != b'0') {
        Ok(())
    } else {
        Err(UNAVAILABLE)
    }
}

/// Re-select at submit time. A GET selection alone cannot authorize a write.
pub(in crate::account_service) fn authorize<'a>(
    catalog: &'a Catalog,
    trust: &AdminTrust,
    post: Post<'_>,
    csrf_key: &str,
    now: u64,
    verify: impl FnOnce(&AdminJwk, &[u8], &[u8]) -> bool,
) -> Result<(Selection<'a>, Change)> {
    let ctx = post.context;
    if !ctx.is_write
        || ctx.origin_header != Some(catalog.0.origin.as_str())
        || ctx.sec_fetch_site != Some("same-origin")
    {
        return Err("origin_denied");
    }
    // Origin and Fetch Metadata above are strictly required for this mutation.
    // Reuse the exact signed-identity and canonical-path selection from GET.
    let lookup = AdminHttpContext {
        is_write: false,
        ..*ctx
    };
    let Page::Detail(selection) = catalog.get(trust, &lookup, post.path_and_query, now, verify)?
    else {
        return Err(NOT_FOUND);
    };
    if selection.role != Role::Maintainer {
        return Err(DENIED);
    }
    if post.content_type != FORM
        || post.body.len() > 16384
        || post.body.chars().any(char::is_control)
    {
        return Err(INVALID);
    }
    let mut fields = parse_body(FORM, post.body)?;
    let csrf = fields.remove("csrf_token").ok_or("csrf_denied")?;
    let environment = fields.remove("environment").ok_or(INVALID)?;
    if environment != selection.env.id {
        return Err("environment_mismatch");
    }
    if environment == "production"
        && fields.remove("confirm_environment").as_deref() != Some("production")
    {
        return Err("confirmation_required");
    }
    let operation_id = fields.remove("operation_id").ok_or(INVALID)?;
    let expected_generation = positive(&fields.remove("expected_generation").ok_or(INVALID)?)?;
    let action = serde_json::from_value(serde_json::Value::String(
        fields.remove("action").ok_or(INVALID)?,
    ))
    .map_err(|_| INVALID)?;
    let (context, admin) =
        selection.csrf_context(action, expected_generation, &operation_id, now)?;
    validate_key(csrf_key)?;
    verify_csrf_token(csrf_key, &context, &admin, now, &csrf)?;
    let change = Change {
        action,
        operation_id,
        expected_generation,
        environment,
        arguments: fields,
    };
    change.validate(&selection.env.id)?;
    Ok((selection, change))
}
