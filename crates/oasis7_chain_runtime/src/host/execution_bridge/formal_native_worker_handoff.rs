//! One operation's borrowed input for a native worker. The caller still needs
//! independent permission to dispatch and a historical Stage S1 binding.
use super::*;
use oasis7_formal_protocol::native_environment::{
    MAX_NATIVE_CHUNK_BYTES, MAX_NATIVE_DESCRIPTOR_BYTES, NativeEnvironmentRole,
    NativeExecutionEnvironmentV1,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_executor::bounded_worker::WorkerExecutableV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::{
    fs::File,
    io::Write,
    os::fd::{AsRawFd, FromRawFd},
};

type Result<T> = std::result::Result<T, ControlPageError>;
use ControlPageError::Invalid;

struct NativeInput<'a> {
    image: File,
    descriptor: &'a [u8],
    _storage: MemoryReservation,
}

impl NativeInput<'_> {
    fn executable(&self) -> WorkerExecutableV1<'_> {
        WorkerExecutableV1::NativeBoundSealedFd {
            file: &self.image,
            descriptor: self.descriptor,
        }
    }
}

/// The trusted consumer gets a temporary executable borrow, never the
/// owning lease. Cloning a file or copying descriptor bytes would not
/// grant permission to dispatch. This does not select a frame or a plan.
// dark: #9410
pub(crate) fn with_native_input<T, C: FnMut() -> bool, E: From<ControlPageError>>(
    snapshot: &VerifiedFrozenSnapshot<'_>,
    frozen: &ExecutableFormalFrozenV1,
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    image_limit: u64,
    ctx: &mut ControlPageContext<'_, C>,
    consume: impl for<'op, 'io> FnOnce(
        WorkerExecutableV1<'op>,
        &'op mut ControlPageContext<'io, C>,
    ) -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    // The inner contribution checks cancellation after sealing and before
    // dispatch. The outer one rechecks after consumption, while both the
    // reservation and image are still held. Neither failure returns a value.
    ctx.contribute(|ctx| {
        let input = prepare(snapshot, frozen, authority, parent, image_limit, ctx)?;
        let value = consume(input.executable(), ctx)?;
        Ok((value, input))
    })
    .map(|(value, _input)| value)
}

/// Scoped native worker borrow for operations whose `consume` callback crosses
/// an irreversible durable commit boundary (such as Stage S1 `BatchCut::transfer`,
/// which enforces `"Last cancellation point. Never poll cancellation after confirmation"`).
///
/// `prepare` runs inside `ctx.contribute` (polling cancellation after `memfd`
/// sealing and before dispatch), while `consume` owns its last cancellation
/// point and `NativeInput` (`memfd` + `MemoryReservation`) drops without a
/// post-commit `ctx.check()` poll once `consume` returns.
// dark: #9410
pub(crate) fn with_native_input_for_commit<T, C: FnMut() -> bool, E: From<ControlPageError>>(
    snapshot: &VerifiedFrozenSnapshot<'_>,
    frozen: &ExecutableFormalFrozenV1,
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    image_limit: u64,
    ctx: &mut ControlPageContext<'_, C>,
    consume: impl for<'op, 'io> FnOnce(
        WorkerExecutableV1<'op>,
        &'op mut ControlPageContext<'io, C>,
    ) -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    let input = prepare(snapshot, frozen, authority, parent, image_limit, ctx)?;
    let result = consume(input.executable(), ctx);
    drop(input);
    result
}

fn prepare<'a, C: FnMut() -> bool>(
    snapshot: &'a VerifiedFrozenSnapshot<'_>,
    frozen: &'a ExecutableFormalFrozenV1,
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    image_limit: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<NativeInput<'a>> {
    ctx.contribute(|ctx| {
        // The token constructor has already verified the certificate,
        // reservation, execution manifest and original closure. Never accept
        // even an equal clone in their place for this second use.
        snapshot
            .check_binding(frozen, authority, parent)
            .map_err(|_| Invalid("native Frozen borrow"))?;
        if frozen.input().body.schema_version != 3 {
            return Err(Invalid("native Frozen version"));
        }
        let role = ArtifactRole::NativeExecutionEnvironment;
        let material = frozen.material();
        ctx.charge_work(256, 16 << 10)?;
        let id = material.roots.get(&role).ok_or(Invalid("native root"))?;
        if parent.record().artifact_roots.get(&role) != Some(id)
            || material.roots.get(&ArtifactRole::ExecutionManifest)
                != Some(&frozen.input().body.runtime_manifest_digest)
        {
            return Err(Invalid("native Frozen parent or manifest"));
        }
        let manifest = object(material, &frozen.input().body.runtime_manifest_digest, ctx)?;
        let original = object(material, id, ctx)?;
        if !original.references.is_empty() || !manifest.references.contains(id) {
            return Err(Invalid("native reference graph"));
        }
        // Both objects are bounded before decoding. The complete typed
        // manifest was verified by the token. Only project the fields needed
        // here, avoiding another expansion of the continuation and actions.
        #[derive(Deserialize)]
        struct Binding {
            schema_version: u32,
            native_environment_ref: String,
            executable_digest: String,
            artifact_roots: BTreeMap<ArtifactRole, String>,
        }
        let size = original.bytes.len() + manifest.bytes.len();
        ctx.charge_work(64 * size as u64, 128 * size as u64)?;
        let _codec = ctx
            .memory_budget()
            .reserve((1 << 20) + 64 * size, MemoryClass::Ordinary)?;
        let binding: Binding = serde_cbor::from_slice(&manifest.bytes)
            .map_err(|_| Invalid("native manifest binding"))?;
        if binding.schema_version != 2
            || &binding.native_environment_ref != id
            || binding.artifact_roots.get(&role) != Some(id)
        {
            return Err(Invalid("native manifest root"));
        }
        let expected = NativeExecutionEnvironmentV1::decode(&original.bytes)
            .map_err(|_| Invalid("native descriptor"))?;
        let executable = expected
            .components
            .first()
            .filter(|first| {
                first.role == NativeEnvironmentRole::Executable
                    && first.content_digest == binding.executable_digest
            })
            .ok_or(Invalid("native executable identity"))?;
        let length = executable.byte_len;
        if length > image_limit {
            return Err(Invalid("native executable limit"));
        }
        // SAFETY: sysconf takes a constant selector and no pointers.
        let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
            .ok()
            .filter(|n| n.is_power_of_two())
            .ok_or(Invalid("native page size"))?;
        let storage = usize::try_from(length)
            .ok()
            .and_then(|n| n.checked_next_multiple_of(page))
            .ok_or(Invalid("native executable size"))?;
        let fee = ctx
            .memory_budget()
            .reserve(storage, MemoryClass::Ordinary)?;
        let image = capture_image(&expected, ctx)?;
        Ok(NativeInput {
            image,
            descriptor: &original.bytes,
            _storage: fee,
        })
    })
}

fn object<'a, C: FnMut() -> bool>(
    material: &'a ClosedRecord,
    id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<&'a ArtifactObject> {
    for object in &material.objects {
        ctx.charge_work(1, 64)?;
        if object.content_hash != id {
            continue;
        }
        if object.bytes.len() > MAX_NATIVE_DESCRIPTOR_BYTES {
            return Err(Invalid("native input object limit"));
        }
        ctx.charge_work(
            1 + object.bytes.len().div_ceil(64) as u64,
            object.bytes.len() as u64,
        )?;
        if blake3::hash(&object.bytes).to_hex().as_str() != id {
            return Err(Invalid("native input digest"));
        }
        return Ok(object);
    }
    Err(Invalid("native input absent"))
}

fn capture_image<C: FnMut() -> bool>(
    expected: &NativeExecutionEnvironmentV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<File> {
    // Ordinary capture emits the loaded executable first, then libraries
    // and build inputs. It validates file identities and the final inventory.
    // Prepay the capture including one unexpected chunk, both bounded maps
    // reads, pins, chunk buffers, component vectors and descriptor encoding.
    let mut remaining: u64 = expected.components.iter().map(|c| c.byte_len).sum();
    let source = remaining + MAX_NATIVE_CHUNK_BYTES as u64;
    ctx.charge_work(
        (16 << 20) + source.div_ceil(64) * 4,
        (32 << 20) + 4 * source,
    )?;
    let _scratch = ctx
        .memory_budget()
        .reserve(64 << 20, MemoryClass::Ordinary)?;
    // SAFETY: the name is terminated and success yields a new owned descriptor.
    let fd = unsafe {
        libc::memfd_create(
            c"oasis7-frozen".as_ptr(),
            libc::MFD_ALLOW_SEALING | libc::MFD_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(Invalid("native image allocation"));
    }
    // SAFETY: exclusive ownership of the successful memfd above.
    let mut image = unsafe { File::from_raw_fd(fd) };
    let executable = &expected.components[0];
    let mut chunks = executable.chunks.iter();
    let mut stopped = None;
    let current = crate::native_environment_capture::capture(|digest, bytes| {
        if let Err(error) = ctx.charge_work(1, 0) {
            stopped = Some(error);
            return Err("native capture interrupted".into());
        }
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or("native bytes exceed original")?;
        if let Some(chunk) = chunks.next() {
            if digest != chunk.digest || bytes.len() != chunk.byte_len as usize {
                return Err("native executable chunk differs".into());
            }
            image.write_all(bytes).map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    if let Some(error) = stopped {
        return Err(error);
    }
    if remaining != 0
        || current.as_ref().ok() != Some(expected)
        || image.metadata().map(|stat| stat.len()).ok() != Some(executable.byte_len)
    {
        return Err(Invalid("native capture mismatch"));
    }
    let seals = libc::F_SEAL_SEAL | libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW;
    // SAFETY: F_ADD_SEALS borrows this private live descriptor and takes an integer mask.
    if unsafe { libc::fcntl(image.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
        return Err(Invalid("native executable seals"));
    }
    Ok(image)
}
