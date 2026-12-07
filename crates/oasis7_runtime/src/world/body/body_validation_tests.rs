use super::*;
use crate::agent_state::BodyKernelView;

fn view(mass_kg: u64, radius_cm: u64, thrust_limit: u64, cross_section_cm2: u64) -> BodyKernelView {
    BodyKernelView {
        mass_kg,
        radius_cm,
        thrust_limit,
        cross_section_cm2,
    }
}

// Independent copy of the previous owned-string oracle. Keep its check order
// and exact messages here so the shared typed kernel cannot define its own
// expected result.
fn legacy_validate(current: &BodyKernelView, candidate: &BodyKernelView) -> Result<(), String> {
    fn range(field: &str, value: u64, min: u64, max: u64) -> Result<(), String> {
        if value < min || value > max {
            return Err(format!(
                "body guard {field} out of range: {value} not in {min}..={max}"
            ));
        }
        Ok(())
    }
    fn rate(field: &str, previous: u64, next: u64) -> Result<(), String> {
        if previous == 0 || 10 <= 1 {
            return Ok(());
        }
        let max = previous.saturating_mul(10);
        let min = previous / 10;
        if next > max || next < min {
            return Err(format!(
                "body guard {field} rate violation: prev={previous} next={next} factor=10"
            ));
        }
        Ok(())
    }
    range("mass_kg", candidate.mass_kg, 1, 1_000_000_000)?;
    range("radius_cm", candidate.radius_cm, 1, 1_000_000)?;
    range("thrust_limit", candidate.thrust_limit, 0, 10_000_000_000)?;
    let cross_section_max = candidate
        .radius_cm
        .saturating_mul(candidate.radius_cm)
        .saturating_mul(4)
        .max(1);
    range(
        "cross_section_cm2",
        candidate.cross_section_cm2,
        1,
        cross_section_max,
    )?;
    rate("mass_kg", current.mass_kg, candidate.mass_kg)?;
    rate("radius_cm", current.radius_cm, candidate.radius_cm)?;
    rate("thrust_limit", current.thrust_limit, candidate.thrust_limit)?;
    rate(
        "cross_section_cm2",
        current.cross_section_cm2,
        candidate.cross_section_cm2,
    )?;
    Ok(())
}

#[test]
fn hot_string_wrapper_matches_the_previous_ordered_guard_oracle() {
    let cases = [
        (view(100, 100, 100, 100), view(100, 100, 100, 100)),
        (view(100, 100, 100, 100), view(0, 100, 100, 100)),
        (
            view(100, 100, 100, 100),
            view(0, 1_000_001, 10_000_000_001, 0),
        ),
        (view(100, 100, 100, 100), view(100, 1_000_001, 100, 100)),
        (
            view(100, 100, 100, 100),
            view(100, 100, 10_000_000_001, 100),
        ),
        (view(100, 100, 100, 100), view(100, 2, 100, 17)),
        (view(100, 100, 100, 100), view(1_001, 2, 100, 17)),
        (view(100, 100, 100, 100), view(1_001, 100, 100, 100)),
        (view(100, 100, 100, 100), view(100, 1_001, 100, 100)),
        (view(100, 100, 100, 100), view(100, 100, 1_001, 100)),
        (view(100, 100, 100, 100), view(100, 100, 100, 1_001)),
        (view(0, 0, 0, 0), view(1, 1, 0, 1)),
        (view(u64::MAX, 100, 100, 100), view(1, 100, 100, 100)),
    ];
    for (current, candidate) in cases {
        assert_eq!(
            validate_body_kernel_view(&current, &candidate),
            legacy_validate(&current, &candidate),
            "current={current:?}, candidate={candidate:?}"
        );
    }
}

#[test]
fn work_is_charged_before_each_comparison_and_arithmetic_stage() {
    let valid = view(100, 100, 100, 100);
    let mut work = Vec::new();
    let result = validate_body_kernel_view_with_work(&valid, &valid, &mut |visits, bytes| {
        work.push((visits, bytes));
        Ok::<_, ()>(())
    });
    assert_eq!(result, Ok(Ok(())));
    assert_eq!(work, vec![(1, 0); 35]);

    let invalid = view(0, 100, 100, 100);
    work.clear();
    let result = validate_body_kernel_view_with_work(&valid, &invalid, &mut |visits, bytes| {
        work.push((visits, bytes));
        Ok::<_, ()>(())
    });
    assert_eq!(
        result,
        Ok(Err(BodyKernelValidationFailure::OutOfRange {
            field: "mass_kg",
            value: 0,
            min: 1,
            max: 1_000_000_000,
        }))
    );
    assert_eq!(work, [(1, 0)]);

    let rate_failure = view(1_001, 100, 100, 100);
    work.clear();
    let result =
        validate_body_kernel_view_with_work(&valid, &rate_failure, &mut |visits, bytes| {
            work.push((visits, bytes));
            Ok::<_, ()>(())
        });
    assert_eq!(
        result,
        Ok(Err(BodyKernelValidationFailure::RateViolation {
            field: "mass_kg",
            previous: 100,
            next: 1_001,
            factor: 10,
        }))
    );
    assert_eq!(work, vec![(1, 0); 16]);
}

#[test]
fn work_failure_precedes_the_guard_that_would_follow_it() {
    let valid = view(100, 100, 100, 100);
    let mut calls = 0;
    let result = validate_body_kernel_view_with_work(&valid, &valid, &mut |_, _| {
        calls += 1;
        if calls == 7 {
            Err("work denied")
        } else {
            Ok(())
        }
    });
    assert_eq!(result, Err("work denied"));
    assert_eq!(calls, 7);
}

#[test]
fn cross_section_limit_keeps_saturating_math_at_u64_extremes() {
    let mut calls = 0;
    let maximum = cross_section_max_for_radius(u64::MAX, &mut |_, _| {
        calls += 1;
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(maximum, u64::MAX);
    assert_eq!(calls, 3);
}
