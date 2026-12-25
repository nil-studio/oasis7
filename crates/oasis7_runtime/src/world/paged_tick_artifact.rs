//! Source and binary deployments share the market fee, book reset and ownership path.
use super::*;
use crate::{ModuleSourcePackage, World};
use oasis7_agent_api::module_source::{
    ModuleSourceCompileError as CompileError, ModuleSourceCompiler,
};
use oasis7_proto::memory_budget::MemoryReservation;
use std::{cell::RefCell, io};

// Host streaming ABI: diagnostics share the output ceiling and have a
// separate prepaid 64 KiB maximum, including unused String capacity.
const MAX_DIAGNOSTIC: usize = 64 * 1024;
struct Output {
    bytes: Vec<u8>,
    fee: Option<MemoryReservation>,
}
struct Meter<'a, 'b, C: FnMut() -> bool> {
    ctx: &'a mut ControlPageContext<'b, C>,
    failure: Option<PagedActionError>,
}
impl<C: FnMut() -> bool> Meter<'_, '_, C> {
    fn charge(&mut self, visits: u64, bytes: u64) -> bool {
        if self.failure.is_some() {
            return false;
        }
        if let Err(e) = self.ctx.charge_work(visits.max(1), bytes) {
            self.failure = Some(e.into());
            return false;
        }
        true
    }
}
struct Sink<'a, 'b, 'c, C: FnMut() -> bool> {
    meter: &'a RefCell<Meter<'b, 'c, C>>,
    maximum: usize,
    output: Output,
}
impl<C: FnMut() -> bool> Sink<'_, '_, '_, C> {
    fn append(&mut self, bytes: &[u8]) -> Result<()> {
        let mut meter = self.meter.borrow_mut();
        if !meter.charge(1, bytes.len() as u64) {
            return Err(invalid());
        }
        let out = &mut self.output;
        let next = out
            .bytes
            .len()
            .checked_add(bytes.len())
            .filter(|n| *n <= self.maximum)
            .ok_or_else(invalid)?;
        if next > out.bytes.capacity() {
            let capacity = next
                .max(out.bytes.capacity().saturating_mul(2))
                .min(self.maximum);
            if !meter.charge(2, capacity as u64) {
                return Err(invalid());
            }
            // The old and new buffers must both be funded through the copy.
            let fee = meter
                .ctx
                .memory_budget()
                .reserve(capacity, MemoryClass::Ordinary)?;
            let mut grown = Vec::with_capacity(capacity);
            if grown.capacity() != capacity {
                return Err(invalid());
            }
            grown.extend_from_slice(&out.bytes);
            out.bytes = grown;
            out.fee = Some(fee);
        }
        out.bytes.extend_from_slice(bytes);
        Ok(())
    }
}
impl<C: FnMut() -> bool> io::Write for Sink<'_, '_, '_, C> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Err(e) = self.append(bytes) {
            self.meter.borrow_mut().failure.get_or_insert(e);
            return Err(io::ErrorKind::Other.into());
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.meter.borrow_mut().charge(1, 0) {
            Ok(())
        } else {
            Err(io::ErrorKind::Other.into())
        }
    }
}

/// Progress and writes share the original transaction. Even if a host ignores
/// a failed write or progress callback, it cannot return a successful artifact.
fn compile<C: FnMut() -> bool>(
    compiler: &dyn ModuleSourceCompiler,
    module: &str,
    package: &ModuleSourcePackage,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<std::result::Result<Output, WorldError>> {
    let meter = RefCell::new(Meter { ctx, failure: None });
    let mut sink = Sink {
        meter: &meter,
        maximum,
        output: Output {
            bytes: Vec::new(),
            fee: None,
        },
    };
    let result = compiler.compile_to(module, package, maximum, &mut sink, &mut |visits, bytes| {
        if meter.borrow_mut().charge(visits, bytes) {
            Ok(())
        } else {
            Err(CompileError::Io(String::new()))
        }
    });
    if let Some(e) = meter.borrow_mut().failure.take() {
        return Err(e);
    }
    if !meter.borrow_mut().charge(1, 0) {
        return Err(meter.borrow_mut().failure.take().unwrap_or_else(invalid));
    }
    if let Err(
        CompileError::ModuleChangeInvalid { reason }
        | CompileError::Io(reason)
        | CompileError::Unavailable(reason),
    ) = &result
    {
        if reason.capacity() > maximum.min(MAX_DIAGNOSTIC) {
            return Err(invalid());
        }
        meter.borrow_mut().ctx.charge_work(2, reason.len() as u64)?;
    }
    match result {
        Ok(()) => Ok(Ok(sink.output)),
        Err(CompileError::ModuleChangeInvalid { reason }) => {
            Ok(Err(WorldError::ModuleChangeInvalid { reason }))
        }
        Err(CompileError::Io(message)) => Ok(Err(WorldError::Io(message))),
        // A legacy compiler can succeed in Hot. Never turn missing streaming
        // capability into a different, committed business outcome.
        Err(CompileError::Unavailable(_)) => Err(PagedActionError::Unsupported(
            "metered source compiler required",
        )),
    }
}

enum Payload<'a> {
    Binary(&'a [u8]),
    Compiled(Output),
}
impl Payload<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Binary(b) => b,
            Self::Compiled(out) => &out.bytes,
        }
    }
}
type Decision<'a> = (OwnedTickDomainEvent, Option<Payload<'a>>);
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn artifact_decision<'a>(
        &self,
        id: u64,
        action: &'a Action,
        stocks: &Stocks,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Decision<'a>> {
        let publisher = match action {
            Action::CompileModuleArtifactFromSource {
                publisher_agent_id, ..
            }
            | Action::DeployModuleArtifact {
                publisher_agent_id, ..
            } => publisher_agent_id,
            _ => return Err(invalid()),
        };
        ctx.charge_work(12, publisher.len() as u64)?;
        let Some(payer) = payer(&self.agents, stocks, publisher, ctx)? else {
            return Ok((
                rejection(
                    id,
                    RejectReasonParts::AgentNotFound {
                        agent_id: publisher,
                    },
                    maximum,
                    ctx,
                )?,
                None,
            ));
        };
        let (payload, requested) = match action {
            Action::DeployModuleArtifact { wasm_bytes, .. } => (
                Payload::Binary(wasm_bytes),
                World::module_deploy_fee_amount(wasm_bytes.len()),
            ),
            Action::CompileModuleArtifactFromSource {
                module_id,
                source_package,
                ..
            } => {
                ctx.charge_work(2, module_id.len() as u64)?;
                if module_id.trim().is_empty() {
                    return Ok((
                        denied(
                            id,
                            "compile module source rejected: module_id is empty",
                            maximum,
                            ctx,
                        )?,
                        None,
                    ));
                }
                if !self
                    .base
                    .release_security_policy
                    .allow_runtime_source_compile
                {
                    return Ok((
                        denied(
                            id,
                            "compile module source rejected: runtime source compile is disabled by production release policy; use external Docker builder and deploy binary + receipt",
                            maximum,
                            ctx,
                        )?,
                        None,
                    ));
                }
                let mut length = 0usize;
                ctx.charge_work(1, source_package.manifest_path.len() as u64)?;
                for (path, bytes) in &source_package.files {
                    ctx.charge_work(
                        2,
                        path.len().checked_add(bytes.len()).ok_or_else(invalid)? as u64,
                    )?;
                    length = length.checked_add(bytes.len()).ok_or_else(invalid)?;
                }
                // Reserve before transferring control to the compiler and hold
                // through construction of any rejection from the returned text.
                let _diagnostic = ctx
                    .memory_budget()
                    .reserve(maximum.min(MAX_DIAGNOSTIC), MemoryClass::Ordinary)?;
                let output = match compile(
                    self.base.source_compiler.metered(),
                    module_id,
                    source_package,
                    maximum,
                    ctx,
                )? {
                    Ok(out) => out,
                    Err(e) => {
                        return Ok((
                            deny(
                                id,
                                format_args!("compile module source rejected: {e:?}"),
                                maximum,
                                ctx,
                            )?,
                            None,
                        ));
                    }
                };
                let cost = World::module_compile_fee_amount(length, output.bytes.len());
                (Payload::Compiled(output), cost)
            }
            _ => return Err(invalid()),
        };
        let bytes = payload.bytes();
        if bytes.len() > maximum {
            return Err(invalid());
        }
        ctx.charge_work(8, bytes.len() as u64)?;
        let _hash = ctx.memory_budget().reserve(256, MemoryClass::Ordinary)?;
        let computed = crate::util::sha256_hex(bytes);
        if let Action::DeployModuleArtifact { wasm_hash, .. } = action {
            ctx.charge_work(2, wasm_hash.len() as u64)?;
            if computed != *wasm_hash {
                return Ok((
                    deny(
                        id,
                        format_args!(
                            "deploy module artifact rejected: artifact hash mismatch expected {wasm_hash} found {computed}"
                        ),
                        maximum,
                        ctx,
                    )?,
                    None,
                ));
            }
        }
        if self
            .organization
            .actor_has_unbuilt_pioneer_lease(publisher, &self.factories, ctx)?
        {
            return Ok((
                denied(
                    id,
                    "pioneer_lease_escrow_requires_starter_factory_built",
                    maximum,
                    ctx,
                )?,
                None,
            ));
        }
        let kind = ResourceKind::Electricity;
        let available = payer.amount(&self.agents, publisher, kind, ctx)?;
        if available < requested {
            return Ok((
                rejection(
                    id,
                    RejectReasonParts::InsufficientResource {
                        agent_id: publisher,
                        kind: &kind,
                        requested,
                        available,
                    },
                    maximum,
                    ctx,
                )?,
                None,
            ));
        }
        let body = ctx.construct_tick_domain_event_body(
            DomainEventParts::ModuleArtifactDeployed {
                publisher_agent_id: publisher,
                wasm_hash: &computed,
                bytes_len: bytes.len() as u64,
                fee_kind: &kind,
                fee_amount: requested,
            },
            maximum,
        )?;
        Ok((body, Some(payload)))
    }
    pub(in super::super::super) fn publish_artifact<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.ensure_tick_journal_stage()?;
        let stocks = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        let id = front.original.id;
        let (event, payload) = self
            .contribute(|ctx| self.artifact_decision(id, &selected.action, stocks, maximum, ctx))?;
        let result = match payload {
            Some(p) => self.append_market(id, event, Some(p.bytes()), maximum)?,
            None => self.publish_industry_denial(front, event, maximum)?,
        };
        Ok(Some((result, settled.into_origin())))
    }
}
