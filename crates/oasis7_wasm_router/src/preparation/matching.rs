use super::*;
use crate::filtering::compare_number;

pub fn prepared_module_subscribes_to_action_with_hooks<H: PreparationHooks>(
    subscriptions: &OwnedPreparedSubscriptions<H::Regex, H::Charge>,
    stage: ModuleSubscriptionStage,
    kind: &str,
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    hooks.check_prepared(&subscriptions._charge)?;
    match_action(&subscriptions.value, stage, kind, value, hooks)
}
pub fn prepared_module_subscribes_to_event_with_hooks<H: PreparationHooks>(
    subscriptions: &OwnedPreparedSubscriptions<H::Regex, H::Charge>,
    kind: &str,
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    hooks.check_prepared(&subscriptions._charge)?;
    match_event(&subscriptions.value, kind, value, hooks)
}
pub(super) fn match_action<H: PreparationHooks>(
    subscriptions: &[PreparedSubscription<H::Regex>],
    stage: ModuleSubscriptionStage,
    kind: &str,
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    match_subscriptions(subscriptions, stage, FilterKind::Action, kind, value, hooks)
}
pub(super) fn match_event<H: PreparationHooks>(
    subscriptions: &[PreparedSubscription<H::Regex>],
    kind: &str,
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    match_subscriptions(
        subscriptions,
        ModuleSubscriptionStage::PostEvent,
        FilterKind::Event,
        kind,
        value,
        hooks,
    )
}
fn match_subscriptions<H: PreparationHooks>(
    subscriptions: &[PreparedSubscription<H::Regex>],
    stage: ModuleSubscriptionStage,
    filter_kind: FilterKind,
    kind: &str,
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    let started = Instant::now();
    let result = (|| {
        for subscription in subscriptions {
            hooks.visit(RouterWork::Subscription)?;
            if subscription.resolved_stage != stage {
                continue;
            }
            let kinds = match filter_kind {
                FilterKind::Action => &subscription.action_kinds,
                FilterKind::Event => &subscription.event_kinds,
            };
            let mut kind_matches = false;
            for pattern in kinds {
                hooks.visit(RouterWork::Kind {
                    pattern,
                    value: kind,
                })?;
                if subscription_match(pattern, kind) {
                    kind_matches = true;
                    break;
                }
            }
            if !kind_matches {
                continue;
            }
            let rules = subscription
                .filters
                .as_ref()
                .and_then(|filters| match filter_kind {
                    FilterKind::Action => filters.action.as_ref(),
                    FilterKind::Event => filters.event.as_ref(),
                });
            if let Some(rules) = rules {
                if ruleset_matches(rules, value, hooks)? {
                    return Ok(true);
                }
            } else {
                return Ok(true);
            }
        }
        Ok(false)
    })();
    metrics::observe_wasm_router_match(elapsed_ms(started), true, false);
    result
}
fn ruleset_matches<H: PreparationHooks>(
    rules: &PreparedRuleSet<H::Regex>,
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    match rules {
        PreparedRuleSet::List(rules) => all(rules, value, hooks),
        PreparedRuleSet::Group(group) => {
            if !all(&group.all, value, hooks)? {
                return Ok(false);
            }
            if group.any.is_empty() {
                return Ok(true);
            }
            for rule in &group.any {
                if rule_matches(rule, value, hooks)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}
fn all<H: PreparationHooks>(
    rules: &[PreparedMatchRule<H::Regex>],
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    for rule in rules {
        if !rule_matches(rule, value, hooks)? {
            return Ok(false);
        }
    }
    Ok(true)
}
fn rule_matches<H: PreparationHooks>(
    rule: &PreparedMatchRule<H::Regex>,
    value: &JsonValue,
    hooks: &mut H,
) -> Result<bool, H::Control> {
    hooks.visit(RouterWork::Rule)?;
    hooks.visit(RouterWork::Pointer {
        path: &rule.path,
        document: value,
    })?;
    let current = {
        let _pointer_charge = hooks.admit_pointer(&rule.path)?;
        value.pointer(&rule.path)
    };
    let Some(current) = current else {
        return Ok(false);
    };
    match &rule.operator {
        PreparedMatchOperator::Eq(expected) => {
            hooks.visit(RouterWork::Compare { current, expected })?;
            Ok(current == expected)
        }
        PreparedMatchOperator::Ne(expected) => {
            hooks.visit(RouterWork::Compare { current, expected })?;
            Ok(current != expected)
        }
        PreparedMatchOperator::Gt(threshold) => {
            hooks.visit(RouterWork::Number { current })?;
            Ok(compare_number(current, |value| value > *threshold))
        }
        PreparedMatchOperator::Gte(threshold) => {
            hooks.visit(RouterWork::Number { current })?;
            Ok(compare_number(current, |value| value >= *threshold))
        }
        PreparedMatchOperator::Lt(threshold) => {
            hooks.visit(RouterWork::Number { current })?;
            Ok(compare_number(current, |value| value < *threshold))
        }
        PreparedMatchOperator::Lte(threshold) => {
            hooks.visit(RouterWork::Number { current })?;
            Ok(compare_number(current, |value| value <= *threshold))
        }
        PreparedMatchOperator::Re(regex) => match current.as_str() {
            Some(text) => hooks.regex_matches(regex, text),
            None => Ok(false),
        },
    }
}
