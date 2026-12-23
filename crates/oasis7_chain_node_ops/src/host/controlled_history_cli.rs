use std::io::Read;
use std::path::Path;

pub fn read_bounded(path: &Path, maximum: u64) -> Result<Vec<u8>, String> {
    #[cfg(not(unix))]
    {
        let _ = (path, maximum);
        Err("offline history file verification is unsupported on this platform".into())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Operator-controlled directory boundary: reject every observed symlink
        // component and use no-follow for the final open; no hostile same-UID
        // ancestor replacement guarantee is claimed.
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(path)
        };
        for component in absolute.ancestors() {
            let metadata = std::fs::symlink_metadata(component).map_err(|e| e.to_string())?;
            if metadata.file_type().is_symlink() {
                return Err("history input symlink refused".into());
            }
        }
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&absolute)
            .map_err(|e| e.to_string())?;
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > maximum {
            return Err("history input file type/size refused".into());
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(maximum + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > maximum {
            return Err("history input file grew beyond budget".into());
        }
        Ok(bytes)
    }
}
