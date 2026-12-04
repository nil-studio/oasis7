//! Private operator/device keys use bounded, no-link platform loaders.
//! Ancestor directories and local listening processes must be trusted by the
//! operator; ownership checks do not isolate a compromised same-UID process.
use std::path::Path;
use zeroize::Zeroizing;

#[cfg(unix)]
pub fn read_private_key_file(path: &Path) -> Result<Zeroizing<[u8; 32]>, String> {
    use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
    use cap_std::fs::{Dir, MetadataExt, OpenOptions, OpenOptionsExt, PermissionsExt};
    use std::io::Read;
    let components = path.components().collect::<Vec<_>>();
    if !path.is_absolute()
        || components.len() < 2
        || components
            .iter()
            .skip(1)
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err("invalid private key path".into());
    }
    let mut parent = Dir::open_ambient_dir("/", cap_std::ambient_authority())
        .map_err(|_| "private key unavailable")?;
    for component in &components[1..components.len() - 1] {
        parent = parent
            .open_dir_nofollow(component.as_os_str())
            .map_err(|_| "private key unavailable")?;
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_NONBLOCK);
    let mut file = parent
        .open_with(components.last().unwrap().as_os_str(), &options)
        .map_err(|_| "private key unavailable")?;
    let metadata = file.metadata().map_err(|_| "private key unavailable")?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
        || metadata.permissions().mode() & 0o7777 != 0o600
        || metadata.len() != 32
    {
        return Err("private key requires operator-owned regular mode-0600 exact 32 bytes".into());
    }
    let mut key = Zeroizing::new([0; 32]);
    file.read_exact(&mut *key)
        .map_err(|_| "private key unavailable")?;
    let mut extra = [0; 1];
    if file
        .read(&mut extra)
        .map_err(|_| "private key unavailable")?
        != 0
    {
        return Err("private key size changed".into());
    }
    Ok(key)
}
#[cfg(windows)]
pub fn read_private_key_file(path: &Path) -> Result<Zeroizing<[u8; 32]>, String> {
    crate::private_storage::read_private_key(path)
}
#[cfg(not(any(unix, windows)))]
pub fn read_private_key_file(_: &Path) -> Result<Zeroizing<[u8; 32]>, String> {
    Err("private key loading unsupported on this platform".into())
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    #[test]
    fn exact_private_key_read_rejects_missing_lengths_and_links_without_creating_paths() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("o7-private-key-{}", hex::encode(getrandom_bytes())));
        assert!(read_private_key_file(&root.join("missing")).is_err());
        assert!(!root.exists());
        let directory = crate::private_storage::open_root(&root).unwrap();
        assert!(crate::private_storage::publish_immutable(&directory, "key", &[7; 32]).unwrap());
        drop(directory);
        let path = root.join("key");
        assert_eq!(&*read_private_key_file(&path).unwrap(), &[7; 32]);
        for size in [0, 31, 33] {
            std::fs::write(&path, vec![7; size]).unwrap();
            assert!(read_private_key_file(&path).is_err());
        }
        std::fs::write(&path, [7; 32]).unwrap();
        let alias = root.join("alias");
        std::fs::hard_link(&path, &alias).unwrap();
        assert!(read_private_key_file(&path).is_err());
        std::fs::remove_file(alias).unwrap();
        assert_eq!(&*read_private_key_file(&path).unwrap(), &[7; 32]);
        assert!(read_private_key_file(Path::new("relative/key")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    fn getrandom_bytes() -> [u8; 16] {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).unwrap();
        bytes
    }
}
