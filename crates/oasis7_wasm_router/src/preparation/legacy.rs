use super::*;

struct LegacyHooks;
impl PreparationHooks for LegacyHooks {
    type Control = Infallible;
    type Charge = ();
    type Regex = Arc<regex::Regex>;
    type RegexDiagnostic = regex::Error;
    fn admit_prepare(
        &mut self,
        _: &[ModuleSubscription],
        _: &str,
        _: PrepareLayout,
    ) -> Result<(), Infallible> {
        Ok(())
    }
    fn check_prepared(&mut self, _: &()) -> Result<(), Infallible> {
        Ok(())
    }
    fn visit(&mut self, _: RouterWork<'_>) -> Result<(), Infallible> {
        Ok(())
    }
    fn prepare_regex(
        &mut self,
        pattern: &str,
    ) -> Result<Self::Regex, RegexPreparationFailure<Infallible, regex::Error>> {
        cached_regex(pattern).map_err(RegexPreparationFailure::Invalid)
    }
    fn admit_regex_diagnostic(&mut self, _: &str, _: &regex::Error) -> Result<(), Infallible> {
        Ok(())
    }
    fn regex_matches(&mut self, regex: &Self::Regex, text: &str) -> Result<bool, Infallible> {
        Ok(regex.is_match(text))
    }
    fn admit_pointer(&mut self, _: &str) -> Result<(), Infallible> {
        Ok(())
    }
}
pub(crate) fn prepare_legacy(
    subscriptions: &[ModuleSubscription],
    module_id: &str,
) -> Result<Vec<PreparedSubscription>, String> {
    match prepare_subscriptions_with_hooks(subscriptions, module_id, &mut LegacyHooks) {
        Ok(owner) => Ok(owner.value),
        Err(PrepareFailure::Domain(error)) => Err(error.message),
        Err(PrepareFailure::Control(impossible)) => match impossible {},
    }
}
pub(crate) fn match_legacy_action(
    subscriptions: &[PreparedSubscription],
    stage: ModuleSubscriptionStage,
    kind: &str,
    value: &JsonValue,
) -> bool {
    match match_action(subscriptions, stage, kind, value, &mut LegacyHooks) {
        Ok(value) => value,
        Err(impossible) => match impossible {},
    }
}
pub(crate) fn match_legacy_event(
    subscriptions: &[PreparedSubscription],
    kind: &str,
    value: &JsonValue,
) -> bool {
    match match_event(subscriptions, kind, value, &mut LegacyHooks) {
        Ok(value) => value,
        Err(impossible) => match impossible {},
    }
}
