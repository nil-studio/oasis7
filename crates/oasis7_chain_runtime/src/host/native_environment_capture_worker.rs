//! Same-child native binding, reusing the ordinary original capture algorithm.
use super::*;
use oasis7_wasm_executor::bounded_worker::NativeEnvironmentVerifierV1;
use std::fs::{File, Metadata};
use std::sync::Arc;
#[derive(Clone, Copy)]
pub(super) enum CaptureModeV1 {
    Ordinary,
    BoundWorker,
}
pub(super) struct CapturedNativeEnvironmentV1 {
    pub(super) descriptor: NativeExecutionEnvironmentV1,
    executable: File,
    executable_before: Metadata,
    libraries: Vec<(String, File, Metadata)>,
    inventory: Vec<linux::Mapping>,
}
impl CapturedNativeEnvironmentV1 {
    fn validate_descriptor(
        &self,
        expected: &NativeExecutionEnvironmentV1,
    ) -> Result<(), &'static str> {
        if &self.descriptor != expected {
            return Err("native-bound environment mismatch");
        }
        Ok(())
    }
    fn validate_pins(&self, mode: CaptureModeV1) -> Result<(), String> {
        crate::executable_image::validate_loaded_file(&self.executable)?;
        let inventory = match mode {
            CaptureModeV1::Ordinary => linux::inventory()?,
            CaptureModeV1::BoundWorker => {
                linux::inventory_for_loaded_executable(&self.executable)?
            }
        };
        if !crate::executable_image::unchanged(
            &self.executable_before,
            &self.executable.metadata().map_err(|e| e.to_string())?,
        ) || self.inventory != inventory
        {
            return Err("Unavailable: loaded native environment changed during capture".into());
        }
        for (_, file, before) in &self.libraries {
            if !crate::executable_image::unchanged(
                before,
                &file.metadata().map_err(|e| e.to_string())?,
            ) {
                return Err("Unavailable: mapped dependency changed during capture".into());
            }
        }
        Ok(())
    }
}
/// The single original capture implementation serves both ordinary Frozen
/// capture and the bound child's pre/post checks; original component wire,
/// chunk/hash algorithm, build inputs and stability rules remain shared.
pub(super) fn capture_pinned_v1(
    mode: CaptureModeV1,
    mut sink: impl FnMut(&str, &[u8]) -> Result<(), String>,
) -> Result<CapturedNativeEnvironmentV1, String> {
    let mut total_bytes = 0u64;
    let mut bounded_sink = |digest: &str, bytes: &[u8]| {
        total_bytes = total_bytes
            .checked_add(bytes.len() as u64)
            .ok_or("native total length overflow")?;
        if total_bytes > 4 * 1024 * 1024 * 1024u64 {
            return Err("native environment total byte budget".to_string());
        }
        sink(digest, bytes)
    };
    let mut executable = crate::executable_image::open_loaded_image()?;
    let before = executable.metadata().map_err(|e| e.to_string())?;
    let inventory = match mode {
        CaptureModeV1::Ordinary => linux::inventory()?,
        CaptureModeV1::BoundWorker => linux::inventory_for_loaded_executable(&executable)?,
    };
    let mut libraries = linux::pin(&inventory, &before)?;
    let mut components = vec![component(
        NativeEnvironmentRole::Executable,
        "loaded-executable",
        &mut executable,
        &mut bounded_sink,
    )?];
    for (name, file, _) in &mut libraries {
        components.push(component(
            NativeEnvironmentRole::LoadedLibrary,
            name,
            file,
            &mut bounded_sink,
        )?);
    }
    for (name, bytes) in [
        (
            "build/metadata",
            include_bytes!(concat!(env!("OUT_DIR"), "/native-build-metadata.txt")).as_slice(),
        ),
        (
            "build/toolchain",
            include_bytes!(concat!(env!("OUT_DIR"), "/native-toolchain.txt")).as_slice(),
        ),
        (
            "build/Cargo.lock",
            include_bytes!(concat!(env!("OUT_DIR"), "/native-Cargo.lock")).as_slice(),
        ),
    ] {
        components.push(component(
            NativeEnvironmentRole::BuildMetadata,
            name,
            &mut &bytes[..],
            &mut bounded_sink,
        )?);
    }
    let descriptor = NativeExecutionEnvironmentV1 {
        schema_version: 1,
        target: env!("NATIVE_BUILD_TARGET").into(),
        os: env!("NATIVE_BUILD_CARGO_CFG_TARGET_OS").into(),
        arch: env!("NATIVE_BUILD_CARGO_CFG_TARGET_ARCH").into(),
        components,
    };
    descriptor.validate()?;
    let captured = CapturedNativeEnvironmentV1 {
        descriptor,
        executable,
        executable_before: before,
        libraries,
        inventory,
    };
    captured.validate_pins(mode)?;
    Ok(captured)
}
/// A verifier is for one invocation. Any error consumes the current step.
#[derive(Default)]
pub(crate) struct ActualNativeVerifierV1 {
    used: bool,
    active: Option<Arc<blake3::Hash>>,
}

pub(crate) struct NativeInvocationGuardV1 {
    binding: Arc<blake3::Hash>,
    pins: CapturedNativeEnvironmentV1,
}

fn capture_actual(
    expected: &NativeExecutionEnvironmentV1,
) -> Result<CapturedNativeEnvironmentV1, &'static str> {
    let mut remaining = expected
        .components
        .iter()
        .try_fold(0u64, |total, component| total.checked_add(component.byte_len))
        .ok_or("native-bound descriptor byte overflow")?;
    let pins = capture_pinned_v1(CaptureModeV1::BoundWorker, |_, bytes| {
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or("native invocation byte allowance")?;
        Ok(())
    })
    .map_err(|_| "native-bound actual capture")?;
    pins.validate_descriptor(expected)?;
    if remaining != 0 {
        return Err("native-bound byte count mismatch");
    }
    Ok(pins)
}

impl NativeEnvironmentVerifierV1 for ActualNativeVerifierV1 {
    type Guard = NativeInvocationGuardV1;

    fn before(&mut self, descriptor: &[u8]) -> Result<Self::Guard, &'static str> {
        if std::mem::replace(&mut self.used, true) {
            self.active = None;
            return Err("native-bound verifier already used");
        }
        if descriptor.is_empty() || descriptor.len() > 1 << 20 {
            return Err("native-bound descriptor size");
        }
        let expected = NativeExecutionEnvironmentV1::decode(descriptor)
            .map_err(|_| "native-bound original descriptor")?;
        let pins = capture_actual(&expected)?;
        let binding = Arc::new(blake3::hash(descriptor));
        self.active = Some(binding.clone());
        Ok(NativeInvocationGuardV1 { binding, pins })
    }

    fn after(&mut self, descriptor: &[u8], guard: &Self::Guard) -> Result<(), &'static str> {
        self.used = true;
        let Some(digest) = self.active.take() else {
            return Err("native-bound verifier out of sequence");
        };
        if !Arc::ptr_eq(&digest, &guard.binding)
            || descriptor.len() > 1 << 20
            || blake3::hash(descriptor) != *digest
        {
            return Err("native-bound descriptor changed");
        }
        guard
            .pins
            .validate_pins(CaptureModeV1::BoundWorker)
            .map_err(|_| "native-bound execution mapping/dependency changed")?;
        let _observed = capture_actual(&guard.pins.descriptor)?;
        guard
            .pins
            .validate_pins(CaptureModeV1::BoundWorker)
            .map_err(|_| "native-bound original pins changed during recapture")
    }
}

#[cfg(test)]
#[path = "native_environment_capture_worker_tests.rs"]
mod tests;
