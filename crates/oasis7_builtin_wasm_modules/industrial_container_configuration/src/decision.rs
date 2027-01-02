//! Hot ConfigureFactoryOutputContainer. Pin the original operator, command,
//! factory and complete spec to a single paid snapshot. Exact ID handles
//! preserve whitespace and spec identity, including every per-kind entry.
//! Keep the Paged FIFO refusal. Only dispatch a recognized capability body.
//! Decode first, but report an absent operator before a malformed command.
//!
//! Use agent.capability_mount Target with the returned class, continuing
//! through Retirement and TargetFactory. The host checks the factory ledger
//! authority. Only after authorization inspect contiguous UTF-8 pieces of
//! the original ID. A nonblank piece finishes the blankness test. Never
//! rebuild a map key from a piece. Do not inspect existing balances, jobs
//! or per-kind limits to decide whether the new spec can be installed.
//!
//! Registry refers to the preview's lookup, with the native missing-state
//! default. A native decode error here rejects the command. A failed read,
//! charge, append or guest call aborts. Preserve the original errors, IDs,
//! accepted/rejected events and safe-alternative bookkeeping in the host.
//! On Replace overwrite just this entry, encode, append acceptance and the
//! configuration update in order. Then reopen the updated registry and feed
//! industrial.output_buffer Jobs for the whole factory, not a ledger probe.
//! Feed its terminal result to Drain. Only a successful release registry
//! append can provide the new last event for safe-alternative settlement.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Invalid,
    Configure,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    RetiredFactory {},
    MissingTargetFactory {},
    ResolveFactoryLedger {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Terminal {
    Done {},
    PublishRegistry {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Dispatch {
        operator_exists: bool,
        command: Command,
    },
    Target {
        result: Target,
    },
    Authority {
        authorized: bool,
    },
    Factory {
        chunk: String,
        last: bool,
        slots: u8,
    },
    Registry {
        decoded: bool,
        factory: Key,
        spec: Key,
    },
    Installed {
        factory: Key,
        event: u64,
    },
    Drain {
        configuration: u64,
        result: Terminal,
    },
    Released {
        event: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingOperator,
    RejectPayload,
    OtherCommand,
    ReadTarget { class: &'static str },
    RejectRetired,
    RejectMissingFactory,
    ResolveAuthority,
    RejectAuthority,
    ReadFactoryId,
    RejectBlankFactory,
    RejectZeroSlots,
    ReadRegistry,
    RejectRegistry,
    Replace { factory: Key, spec: Key },
    ScanJobs { factory: Key, configuration: u64 },
    AppendReleaseRegistry,
    Finalize { event: u64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Dispatch {
            operator_exists: false,
            ..
        } => MissingOperator,
        I::Dispatch { command, .. } => match command {
            Command::Invalid => RejectPayload,
            Command::Configure => ReadTarget { class: "factory" },
            Command::Other => OtherCommand,
        },
        I::Target { result } => match result {
            Target::RetiredFactory {} => RejectRetired,
            Target::MissingTargetFactory {} => RejectMissingFactory,
            Target::ResolveFactoryLedger {} => ResolveAuthority,
        },
        I::Authority { authorized: false } => RejectAuthority,
        I::Authority { authorized: true } => ReadFactoryId,
        I::Factory { chunk, last, slots } => {
            if chunk.trim().is_empty() {
                if last {
                    RejectBlankFactory
                } else {
                    ReadFactoryId
                }
            } else if slots == 0 {
                RejectZeroSlots
            } else {
                ReadRegistry
            }
        }
        I::Registry { decoded: false, .. } => RejectRegistry,
        I::Registry { factory, spec, .. } => Replace { factory, spec },
        I::Installed { factory, event } => ScanJobs {
            factory,
            configuration: event,
        },
        I::Drain {
            configuration,
            result: Terminal::Done {},
        } => Finalize {
            event: configuration,
        },
        I::Drain {
            result: Terminal::PublishRegistry {},
            ..
        } => AppendReleaseRegistry,
        I::Released { event } => Finalize { event },
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Decision::*, Input as I, Target, Terminal, decide};

    #[test]
    fn operator_precedes_decode_error() {
        let route = |operator_exists, command| decide(I::Dispatch { operator_exists, command });
        assert_eq!(route(false, Command::Invalid), MissingOperator);
        assert_eq!(route(false, Command::Configure), MissingOperator);
        assert_eq!(route(true, Command::Invalid), RejectPayload);
        assert_eq!(route(true, Command::Other), OtherCommand);
        assert_eq!(route(true, Command::Configure), ReadTarget { class: "factory" });
    }

    #[test]
    fn target_errors_do_not_reach_ledger_or_preview() {
        let target = |result| decide(I::Target { result });
        assert_eq!(target(Target::RetiredFactory {}), RejectRetired);
        assert_eq!(target(Target::MissingTargetFactory {}), RejectMissingFactory);
        assert_eq!(target(Target::ResolveFactoryLedger {}), ResolveAuthority);
        assert_eq!(decide(I::Authority { authorized: false }), RejectAuthority);
        assert_eq!(decide(I::Authority { authorized: true }), ReadFactoryId);
    }

    fn inspect(piece: &str, last: bool, slots: u8) -> super::Decision {
        decide(I::Factory {
            chunk: piece.into(),
            last,
            slots,
        })
    }

    #[test]
    fn blank_factory_precedes_zero_slots_across_chunks() {
        for text in ["", "  ", "\u{3000}", "\t\n"] {
            assert_eq!(inspect(text, false, 0), ReadFactoryId);
            assert_eq!(inspect(text, true, 0), RejectBlankFactory);
        }
        assert_eq!(inspect("a", false, 0), RejectZeroSlots);
        assert_eq!(inspect(" a ", true, 0), RejectZeroSlots);
    }

    #[test]
    fn every_positive_slot_count_reaches_registry() {
        for slots in 1..=u8::MAX {
            assert_eq!(inspect(" x ", false, slots), ReadRegistry);
            assert_eq!(inspect(" x ", true, slots), ReadRegistry);
        }
    }

    #[test]
    fn registry_decode_failure_is_not_default_capacity() {
        let result = decide(I::Registry {
            decoded: false,
            factory: 42,
            spec: 1,
        });
        assert_eq!(result, RejectRegistry);
    }

    #[test]
    fn replacement_retains_the_exact_handles() {
        for (factory, spec) in [(0, 1), (2, 0), (u64::MAX, 7)] {
            let out = decide(I::Registry { decoded: true, factory, spec });
            assert_eq!(out, Replace { factory, spec });
        }
    }

    #[test]
    fn keep_configuration_event_if_no_job_was_released() {
        let scan = decide(I::Installed { factory: 8, event: 17 });
        assert_eq!(scan, ScanJobs { factory: 8, configuration: 17 });
        let out = decide(I::Drain {
            configuration: 17,
            result: Terminal::Done {},
        });
        assert_eq!(out, Finalize { event: 17 });
    }

    #[test]
    fn last_release_update_becomes_the_terminal_event() {
        let out = decide(I::Drain {
            configuration: 17,
            result: Terminal::PublishRegistry {},
        });
        assert_eq!(out, AppendReleaseRegistry);
        assert_eq!(decide(I::Released { event: 28 }), Finalize { event: 28 });
    }

    #[test]
    fn no_partial_buffer_or_target_result_can_complete_the_command() {
        for raw in [
            r#"{"kind":"drain","configuration":1,"result":{"kind":"next_job"}}"#,
            r#"{"kind":"target","result":{"kind":"read_target_factory"}}"#,
            r#"{"kind":"registry","decoded":true,"spec":1}"#,
            r#"{"kind":"factory","chunk":"a","last":true,"slots":256}"#,
            r#"{"kind":"released","event":3,"unused":true}"#,
        ] {
            assert!(serde_json::from_str::<I>(raw).is_err());
        }
    }
}
