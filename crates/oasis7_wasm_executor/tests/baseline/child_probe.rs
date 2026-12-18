//! Identify the single child belonging to this diagnostic call. Linux only
//! exposes task/children when the kernel enables CONFIG_PROC_CHILDREN.
use std::{fs, io, os::unix::fs::MetadataExt, path::PathBuf};

pub(super) enum ChildProbe {
    Task(PathBuf),
    Image { dev: u64, ino: u64 },
}

impl ChildProbe {
    pub(super) fn new(sealed: &fs::File) -> Self {
        let task = PathBuf::from("/proc/thread-self/children");
        match fs::metadata(&task) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            _ => return Self::Task(task),
        }
        // Resolve the task path as well on systems with a partial procfs.
        if let Ok(thread) = fs::read_link("/proc/thread-self") {
            let path = PathBuf::from("/proc").join(thread).join("children");
            match fs::metadata(&path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                _ => return Self::Task(path),
            }
        }
        let metadata = sealed.metadata().unwrap();
        Self::Image {
            dev: metadata.dev(),
            ino: metadata.ino(),
        }
    }

    pub(super) fn source(&self) -> &'static str {
        match self {
            Self::Task(_) => "task_children",
            Self::Image { .. } => "sealed_image_ppid",
        }
    }

    pub(super) fn find(&self, previous: Option<u32>) -> Option<u32> {
        match self {
            Self::Task(path) => {
                let children = fs::read_to_string(path).ok()?;
                let mut pids = children.split_whitespace();
                let pid = pids.next()?.parse().ok()?;
                pids.next().is_none().then_some(pid)
            }
            Self::Image { dev, ino } => {
                // This test owns a fresh memfd and never has two calls in
                // flight. Only inspect status for its exact executable.
                let matches = |pid: u32| {
                    let Ok(exe) = fs::metadata(format!("/proc/{pid}/exe")) else {
                        return false;
                    };
                    if (exe.dev(), exe.ino()) != (*dev, *ino) {
                        return false;
                    }
                    fs::read_to_string(format!("/proc/{pid}/status"))
                        .is_ok_and(|s| direct_child(&s, std::process::id()))
                };
                // Recheck the identity, without rescanning procfs, while
                // the synchronous caller still owns this unreaped child.
                if let Some(pid) = previous {
                    return matches(pid).then_some(pid);
                }
                let mut found = None;
                for entry in fs::read_dir("/proc").ok()? {
                    let entry = entry.ok()?;
                    let Ok(pid) = entry.file_name().to_str()?.parse() else {
                        continue;
                    };
                    if matches(pid) && found.replace(pid).is_some() {
                        return None;
                    }
                }
                found
            }
        }
    }
}

fn direct_child(status: &str, parent: u32) -> bool {
    let mut fields = status.lines().filter_map(|s| s.strip_prefix("PPid:"));
    fields.next().and_then(|s| s.trim().parse().ok()) == Some(parent) && fields.next().is_none()
}

#[test]
fn parent_match_requires_one_exact_parent() {
    assert!(direct_child("Pid:\t10\nPPid:\t7\n", 7));
    assert!(!direct_child("Pid:\t7\n", 7));
    assert!(!direct_child("PPid:\t70\n", 7));
    assert!(!direct_child("PPid:\t7\nPPid:\t7\n", 7));
}

#[test]
fn matching_image_without_direct_child_relationship_is_rejected() {
    let exe = fs::metadata("/proc/self/exe").unwrap();
    let probe = ChildProbe::Image {
        dev: exe.dev(),
        ino: exe.ino(),
    };
    assert_eq!(probe.find(Some(std::process::id())), None);
}
