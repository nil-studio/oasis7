//! Private local client persistence and bounded key loading.
//! Storage integrity does not establish world execution or acceptance authority.
#[cfg(unix)]
pub mod identity_store;
#[cfg(unix)]
pub mod machine_seal;
pub mod operation_store;
pub mod private_key_file;
#[cfg(any(unix, windows))]
pub mod private_storage;
pub mod task_slot_index;

#[cfg(all(test, any(unix, windows)))]
mod test_children;
