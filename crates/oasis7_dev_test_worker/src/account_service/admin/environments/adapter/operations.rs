//! The transport authenticates the whole command. Never echo the command,
//! credentials, digests, or internal errors into the signed result.
use super::{Ledger, Outcome, Read, Site, UNAVAILABLE};
use crate::account_service::{
    admin::environments::write::{Change, target::owned_receipt, valid_operation},
    admin_http::credentials::Credentials,
    dynamic::{AdminMutationOutcome, AuditReceipt, NonSecretGrantEntry, NonSecretManifestExport},
    platform::now,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Call {
    pub request: Read,
    pub operation: Operation,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(in super::super) enum Operation {
    Change { change: Change },
    Receipt { operation_id: String },
    Export {},
    Inspect { maintenance: bool },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Answer {
    pub request: Read,
    pub result: ResultBody,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub(in super::super) enum ResultBody {
    Inspected {
        directory: super::DirectorySnapshot,
        grants: Option<Vec<NonSecretGrantEntry>>,
        export: bool,
    },
    Committed {
        receipt: AuditReceipt,
    },
    AlreadyCommitted {
        receipt: AuditReceipt,
    },
    Rejected {
        operation_id: String,
        code: String,
    },
    Lookup {
        operation_id: String,
        receipt: Option<AuditReceipt>,
    },
    Exported {
        manifest: Box<NonSecretManifestExport>,
    },
}

impl Operation {
    pub(super) async fn run(self, site: &Site<'_>, ledger: &mut Ledger) -> Outcome<String> {
        let scope = &site.request.scope;
        let result = match self {
            Self::Change { change } => {
                if !site.reader.maintainers.contains(&scope.subject)
                    || !valid_operation(change.operation_id())
                {
                    return Err(UNAVAILABLE);
                }
                apply(site, ledger, change).await?
            }
            Self::Receipt { operation_id } => {
                let receipt = owned_receipt(&ledger.state, scope, &operation_id)?;
                ResultBody::Lookup {
                    operation_id,
                    receipt,
                }
            }
            Self::Inspect { maintenance } => ResultBody::Inspected {
                directory: ledger.state.directory_snapshot(&site.config),
                grants: (maintenance
                    && ledger.state.is_dynamic()
                    && site.reader.maintainers.contains(&scope.subject))
                .then(|| ledger.state.non_secret_grants(&site.config)),
                export: site.reader.exporters.contains(&scope.subject),
            },
            Self::Export {} => {
                if !site.reader.exporters.contains(&scope.subject) {
                    return Err(UNAVAILABLE);
                }
                let mut manifest = ledger
                    .state
                    .export_non_secret_manifest(&site.config, Some(&scope.environment))?;
                // Export authority covers the directory and grants, not other
                // operators' receipts. Use the scoped lookup for a single operation.
                manifest.audit.clear();
                manifest.migration_receipt = None;
                ResultBody::Exported {
                    manifest: Box::new(manifest),
                }
            }
        };
        serde_json::to_string(&Answer {
            request: site.request.clone(),
            result,
        })
        .map_err(|_| UNAVAILABLE)
    }
}

// Only a definitive refusal before CAS gets a signed rejection. A transport,
// storage or signing failure requires looking up the original operation ID.
fn rejected(operation_id: String, code: &'static str) -> Outcome<ResultBody> {
    if known_rejection(code) {
        Ok(ResultBody::Rejected {
            operation_id,
            code: code.into(),
        })
    } else {
        Err(UNAVAILABLE)
    }
}

pub(in super::super) fn known_rejection(code: &str) -> bool {
    matches!(
        code,
        "invalid_arguments"
            | "invalid_expiry"
            | "version_conflict"
            | "operation_conflict"
            | "credential_unavailable"
            | "unknown_account"
            | "duplicate_account"
            | "unchanged"
            | "account_capacity_exhausted"
            | "grant_capacity_exhausted"
            | "state_capacity_exhausted"
            | "migration_required"
            | "unknown_caller"
            | "caller_unavailable"
            | "grant_scope_immutable"
            | "unknown_grant"
            | "grant_unavailable"
            | "grant_expansion_denied"
            | "account_grant_retired"
    )
}

async fn apply(site: &Site<'_>, ledger: &mut Ledger, change: Change) -> Outcome<ResultBody> {
    let operation_id = change.operation_id().to_owned();
    let target = site.reader.target(&site.config);
    let mut prepared = match target.prepare(&ledger.state, &site.request.scope, change, now()) {
        Ok(value) => value,
        Err(code) => return rejected(operation_id, code),
    };
    let pending = prepared.take_seal();
    let credentials = match Credentials::stage(
        site.raw,
        site.env,
        &site.config,
        &ledger.state,
        prepared.request(),
        pending,
    )
    .await
    {
        Ok(value) => value,
        Err(code) => return rejected(operation_id, code),
    };

    // The site actor lock excludes concurrent ledger operations. From rechecking
    // the fence and CAS baseline until storage commits, there are no await points.
    site.recheck(ledger)?;
    let ready = |source: &crate::account_service::dynamic::CredentialSource,
                 version: u64,
                 _: &str| { credentials.ready(site.env, source, version) };
    let result = if let Some(m) = &mut ledger.managed {
        let actor = prepared.verify(&target, &ledger.state, now())?;
        m.book.administer(
            &m.site,
            &site.policy,
            &actor,
            prepared.request(),
            now(),
            ready,
        )
    } else {
        prepared.apply(&target, &mut ledger.state, now(), ready)
    };
    match result {
        Ok(AdminMutationOutcome::AlreadyCommitted(receipt)) => {
            Ok(ResultBody::AlreadyCommitted { receipt })
        }
        Ok(AdminMutationOutcome::Committed(receipt)) => {
            if let Some(m) = &mut ledger.managed {
                m.commit(site.raw, site.env, credentials.into_record())?;
                return Ok(ResultBody::Committed { receipt });
            }
            let next = ledger.state.encode()?;
            credentials
                .commit(site.raw, &ledger.baseline, &next)
                .map_err(|_| UNAVAILABLE)?;
            ledger.baseline = next;
            Ok(ResultBody::Committed { receipt })
        }
        Err(code) => rejected(operation_id, code),
    }
}
