//! Original subscription preparation and matching with allocation/work hooks.
//!
//! Hooks are an admission policy, not a source-qualification token. A paid caller
//! must use the source-derived preparation profile and retain its charge. The
//! legacy caller uses the same grammar and cache with no-op admission.
use super::*;
use std::convert::Infallible;
use std::fmt;

/// Actual target layout supplied before preparing any destination values.
#[derive(Debug, Clone, Copy)]
pub struct PrepareLayout {
    pub subscription_size: usize,
    pub subscription_align: usize,
    pub regex_size: usize,
    pub regex_align: usize,
}
impl PrepareLayout {
    fn of<R>() -> Self {
        Self {
            subscription_size: size_of::<PreparedSubscription<R>>(),
            subscription_align: align_of::<PreparedSubscription<R>>(),
            regex_size: size_of::<R>(),
            regex_align: align_of::<R>(),
        }
    }
}

/// Original operations, in original short-circuit order. The control bridge
/// charges the complete indicated text/JSON traversal before the operation.
#[derive(Debug, Clone, Copy)]
pub enum RouterWork<'a> {
    Subscription,
    Rule,
    Kind {
        pattern: &'a str,
        value: &'a str,
    },
    Pointer {
        path: &'a str,
        document: &'a JsonValue,
    },
    Compare {
        current: &'a JsonValue,
        expected: &'a JsonValue,
    },
    Number {
        current: &'a JsonValue,
    },
}

pub enum RegexPreparationFailure<C, D> {
    Control(C),
    Invalid(D),
}

/// Each method must finish its short control loan before entering a worker.
/// `admit_prepare` precedes all original derive parsing, cloning, collection,
/// and ordinary diagnostic formatting, including their temporary allocation
/// peaks. Regex handles and worker diagnostics retain their own source charges.
/// `admit_regex_diagnostic` additionally covers the original module-prefixed
/// formatting destination, before Display runs. No arbitrary Display source
/// qualification is conferred by this trait.
pub trait PreparationHooks {
    type Control;
    type Charge;
    type Regex;
    type RegexDiagnostic: fmt::Display;
    fn admit_prepare(
        &mut self,
        subscriptions: &[ModuleSubscription],
        module_id: &str,
        layout: PrepareLayout,
    ) -> Result<Self::Charge, Self::Control>;
    /// Reject a foreign pool before matching, work, or worker calls. This proves
    /// only the retained phase charge's pool, not source/actor qualification.
    fn check_prepared(&mut self, charge: &Self::Charge) -> Result<(), Self::Control>;
    fn visit(&mut self, work: RouterWork<'_>) -> Result<(), Self::Control>;
    fn prepare_regex(
        &mut self,
        pattern: &str,
    ) -> Result<Self::Regex, RegexPreparationFailure<Self::Control, Self::RegexDiagnostic>>;
    fn admit_regex_diagnostic(
        &mut self,
        module_id: &str,
        detail: &Self::RegexDiagnostic,
    ) -> Result<Self::Charge, Self::Control>;
    fn regex_matches(&mut self, regex: &Self::Regex, text: &str) -> Result<bool, Self::Control>;
    /// Covers Value::pointer's original token-replacement temporary strings.
    fn admit_pointer(&mut self, path: &str) -> Result<Self::Charge, Self::Control>;
}

/// Value is destroyed before the charge, including unwind and cancellation.
/// The conservative preparation phase charge is retained without post-adoption.
#[derive(Debug)]
pub struct OwnedPreparedSubscriptions<R, C> {
    value: Vec<PreparedSubscription<R>>,
    _charge: C,
}
impl<R, C> OwnedPreparedSubscriptions<R, C> {
    pub fn len(&self) -> usize {
        self.value.len()
    }
    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }
}

#[derive(Debug)]
pub struct OwnedRouterDiagnostic<C> {
    message: String,
    _phase: C,
    _format: Option<C>,
}
impl<C> OwnedRouterDiagnostic<C> {
    pub fn message(&self) -> &str {
        &self.message
    }
}
impl<C> fmt::Display for OwnedRouterDiagnostic<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
#[derive(Debug)]
pub enum PrepareFailure<E, C> {
    Control(E),
    Domain(OwnedRouterDiagnostic<C>),
}

enum CoreFailure<E, C> {
    Control(E),
    Domain { message: String, format: Option<C> },
}
impl<E, C> CoreFailure<E, C> {
    fn domain(message: String) -> Self {
        Self::Domain {
            message,
            format: None,
        }
    }
}

pub type PreparationResult<H> = Result<
    OwnedPreparedSubscriptions<<H as PreparationHooks>::Regex, <H as PreparationHooks>::Charge>,
    PrepareFailure<<H as PreparationHooks>::Control, <H as PreparationHooks>::Charge>,
>;
type CoreResult<H, T> = Result<
    T,
    CoreFailure<<H as PreparationHooks>::Control, <H as PreparationHooks>::Charge>,
>;

pub fn prepare_subscriptions_with_hooks<H: PreparationHooks>(
    subscriptions: &[ModuleSubscription],
    module_id: &str,
    hooks: &mut H,
) -> PreparationResult<H>
{
    let started = Instant::now();
    let charge = hooks
        .admit_prepare(subscriptions, module_id, PrepareLayout::of::<H::Regex>())
        .map_err(PrepareFailure::Control)?;
    let prepared = subscriptions
        .iter()
        .map(|subscription| prepare_subscription(subscription, module_id, hooks))
        .collect::<Result<Vec<_>, _>>();
    metrics::observe_wasm_router_prepare(elapsed_ms(started));
    match prepared {
        Ok(value) => Ok(OwnedPreparedSubscriptions {
            value,
            _charge: charge,
        }),
        Err(CoreFailure::Control(error)) => Err(PrepareFailure::Control(error)),
        Err(CoreFailure::Domain { message, format }) => {
            Err(PrepareFailure::Domain(OwnedRouterDiagnostic {
                message,
                _phase: charge,
                _format: format,
            }))
        }
    }
}

fn prepare_subscription<H: PreparationHooks>(
    subscription: &ModuleSubscription,
    module_id: &str,
    hooks: &mut H,
) -> CoreResult<H, PreparedSubscription<H::Regex>> {
    hooks
        .visit(RouterWork::Subscription)
        .map_err(CoreFailure::Control)?;
    validate_subscription_stage(subscription, module_id).map_err(CoreFailure::domain)?;
    let filters = prepare_filters(&subscription.filters, module_id, hooks)?;
    Ok(PreparedSubscription {
        resolved_stage: subscription.resolved_stage(),
        event_kinds: subscription.event_kinds.clone(),
        action_kinds: subscription.action_kinds.clone(),
        filters,
    })
}
fn prepare_filters<H: PreparationHooks>(
    filters: &Option<JsonValue>,
    module_id: &str,
    hooks: &mut H,
) -> CoreResult<H, Option<PreparedSubscriptionFilters<H::Regex>>> {
    let Some(filters_value) = filters else {
        return Ok(None);
    };
    if filters_value.is_null() {
        return Ok(None);
    }
    let parsed = parsed_subscription_filters(filters_value).map_err(|err| {
        CoreFailure::domain(format!(
            "module {module_id} subscription filters invalid: {err}"
        ))
    })?;
    let event = parsed
        .event
        .as_ref()
        .map(|rules| prepare_ruleset(rules, module_id, hooks))
        .transpose()?;
    let action = parsed
        .action
        .as_ref()
        .map(|rules| prepare_ruleset(rules, module_id, hooks))
        .transpose()?;
    Ok(Some(PreparedSubscriptionFilters { event, action }))
}
fn prepare_ruleset<H: PreparationHooks>(
    ruleset: &RuleSet,
    module_id: &str,
    hooks: &mut H,
) -> CoreResult<H, PreparedRuleSet<H::Regex>> {
    match ruleset {
        RuleSet::List(rules) => Ok(PreparedRuleSet::List(
            rules
                .iter()
                .map(|rule| prepare_rule(rule, module_id, hooks))
                .collect::<Result<_, _>>()?,
        )),
        RuleSet::Group(group) => Ok(PreparedRuleSet::Group(PreparedRuleGroup {
            all: group
                .all
                .iter()
                .map(|rule| prepare_rule(rule, module_id, hooks))
                .collect::<Result<_, _>>()?,
            any: group
                .any
                .iter()
                .map(|rule| prepare_rule(rule, module_id, hooks))
                .collect::<Result<_, _>>()?,
        })),
    }
}
fn prepare_rule<H: PreparationHooks>(
    rule: &MatchRule,
    module_id: &str,
    hooks: &mut H,
) -> CoreResult<H, PreparedMatchRule<H::Regex>> {
    hooks
        .visit(RouterWork::Rule)
        .map_err(CoreFailure::Control)?;
    validate_rule_shape(rule, module_id).map_err(CoreFailure::domain)?;
    let operator = if let Some(expected) = &rule.eq {
        PreparedMatchOperator::Eq(expected.clone())
    } else if let Some(expected) = &rule.ne {
        PreparedMatchOperator::Ne(expected.clone())
    } else if let Some(threshold) = rule.gt {
        PreparedMatchOperator::Gt(threshold)
    } else if let Some(threshold) = rule.gte {
        PreparedMatchOperator::Gte(threshold)
    } else if let Some(threshold) = rule.lt {
        PreparedMatchOperator::Lt(threshold)
    } else if let Some(threshold) = rule.lte {
        PreparedMatchOperator::Lte(threshold)
    } else if let Some(pattern) = &rule.re {
        let regex = match hooks.prepare_regex(pattern) {
            Ok(regex) => regex,
            Err(RegexPreparationFailure::Control(error)) => {
                return Err(CoreFailure::Control(error));
            }
            Err(RegexPreparationFailure::Invalid(detail)) => {
                let format = hooks
                    .admit_regex_diagnostic(module_id, &detail)
                    .map_err(CoreFailure::Control)?;
                let message =
                    format!("module {module_id} subscription filter regex invalid: {detail}");
                return Err(CoreFailure::Domain {
                    message,
                    format: Some(format),
                });
            }
        };
        PreparedMatchOperator::Re(regex)
    } else {
        return Err(CoreFailure::domain(format!(
            "module {module_id} subscription filter must specify exactly one operator"
        )));
    };
    Ok(PreparedMatchRule {
        path: rule.path.clone(),
        operator,
    })
}

mod matching;
use matching::{match_action, match_event};
pub use matching::{
    prepared_module_subscribes_to_action_with_hooks, prepared_module_subscribes_to_event_with_hooks,
};
mod legacy;
pub(super) use legacy::{match_legacy_action, match_legacy_event, prepare_legacy};

#[cfg(test)]
mod tests;
