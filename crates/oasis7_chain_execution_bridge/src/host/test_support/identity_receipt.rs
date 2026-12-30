//! Minimal offline CLI dispatcher for execution-bridge unit tests.
use std::collections::BTreeSet;

pub(crate) fn dispatch<'a>(mut args: impl Iterator<Item = &'a str>) -> Option<Result<(), String>> {
    let command = args.next()?;
    match command {
        "inspect" => Some(run_inspect(args)),
        "bft-header" => {
            #[cfg(unix)]
            {
                Some(crate::formal_bft_header_cli::run(args))
            }
            #[cfg(not(unix))]
            {
                let _ = args;
                Some(Err(
                    "UNSUPPORTED_ROLE_OR_PROFILE: formal header CLI requires Unix".into(),
                ))
            }
        }
        "bft-prefix" => {
            #[cfg(unix)]
            {
                Some(crate::formal_bft_prefix_cli::run(args))
            }
            #[cfg(not(unix))]
            {
                let _ = args;
                Some(Err(
                    "UNSUPPORTED_ROLE_OR_PROFILE: formal prefix CLI requires Unix".into(),
                ))
            }
        }
        "bft-read" => {
            #[cfg(unix)]
            {
                Some(crate::formal_bft_read_cli::run(args))
            }
            #[cfg(not(unix))]
            {
                let _ = args;
                Some(Err(
                    "UNSUPPORTED_ROLE_OR_PROFILE: formal BFT read CLI requires Unix".into(),
                ))
            }
        }
        _ => None,
    }
}

fn run_inspect<'a>(mut args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let command = match args.next() {
        None | Some("--help") => {
            if args.next().is_some() {
                return Err("inspect help accepts no other arguments".into());
            }
            return Ok(());
        }
        Some(command) => command,
    };
    let tail: Vec<&str> = args.collect();
    let required: &[&str] = match command {
        "bootstrap" | "history" => &["--trusted-config", "--evidence"],
        _ => return Err(format!("unknown inspect command: {command}")),
    };
    if tail.is_empty() || tail == ["--help"] || tail == ["-h"] {
        return Ok(());
    }
    let mut seen = BTreeSet::new();
    for pair in tail.chunks(2) {
        let flag = pair[0];
        if !required.contains(&flag) {
            return Err(format!("unknown inspect {command} option: {flag}"));
        }
        if !seen.insert(flag) {
            return Err(format!("duplicate inspect {command} option: {flag}"));
        }
        let _ = pair
            .get(1)
            .filter(|value| !value.trim().is_empty() && !value.starts_with("--"))
            .ok_or_else(|| format!("inspect {command} {flag} requires a value"))?;
    }
    for flag in required {
        if !seen.contains(flag) {
            return Err(format!("inspect {command} requires {flag}"));
        }
    }
    match command {
        "bootstrap" => crate::controlled_bootstrap_cli::run(tail.iter().copied()),
        "history" => crate::controlled_history_cli::run(tail.iter().copied()),
        _ => unreachable!("validated inspect command"),
    }
}
