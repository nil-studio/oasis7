//! Keep factory and tag pre-read charges before stage admission. Only the
//! subsequent paid comparisons short-circuit after a denial or first match.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Bootstrap,
    ScaleOut,
    Governance,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Stage {
        current: Stage,
        gate: String,
    },
    /// The metered path supplies one paid preference, then each paid
    /// factory tag in source order. No lookahead or full-list reservation.
    TagStep {
        preferred: String,
        #[serde(deserialize_with = "Option::deserialize")]
        installed: Option<String>,
    },
    /// For callers which have already acquired both complete arrays.
    Tags {
        preferred: Vec<String>,
        factory: Vec<String>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Deny,
    ReadInstalled,
    NextPreferred,
    NextInstalled,
    InvalidPrefix,
}

fn normalized(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

pub fn decide(input: Input) -> Decision {
    let allowed = match input {
        Input::Stage { current, gate } => match normalized(&gate).as_str() {
            "scale_out" | "scaleout" | "scale-out" => current >= Stage::ScaleOut,
            "governance" => current >= Stage::Governance,
            // Bootstrap is the first stage. Empty and unknown gates remain
            // permissive for existing recipe versions.
            _ => true,
        },
        Input::TagStep {
            preferred,
            installed,
        } => {
            let want = preferred.trim();
            return match installed {
                None if want.is_empty() => Decision::NextPreferred,
                None => Decision::ReadInstalled,
                Some(_) if want.is_empty() => Decision::InvalidPrefix,
                Some(have) if want.eq_ignore_ascii_case(have.trim()) => Decision::Allow,
                Some(_) => Decision::NextInstalled,
            };
        }
        Input::Tags { preferred, factory } => {
            if preferred.is_empty() {
                return Decision::Allow;
            }
            let available = factory
                .iter()
                .map(|tag| normalized(tag))
                .filter(|tag| !tag.is_empty())
                .collect::<BTreeSet<_>>();
            preferred
                .iter()
                .any(|tag| available.contains(&normalized(tag)))
        }
    };
    if allowed {
        Decision::Allow
    } else {
        Decision::Deny
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::{Allow, Deny};
    use super::Stage::{Bootstrap, Governance, ScaleOut};
    use super::{Decision, Input, Stage, decide};

    fn stage(current: Stage, gate: &str) -> Decision {
        decide(Input::Stage {
            current,
            gate: gate.into(),
        })
    }

    #[test]
    fn stage_order_aliases_and_unknown_gates() {
        for gate in [" SCALE-OUT ", "ScaleOut", "scale_out"] {
            assert_eq!(stage(Bootstrap, gate), Deny);
            assert_eq!(stage(ScaleOut, gate), Allow);
            assert_eq!(stage(Governance, gate), Allow);
        }
        assert_eq!(stage(ScaleOut, " Governance "), Deny);
        assert_eq!(stage(Governance, "governance"), Allow);
        for gate in ["", "bootstrap", "next"] {
            assert_eq!(stage(Bootstrap, gate), Allow);
        }
    }

    #[test]
    fn paid_comparisons_skip_blank_preferences_and_stop_at_first_match() {
        let step = |want: &str, have: Option<&str>| {
            decide(Input::TagStep {
                preferred: want.into(),
                installed: have.map(String::from),
            })
        };
        assert_eq!(step(" ", None), Decision::NextPreferred);
        assert_eq!(step(" ", Some("x")), Decision::InvalidPrefix);
        assert_eq!(step(" Al ", None), Decision::ReadInstalled);
        assert_eq!(step(" Al ", Some("Fe")), Decision::NextInstalled);
        assert_eq!(step(" Al ", Some("AL ")), Allow);
    }

    fn tags(preferred: &[&str], factory: &[&str]) -> Decision {
        decide(Input::Tags {
            preferred: preferred.iter().map(|s| (*s).into()).collect(),
            factory: factory.iter().map(|s| (*s).into()).collect(),
        })
    }

    #[test]
    fn any_nonempty_match_with_ascii_case_folding_only() {
        assert_eq!(tags(&[], &[]), Allow);
        assert_eq!(tags(&[" "], &[" "]), Deny);
        assert_eq!(tags(&["unrelated", " Al "], &["AL", "al"]), Allow);
        assert_eq!(tags(&["Ä"], &["ä"]), Deny);
        assert_eq!(tags(&["a"], &[]), Deny);
    }
}
