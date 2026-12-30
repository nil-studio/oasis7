//! Orthogonal CAS blob data-plane and Stage S1 session authority HTTP/H2/TLS1.3 transport.
#[cfg(target_os = "linux")]
mod browser;
pub mod orthogonal_auth;

#[cfg(test)]
mod orthogonal_auth_tests;

#[cfg(test)]
#[path = "../tests/support/orthogonal_world.rs"]
mod orthogonal_world_fixture;

pub mod orthogonal_blob;

pub mod orthogonal_blob_read_http;

pub mod orthogonal_blob_data_http;

#[cfg(test)]
pub(crate) fn assert_nonempty_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    let Err(err) = result else {
        panic!("expected {context} to fail, got Ok");
    };
    assert!(
        !format!("{err:?}").trim().is_empty(),
        "{context} returned empty error"
    );
}
