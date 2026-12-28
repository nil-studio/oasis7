# Agent harness

The portable actor, TurnEngine, continuation and provider APIs are available
with or without default features. Native builds enable `native-task-sdk` by
default. This exposes `NativeTaskRunner` and `SdkNativeTaskHost` and uses the
same signed HTTP SDK as the ordinary CLI. Enabling the feature does not start
a task or select a model. WebAssembly builds exclude the native tools.

Consumers that only need portable APIs can set `default-features = false`
on the harness dependency. If you previously disabled defaults and use native
tasks, add `features = ["native-task-sdk"]` to that dependency. Cargo can
unify features across consumers, so check the specific production target
when validating the minimal dependency graph.

The current delivery prioritizes external Agent clients, including Codex. The
built-in industry profile remains explicitly opt-in. Per the operator decision
on 2026-10-15, real-model play and further built-in entrypoint refinement are
deferred TODOs; no paid inference was started. This does not establish complete
built-in capability migration or real-Runtime acceptance.

The native runner reads the full authorized task goal, constraints, observation
and capability catalog. It accepts strict observation, quote, move, transfer,
built-in build/schedule, bounded world-progress wait and abort tools. Unknown tools and authority arguments
fail explicitly. Module execution, legacy chat, private memory and continuation
are still served by their existing consumers and are not advertised by this
profile. It is not full built-in capability parity.

Each run has an immutable ID/configuration/task-fence binding and explicit model
call limit. Encrypted, locked budget reservations commit before each physical
model call and survive process restart. A failed, unknown or interrupted call
still consumes its reservation. Increasing the same run's limit or changing its
configuration fails closed; intentionally starting another run needs a new ID
and a new operator-authorized budget. Local storage is not an anti-rollback
hardware boundary.

A bounded worker runs model inference while the runner independently polls
authenticated task control. Stop, changed goal/epoch, expiry and timeout discard
late model output. This does not claim upstream cancellation or refunded usage.
Original operation IDs, signatures and cached results are recovered before new
contexts; unknown originals stop progress instead of acquiring replacement IDs.
World progress and authoritative admission remain with the Runtime.

The Launcher has retired hosted model execution. It can still list, stop
and forget old connections. It no longer supplies a session model provider
to the runner. Browser BYOK uses a direct browser connection. Model access
alone grants no task authority. The simulator continues to use its own
[model provider](../oasis7_model_provider/README.md).

The deterministic fake-host/provider tests and real HTTP conformance fixture
exercise protocol behavior. Initial shared-client harness routing landed under
[#4726](https://github.com/nil-studio/oasis7/issues/4726); scripted tests still
do not replace authorized real-model play, full legacy capability migration,
performance comparison, or deployment evidence.
