//! Allocation-free validation for the canonical body kernel view.
use crate::agent_state::BodyKernelView;
use std::convert::Infallible;
use std::fmt;

const BODY_MASS_KG_MIN: u64 = 1;
const BODY_MASS_KG_MAX: u64 = 1_000_000_000;
const BODY_RADIUS_CM_MIN: u64 = 1;
const BODY_RADIUS_CM_MAX: u64 = 1_000_000;
const BODY_THRUST_LIMIT_MIN: u64 = 0;
const BODY_THRUST_LIMIT_MAX: u64 = 10_000_000_000;
const BODY_CROSS_SECTION_CM2_MIN: u64 = 1;
const BODY_CHANGE_FACTOR_MAX: u64 = 10;

/// An original body-guard failure, represented without allocating its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::world) enum BodyKernelValidationFailure {
    OutOfRange {
        field: &'static str,
        value: u64,
        min: u64,
        max: u64,
    },
    RateViolation {
        field: &'static str,
        previous: u64,
        next: u64,
        factor: u64,
    },
}

impl fmt::Display for BodyKernelValidationFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange {
                field,
                value,
                min,
                max,
            } => write!(
                formatter,
                "body guard {field} out of range: {value} not in {min}..={max}"
            ),
            Self::RateViolation {
                field,
                previous,
                next,
                factor,
            } => write!(
                formatter,
                "body guard {field} rate violation: prev={previous} next={next} factor={factor}"
            ),
        }
    }
}

/// Keep Hot's original owned error contract over this allocation-free core.
pub(in crate::world) fn validate_body_kernel_view(
    current: &BodyKernelView,
    candidate: &BodyKernelView,
) -> Result<(), String> {
    let mut no_work = |_: u64, _: u64| Ok::<_, Infallible>(());
    match validate_body_kernel_view_with_work(current, candidate, &mut no_work) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(failure)) => Err(failure.to_string()),
        Err(never) => match never {},
    }
}

/// Validate the original eight checks in their existing order. The callback
/// runs before each comparison or arithmetic operation so a paid caller can
/// admit scalar work before the operation begins.
pub(in crate::world) fn validate_body_kernel_view_with_work<E>(
    current: &BodyKernelView,
    candidate: &BodyKernelView,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Result<(), BodyKernelValidationFailure>, E> {
    if let Err(failure) = ensure_range(
        "mass_kg",
        candidate.mass_kg,
        BODY_MASS_KG_MIN,
        BODY_MASS_KG_MAX,
        work,
    )? {
        return Ok(Err(failure));
    }
    if let Err(failure) = ensure_range(
        "radius_cm",
        candidate.radius_cm,
        BODY_RADIUS_CM_MIN,
        BODY_RADIUS_CM_MAX,
        work,
    )? {
        return Ok(Err(failure));
    }
    if let Err(failure) = ensure_range(
        "thrust_limit",
        candidate.thrust_limit,
        BODY_THRUST_LIMIT_MIN,
        BODY_THRUST_LIMIT_MAX,
        work,
    )? {
        return Ok(Err(failure));
    }

    let cross_section_max = cross_section_max_for_radius(candidate.radius_cm, work)?;
    if let Err(failure) = ensure_range(
        "cross_section_cm2",
        candidate.cross_section_cm2,
        BODY_CROSS_SECTION_CM2_MIN,
        cross_section_max,
        work,
    )? {
        return Ok(Err(failure));
    }

    if let Err(failure) = ensure_rate("mass_kg", current.mass_kg, candidate.mass_kg, work)? {
        return Ok(Err(failure));
    }
    if let Err(failure) = ensure_rate("radius_cm", current.radius_cm, candidate.radius_cm, work)? {
        return Ok(Err(failure));
    }
    if let Err(failure) = ensure_rate(
        "thrust_limit",
        current.thrust_limit,
        candidate.thrust_limit,
        work,
    )? {
        return Ok(Err(failure));
    }
    if let Err(failure) = ensure_rate(
        "cross_section_cm2",
        current.cross_section_cm2,
        candidate.cross_section_cm2,
        work,
    )? {
        return Ok(Err(failure));
    }
    Ok(Ok(()))
}

fn ensure_range<E>(
    field: &'static str,
    value: u64,
    min: u64,
    max: u64,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Result<(), BodyKernelValidationFailure>, E> {
    work(1, 0)?;
    if value < min {
        return Ok(Err(BodyKernelValidationFailure::OutOfRange {
            field,
            value,
            min,
            max,
        }));
    }
    work(1, 0)?;
    if value > max {
        return Ok(Err(BodyKernelValidationFailure::OutOfRange {
            field,
            value,
            min,
            max,
        }));
    }
    Ok(Ok(()))
}

fn ensure_rate<E>(
    field: &'static str,
    previous: u64,
    next: u64,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Result<(), BodyKernelValidationFailure>, E> {
    work(1, 0)?;
    if previous == 0 {
        return Ok(Ok(()));
    }
    work(1, 0)?;
    if BODY_CHANGE_FACTOR_MAX <= 1 {
        return Ok(Ok(()));
    }
    work(1, 0)?;
    let max = previous.saturating_mul(BODY_CHANGE_FACTOR_MAX);
    work(1, 0)?;
    let min = previous / BODY_CHANGE_FACTOR_MAX;
    work(1, 0)?;
    if next > max {
        return Ok(Err(BodyKernelValidationFailure::RateViolation {
            field,
            previous,
            next,
            factor: BODY_CHANGE_FACTOR_MAX,
        }));
    }
    work(1, 0)?;
    if next < min {
        return Ok(Err(BodyKernelValidationFailure::RateViolation {
            field,
            previous,
            next,
            factor: BODY_CHANGE_FACTOR_MAX,
        }));
    }
    Ok(Ok(()))
}

fn cross_section_max_for_radius<E>(
    radius_cm: u64,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<u64, E> {
    work(1, 0)?;
    let squared = radius_cm.saturating_mul(radius_cm);
    work(1, 0)?;
    let scaled = squared.saturating_mul(4);
    work(1, 0)?;
    Ok(scaled.max(BODY_CROSS_SECTION_CM2_MIN))
}

#[cfg(test)]
#[path = "body_validation_tests.rs"]
mod tests;
