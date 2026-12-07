//! Hook contract tests. The finite test pool checks owner/control lifetimes;
//! these host regex probes are not evidence of a successful native worker.
use super::*;
use serde_json::json;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Debug)]
struct Charge {
    remaining: Rc<Cell<usize>>,
    bytes: usize,
}
impl Drop for Charge {
    fn drop(&mut self) {
        self.remaining.set(self.remaining.get() + self.bytes);
    }
}
#[derive(Debug, PartialEq)]
enum Control {
    Memory,
    Cancelled,
    ForeignPool,
}
struct Hooks {
    remaining: Rc<Cell<usize>>,
    cancel: bool,
    panic_rule: bool,
    regex_calls: usize,
    pointer_calls: usize,
    compare_calls: usize,
}
impl Hooks {
    fn new(bytes: usize) -> Self {
        Self {
            remaining: Rc::new(Cell::new(bytes)),
            cancel: false,
            panic_rule: false,
            regex_calls: 0,
            pointer_calls: 0,
            compare_calls: 0,
        }
    }
    fn charge(&self, bytes: usize) -> Result<Charge, Control> {
        let remaining = self
            .remaining
            .get()
            .checked_sub(bytes)
            .ok_or(Control::Memory)?;
        self.remaining.set(remaining);
        Ok(Charge {
            remaining: self.remaining.clone(),
            bytes,
        })
    }
}
impl PreparationHooks for Hooks {
    type Control = Control;
    type Charge = Charge;
    type Regex = regex::Regex;
    type RegexDiagnostic = regex::Error;
    fn admit_prepare(
        &mut self,
        _: &[ModuleSubscription],
        _: &str,
        layout: PrepareLayout,
    ) -> Result<Charge, Control> {
        assert_eq!(
            layout.subscription_size,
            size_of::<PreparedSubscription<regex::Regex>>()
        );
        assert_eq!(layout.regex_size, size_of::<regex::Regex>());
        self.charge(64)
    }
    fn check_prepared(&mut self, charge: &Charge) -> Result<(), Control> {
        if Rc::ptr_eq(&self.remaining, &charge.remaining) {
            Ok(())
        } else {
            Err(Control::ForeignPool)
        }
    }
    fn visit(&mut self, work: RouterWork<'_>) -> Result<(), Control> {
        if self.cancel {
            return Err(Control::Cancelled);
        }
        if matches!(work, RouterWork::Rule) && self.panic_rule {
            panic!("hook unwind");
        }
        if matches!(work, RouterWork::Compare { .. }) {
            self.compare_calls += 1;
        }
        Ok(())
    }
    fn prepare_regex(
        &mut self,
        pattern: &str,
    ) -> Result<regex::Regex, RegexPreparationFailure<Control, regex::Error>> {
        self.regex_calls += 1;
        regex::Regex::new(pattern).map_err(RegexPreparationFailure::Invalid)
    }
    fn admit_regex_diagnostic(&mut self, _: &str, _: &regex::Error) -> Result<Charge, Control> {
        self.charge(32)
    }
    fn regex_matches(&mut self, regex: &regex::Regex, text: &str) -> Result<bool, Control> {
        Ok(regex.is_match(text))
    }
    fn admit_pointer(&mut self, _: &str) -> Result<Charge, Control> {
        self.pointer_calls += 1;
        self.charge(8)
    }
}
fn subscription(filters: JsonValue) -> ModuleSubscription {
    ModuleSubscription {
        stage: Some(ModuleSubscriptionStage::PreAction),
        action_kinds: vec!["agent.*".into()],
        event_kinds: vec![],
        filters: Some(filters),
    }
}

#[test]
fn original_order_keeps_earlier_regex_error_before_later_shape_and_action() {
    let subscriptions = [subscription(json!({
        "event":[{"path":"/x","re":"["},{"path":"bad","eq":1}],
        "action":[{"path":"also bad","eq":1}]
    }))];
    let mut hooks = Hooks::new(96);
    let error = match prepare_subscriptions_with_hooks(&subscriptions, "m.order", &mut hooks) {
        Err(PrepareFailure::Domain(error)) => error,
        _ => panic!("expected first regex diagnostic"),
    };
    let invalid_pattern = String::from_utf8(vec![b'[']).unwrap();
    let detail = regex::Regex::new(&invalid_pattern).unwrap_err();
    assert_eq!(
        error.message(),
        format!("module m.order subscription filter regex invalid: {detail}")
    );
    assert_eq!(hooks.regex_calls, 1);
    assert_eq!(hooks.remaining.get(), 0);
    drop(hooks);
    let remaining = error._phase.remaining.clone();
    drop(error);
    assert_eq!(remaining.get(), 96);
}

#[test]
fn preparation_budget_rejects_before_regex_and_diagnostic_format_admission() {
    let subscriptions = [subscription(json!({"action":[{"path":"/x","re":"["}]}))];
    let mut hooks = Hooks::new(63);
    assert!(matches!(
        prepare_subscriptions_with_hooks(&subscriptions, "m", &mut hooks),
        Err(PrepareFailure::Control(Control::Memory))
    ));
    assert_eq!(hooks.regex_calls, 0);
    assert_eq!(hooks.remaining.get(), 63);
    let mut hooks = Hooks::new(95);
    assert!(matches!(
        prepare_subscriptions_with_hooks(&subscriptions, "m", &mut hooks),
        Err(PrepareFailure::Control(Control::Memory))
    ));
    assert_eq!(hooks.regex_calls, 1);
    assert_eq!(hooks.remaining.get(), 95);
}

#[test]
fn prepared_owner_outlives_source_and_hook_and_preserves_original_short_circuit() {
    let mut hooks = Hooks::new(80);
    let remaining = hooks.remaining.clone();
    let subscriptions = [subscription(json!({"action":{"all":[
        {"path":"/a~1b","eq":null}, {"path":"/number","gte":3}
    ],"any":[{"path":"/name","re":"^agent"},{"path":"/unused","eq":true}]}}))];
    let prepared = prepare_subscriptions_with_hooks(&subscriptions, "m", &mut hooks).unwrap();
    let value = json!({"a/b":null,"number":4,"name":"agent-1"});
    assert!(
        prepared_module_subscribes_to_action_with_hooks(
            &prepared,
            ModuleSubscriptionStage::PreAction,
            "agent.move",
            &value,
            &mut hooks
        )
        .unwrap()
    );
    assert_eq!(hooks.pointer_calls, 3);
    assert_eq!(hooks.compare_calls, 1);
    assert_eq!(
        remaining.get(),
        16,
        "pointer temporaries released after original pointer operation"
    );
    drop(subscriptions);
    drop(hooks);
    assert_eq!(prepared.len(), 1);
    assert!(!prepared.is_empty());
    drop(prepared);
    assert_eq!(remaining.get(), 80);
}

#[test]
fn cancellation_and_unwind_release_partial_preparation_and_match_temporaries() {
    let subscriptions = [subscription(json!({"action":[{"path":"/x","eq":1}]}))];
    let mut hooks = Hooks::new(72);
    hooks.cancel = true;
    assert!(matches!(
        prepare_subscriptions_with_hooks(&subscriptions, "m", &mut hooks),
        Err(PrepareFailure::Control(Control::Cancelled))
    ));
    assert_eq!(hooks.remaining.get(), 72);
    hooks.cancel = false;
    hooks.panic_rule = true;
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = prepare_subscriptions_with_hooks(&subscriptions, "m", &mut hooks);
        }))
        .is_err()
    );
    assert_eq!(hooks.remaining.get(), 72);
    hooks.panic_rule = false;
    let prepared = prepare_subscriptions_with_hooks(&subscriptions, "m", &mut hooks).unwrap();
    hooks.cancel = true;
    assert_eq!(
        prepared_module_subscribes_to_action_with_hooks(
            &prepared,
            ModuleSubscriptionStage::PreAction,
            "agent.move",
            &json!({"x":1}),
            &mut hooks
        ),
        Err(Control::Cancelled)
    );
    drop(prepared);
    assert_eq!(hooks.remaining.get(), 72);
}

#[test]
fn stage_error_precedes_parse_and_unmatched_action_rules_are_still_validated() {
    let bad_stage = ModuleSubscription {
        stage: Some(ModuleSubscriptionStage::PreAction),
        event_kinds: vec!["*".into()],
        action_kinds: vec![],
        filters: Some(json!({"unknown":true})),
    };
    let mut hooks = Hooks::new(64);
    let legacy = prepare_subscriptions(std::slice::from_ref(&bad_stage), "m.stage").unwrap_err();
    let error = match prepare_subscriptions_with_hooks(&[bad_stage], "m.stage", &mut hooks) {
        Err(PrepareFailure::Domain(error)) => error,
        _ => panic!("stage must fail"),
    };
    assert_eq!(error.message(), legacy);
    assert!(error.message().contains("event_kinds"));
    drop(error);
    let unmatched = subscription(json!({"action":[{"path":"invalid","eq":1}]}));
    let error = match prepare_subscriptions_with_hooks(&[unmatched], "m.unmatched", &mut hooks) {
        Err(PrepareFailure::Domain(error)) => error,
        _ => panic!("full prepare must validate even if no kind will match"),
    };
    assert_eq!(
        error.message(),
        "module m.unmatched subscription filter path must start with '/': invalid"
    );
    assert_eq!(hooks.regex_calls, 0);
    drop(error);
    assert_eq!(hooks.remaining.get(), 64);
}

#[test]
fn foreign_prepared_pool_is_rejected_before_matching_or_worker_work() {
    let subscriptions = [subscription(json!({"action":[{"path":"/x","re":"x"}]}))];
    let mut source = Hooks::new(72);
    let owner = prepare_subscriptions_with_hooks(&subscriptions, "m", &mut source).unwrap();
    let mut foreign = Hooks::new(72);
    foreign.cancel = true;
    assert_eq!(
        prepared_module_subscribes_to_action_with_hooks(
            &owner,
            ModuleSubscriptionStage::PreAction,
            "agent.move",
            &json!({"x":"x"}),
            &mut foreign
        ),
        Err(Control::ForeignPool),
        "pool check must precede even cancellation work"
    );
    assert_eq!(foreign.pointer_calls, 0);
    assert_eq!(foreign.regex_calls, 0);
    assert_eq!(foreign.remaining.get(), 72);
    assert_eq!(source.remaining.get(), 8);
    drop(owner);
    assert_eq!(source.remaining.get(), 72);
}
