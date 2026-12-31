//! Price only the measured counts. Never use the guest pointer width for
//! host lengths, or move an existing fee check across a manifest lookup.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Width {
    Bits32,
    Bits64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Deploy {
        wasm_bytes: u64,
    },
    Compile {
        width: Width,
        source_bytes: u64,
        wasm_bytes: u64,
    },
    Install {
        exports: u64,
        subscriptions: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidCount,
    Electricity { amount: i64 },
}

fn blocks(count: u64, unit: i64, minimum: i64) -> i64 {
    ((count as i64).saturating_add(unit - 1) / unit).max(minimum)
}

pub fn decide(input: Input) -> Decision {
    let amount = match input {
        Input::Deploy { wasm_bytes } => blocks(wasm_bytes, 2_048, 1),
        Input::Compile {
            width,
            source_bytes,
            wasm_bytes,
        } => {
            let max = match width {
                Width::Bits32 => u64::from(u32::MAX),
                Width::Bits64 => u64::MAX,
            };
            if source_bytes > max || wasm_bytes > max {
                return Decision::InvalidCount;
            }
            let total = source_bytes.saturating_add(wasm_bytes).min(max);
            blocks(total, 1_024, 2)
        }
        Input::Install {
            exports,
            subscriptions,
        } => 1_i64
            .saturating_add(exports as i64)
            .saturating_add(subscriptions as i64)
            .max(1),
    };
    Decision::Electricity { amount }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, Width, decide};

    fn fee(amount: i64) -> Decision {
        Decision::Electricity { amount }
    }

    #[test]
    fn count_blocks_after_combining_source_and_binary() {
        let deploy = |wasm_bytes| decide(Input::Deploy { wasm_bytes });
        assert_eq!(deploy(0), fee(1));
        assert_eq!(deploy(2_048), fee(1));
        assert_eq!(deploy(2_049), fee(2));
        let compile = |n| {
            decide(Input::Compile {
                width: Width::Bits64,
                source_bytes: 1,
                wasm_bytes: n,
            })
        };
        assert_eq!(compile(0), fee(2));
        assert_eq!(compile(2_047), fee(2));
        assert_eq!(compile(2_048), fee(3));
    }

    #[test]
    fn host_saturation_precedes_signed_conversion() {
        let compile = |width, n| {
            decide(Input::Compile {
                width,
                source_bytes: n,
                wasm_bytes: 1,
            })
        };
        let high = u64::from(u32::MAX);
        assert_eq!(compile(Width::Bits32, high), fee(4_194_304));
        assert_eq!(compile(Width::Bits32, high + 1), Decision::InvalidCount);
        assert_eq!(compile(Width::Bits64, u64::MAX), fee(2));
    }

    #[test]
    fn upgrades_and_rollbacks_use_the_target_manifest_counts() {
        let install = |exports, subscriptions| {
            decide(Input::Install {
                exports,
                subscriptions,
            })
        };
        assert_eq!(install(0, 0), fee(1));
        assert_eq!(install(2, 3), fee(6));
        assert_eq!(install(i64::MAX as u64, 1), fee(i64::MAX));
    }
}
