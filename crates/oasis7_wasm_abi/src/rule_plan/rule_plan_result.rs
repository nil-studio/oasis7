//! Strict raw result decoder. Outer map field order follows the existing SDK,
//! but duplicate/unknown keys, float/negative values and non-shortest integers
//! never reach the typed column representation.
use super::*;
use crate::{ModuleCallRequest, module_raw_output::validate_module_output_counts_v1};

#[derive(Debug, Clone, Copy)]
pub struct RuleResultExpectationV1<'a> {
    pub first: u64,
    pub rows: usize,
    pub columns: &'a [(u64, u64)],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleBatchResultV1 {
    pub rows: Vec<Vec<u64>>,
    pub actual_output_bytes: u64,
}

fn mark(seen: &mut u8, bit: u8) -> Result<()> {
    if *seen & bit != 0 {
        return Err(RuleWireErrorV1::Shape);
    }
    *seen |= bit;
    Ok(())
}

fn payload(
    r: &mut Reader<'_>,
    trace: &str,
    expected: RuleResultExpectationV1<'_>,
) -> Result<Vec<Vec<u64>>> {
    r.array(3)?;
    if r.uint()? != 1 || r.id()? != trace {
        return Err(RuleWireErrorV1::Shape);
    }
    if r.length(4)? != expected.rows || expected.rows > r.rest.len() || expected.rows > r.items {
        return Err(RuleWireErrorV1::Bounds);
    }
    let mut rows = Vec::new();
    rows.try_reserve_exact(expected.rows)
        .map_err(|_| RuleWireErrorV1::Bounds)?;
    for index in 0..expected.rows {
        r.array(2)?;
        let ordinal = expected
            .first
            .checked_add(index as u64)
            .ok_or(RuleWireErrorV1::Bounds)?;
        if r.uint()? != ordinal {
            return Err(RuleWireErrorV1::Shape);
        }
        r.array(expected.columns.len())?;
        if expected.columns.len() > r.rest.len() || expected.columns.len() > r.items {
            return Err(RuleWireErrorV1::Bounds);
        }
        let mut row = Vec::new();
        row.try_reserve_exact(expected.columns.len())
            .map_err(|_| RuleWireErrorV1::Bounds)?;
        for &(min, max) in expected.columns {
            let value = r.uint()?;
            if value < min || value > max {
                return Err(RuleWireErrorV1::Shape);
            }
            row.push(value);
        }
        rows.push(row);
    }
    Ok(rows)
}

fn emit(
    r: &mut Reader<'_>,
    trace: &str,
    expected: RuleResultExpectationV1<'_>,
) -> Result<Vec<Vec<u64>>> {
    r.array(1)?;
    if r.length(5)? != 2 {
        return Err(RuleWireErrorV1::Shape);
    }
    let mut seen = 0;
    let mut rows = None;
    for _ in 0..2 {
        match r.id()?.as_str() {
            "kind" => {
                mark(&mut seen, 1)?;
                if r.id()? != "runtime.rule_result.v1" {
                    return Err(RuleWireErrorV1::Shape);
                }
            }
            "payload" => {
                mark(&mut seen, 2)?;
                rows = Some(payload(r, trace, expected)?);
            }
            _ => return Err(RuleWireErrorV1::Shape),
        }
    }
    if seen != 3 {
        return Err(RuleWireErrorV1::Shape);
    }
    rows.ok_or(RuleWireErrorV1::Shape)
}

/// The expected trace and row interval must originate from the host's admitted
/// request. This decoder does not authorize a node or consume its one-shot token.
pub fn decode_rule_result_v1(
    bytes: &[u8],
    request: &ModuleCallRequest,
    expected: RuleResultExpectationV1<'_>,
    bounds: RuleWireBoundsV1,
) -> Result<RuleBatchResultV1> {
    let actual = u64::try_from(bytes.len()).map_err(|_| RuleWireErrorV1::Bounds)?;
    validate_module_output_counts_v1(request, 0, 1, actual).map_err(|_| RuleWireErrorV1::Bounds)?;
    if expected.rows == 0
        || request.trace_id.len() != 64
        || !request
            .trace_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(RuleWireErrorV1::Shape);
    }
    let mut r = Reader::new(bytes, bounds)?;
    let fields = r.length(5)?;
    if !(2..=5).contains(&fields) {
        return Err(RuleWireErrorV1::Shape);
    }
    let mut seen = 0;
    let mut rows = None;
    for _ in 0..fields {
        match r.id()?.as_str() {
            "new_state" => {
                mark(&mut seen, 1)?;
                r.null()?;
            }
            "effects" => {
                mark(&mut seen, 2)?;
                r.array(0)?;
            }
            "emits" => {
                mark(&mut seen, 4)?;
                rows = Some(emit(&mut r, &request.trace_id, expected)?);
            }
            "tick_lifecycle" => {
                mark(&mut seen, 8)?;
                r.null()?;
            }
            "output_bytes" => {
                mark(&mut seen, 16)?;
                // The guest field is required but never used as trusted usage.
                let _ = r.uint()?;
            }
            _ => return Err(RuleWireErrorV1::Shape),
        }
    }
    if seen & 20 != 20 {
        return Err(RuleWireErrorV1::Shape);
    }
    r.finish()?;
    Ok(RuleBatchResultV1 {
        rows: rows.ok_or(RuleWireErrorV1::Shape)?,
        actual_output_bytes: actual,
    })
}
