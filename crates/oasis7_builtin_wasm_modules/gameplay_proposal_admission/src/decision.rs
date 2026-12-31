//! One paid step of OpenGovernanceProposal. The host binds the action,
//! window and cursor across calls, stops on denial and owns the ordered
//! option set. Opening does not replace M5 council voting or finalization.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Actor {
        exists: bool,
    },
    Key {
        raw: String,
    },
    Proposal {
        exists: bool,
    },
    Title {
        raw: String,
    },
    Description {
        raw: String,
    },
    Terms {
        window: u64,
        quorum: u64,
        threshold: u16,
    },
    OptionText {
        raw: String,
    },
    OptionLookup {
        exists: bool,
    },
    OptionsExhausted {
        unique: u64,
        now: u64,
        window: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingActor,
    ReadKey,
    EmptyKey,
    LookupProposal { key: String },
    AlreadyExists,
    ReadTitle,
    EmptyTitle,
    ReadDescription { title: String },
    EmptyDescription,
    CheckTerms { description: String },
    InvalidWindow,
    ZeroQuorum,
    InvalidThreshold,
    ReadOption,
    ProbeOption { value: String },
    InsertOption,
    TooFewOptions,
    Open { closes_at: u64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Actor { exists: false } => MissingActor,
        Input::Actor { exists: true } => ReadKey,
        Input::Key { raw } => match raw.trim() {
            "" => EmptyKey,
            key => LookupProposal { key: key.into() },
        },
        Input::Proposal { exists: true } => AlreadyExists,
        Input::Proposal { exists: false } => ReadTitle,
        Input::Title { raw } => match raw.trim() {
            "" => EmptyTitle,
            title => ReadDescription {
                title: title.into(),
            },
        },
        Input::Description { raw } => match raw.trim() {
            "" => EmptyDescription,
            description => CheckTerms {
                description: description.into(),
            },
        },
        Input::Terms {
            window,
            quorum,
            threshold,
        } => {
            if !(1..=1_440).contains(&window) {
                InvalidWindow
            } else if quorum == 0 {
                ZeroQuorum
            } else if !(5_000..=10_000).contains(&threshold) {
                InvalidThreshold
            } else {
                ReadOption
            }
        }
        // Charge raw bytes before trim, then probe by trimmed bytes even
        // for duplicates. Only a miss requires reservation and insert work.
        Input::OptionText { raw } => match raw.trim() {
            "" => ReadOption,
            value => ProbeOption {
                value: value.into(),
            },
        },
        Input::OptionLookup { exists: true } => ReadOption,
        Input::OptionLookup { exists: false } => InsertOption,
        Input::OptionsExhausted {
            unique,
            now,
            window,
        } => {
            if unique < 2 {
                TooFewOptions
            } else {
                Open {
                    closes_at: now.saturating_add(window),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, decide};
    use std::collections::BTreeSet;

    #[test]
    fn actor_then_trimmed_key_before_any_title() {
        assert_eq!(decide(Actor { exists: false }), MissingActor);
        assert_eq!(decide(Actor { exists: true }), ReadKey);
        let key = |raw: &str| decide(Key { raw: raw.into() });
        assert_eq!(key("\u{3000}\n"), EmptyKey);
        assert_eq!(key(" K "), LookupProposal { key: "K".into() });
        assert_eq!(decide(Proposal { exists: true }), AlreadyExists);
        assert_eq!(decide(Proposal { exists: false }), ReadTitle);
    }

    #[test]
    fn text_is_paid_separately_and_keeps_internal_spaces() {
        let heading = |raw: &str| decide(Title { raw: raw.into() });
        let body = |raw: &str| decide(Description { raw: raw.into() });
        assert_eq!(heading("\t"), EmptyTitle);
        let title = "A  B".into();
        assert_eq!(heading(" A  B "), ReadDescription { title });
        assert_eq!(body(" "), EmptyDescription);
        let description = "text".into();
        assert_eq!(body(" text\n"), CheckTerms { description });
    }

    #[test]
    fn window_then_quorum_then_threshold_inclusive() {
        let terms = |window, quorum, threshold| {
            decide(Terms {
                window,
                quorum,
                threshold,
            })
        };
        assert_eq!(terms(0, 0, 0), InvalidWindow);
        assert_eq!(terms(1_441, 1, 5_000), InvalidWindow);
        assert_eq!(terms(1, 0, 0), ZeroQuorum);
        assert_eq!(terms(1, 1, 4_999), InvalidThreshold);
        assert_eq!(terms(1, 1, 10_001), InvalidThreshold);
        assert_eq!(terms(1, 1, 5_000), ReadOption);
        assert_eq!(terms(1_440, u64::MAX, 10_000), ReadOption);
    }

    #[test]
    fn every_nonblank_option_probes_but_only_new_values_insert() {
        let mut options = BTreeSet::new();
        let mut probes = 0;
        for raw in [" z ", " ", "a", "z", " A"] {
            match decide(OptionText { raw: raw.into() }) {
                ReadOption => assert_eq!(raw, " "),
                ProbeOption { value } => {
                    probes += 1;
                    let exists = options.contains(&value);
                    match decide(OptionLookup { exists }) {
                        InsertOption => assert!(options.insert(value)),
                        ReadOption => assert!(exists),
                        other => panic!("unexpected lookup decision: {other:?}"),
                    }
                }
                other => panic!("unexpected option decision: {other:?}"),
            }
        }
        assert_eq!(probes, 4);
        assert_eq!(options.into_iter().collect::<Vec<_>>(), ["A", "a", "z"]);
    }

    #[test]
    fn two_distinct_options_and_saturating_close_time() {
        let finish = |unique, now| {
            decide(OptionsExhausted {
                unique,
                now,
                window: 10,
            })
        };
        assert_eq!(finish(0, 1), TooFewOptions);
        assert_eq!(finish(1, 1), TooFewOptions);
        assert_eq!(finish(2, 1), Open { closes_at: 11 });
        let closes_at = u64::MAX;
        assert_eq!(finish(3, u64::MAX - 1), Open { closes_at });
    }
}
