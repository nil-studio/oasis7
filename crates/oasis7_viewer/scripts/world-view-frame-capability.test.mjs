import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import vm from 'node:vm';
import {
  calibrateFrameClockIntervals,
  evaluateVisibleFeedbackAck,
  installPassiveFrameAndFeedbackTraceScript,
  probeWorldFrameCapabilities,
  summarizeFrameEvents,
  withObservationCleanup,
} from './world-view-frame-capability.mjs';

const VALID_GLYPH_CALIBRATION = Object.freeze({
  passed: true,
  positiveControl: true,
  stabilityControlAA: true,
  transparentNegativeRejected: true,
  occludedNegativeRejected: true,
  candidateSource: '157336561ce79567c03777ac3fd633d4ded5e8a3',
});

const HASH_A = 'a'.repeat(64);
const HASH_B = 'b'.repeat(64);
const HASH_C = 'c'.repeat(64);

test('browser DrawFrame, ECS PostUpdate versions and duplicate screencast images cannot establish world presentation or a frame-budget pass', () => {
  const r = summarizeFrameEvents(
    [{ name: 'DrawFrame' }, { name: 'DrawFrame' }, { name: 'Screenshot' }, { name: 'Paint' }],
    {
      ecsObservations: [
        { status: 'observed', renderVersion: 10 },
        { status: 'observed', renderVersion: 10 },
        { status: 'observed', renderVersion: 11 },
      ],
      pageImages: { count: 7, uniqueImageDigests: 1 },
    },
  );
  assert.equal(r.eventCounts.DrawFrame, 2);
  assert.equal(r.screenshots, 1);
  assert.equal(r.ecsPostUpdateObservation.distinctObservedRenderVersions, 2);
  assert.equal(r.ecsPostUpdateObservation.renderVersionAdvances, 1);
  assert.equal(r.screencastImages.capturedFrames, 7);
  assert.equal(r.screencastImages.uniqueImageDigests, 1);
  assert.equal(r.screencastImages.reusedOrIdenticalFrames, 6);
  assert.equal(r.screencastImages.reusedOrUiRedrawExcludedFromWorldFps, true);
  assert.equal(r.worldPassSubmission, null);
  assert.equal(r.worldGpuCompletion, null);
  assert.equal(r.worldPresentedFrames, null);
  assert.equal(r.frameBudget, 'unknown');
  assert.equal(r.formalP6, false);
});

test('probe refuses unbounded duration or invalid short-probe declarations before connecting', async () => {
  for (const durationMs of [0, 999, 10001, NaN]) {
    await assert.rejects(probeWorldFrameCapabilities({ durationMs }), /1\.\.10 seconds/);
  }
  const noop = async () => {};
  await assert.rejects(
    probeWorldFrameCapabilities({
      durationMs: 2000,
      probes: [
        { kind: 'pan', execute: noop },
        { kind: 'zoom', execute: noop },
        { kind: 'feedback', execute: noop },
        { kind: 'pan', execute: noop },
      ],
    }),
    /at most 3 short probes/,
  );
  await assert.rejects(
    probeWorldFrameCapabilities({ durationMs: 2000, probes: [{ kind: 'reload', execute: noop }] }),
    /invalid short probe/,
  );
  await assert.rejects(
    probeWorldFrameCapabilities({ durationMs: 2000, action: noop, probes: [] }),
    /not both/,
  );
  await assert.rejects(
    probeWorldFrameCapabilities({ durationMs: 2000, plannedInputs: 'invalid' }),
    /plannedInputs must be an array or a function/,
  );
});

test('cleanup failure does not mask the original observation error', async () => {
  const original = Error('action failed');
  const report = {};
  await assert.rejects(
    withObservationCleanup(
      async () => {
        throw original;
      },
      async () => {
        throw Error('stop failed');
      },
      report,
    ),
    e => e === original,
  );
  assert.deepEqual(report.cleanupErrors, ['Error: stop failed']);
  await assert.rejects(
    withObservationCleanup(
      async () => true,
      async () => {
        throw Error('stop failed');
      },
      {},
    ),
    /stop failed/,
  );
});

test('outer report-write failure preserves body error and exposes the failed cleanup', async () => {
  const original = Error('capture failed');
  const report = {};
  await assert.rejects(
    withObservationCleanup(
      async () => {
        throw original;
      },
      async () => {
        throw Error('ENOSPC report write');
      },
      report,
    ),
    e => e === original && e.observationCleanupErrors[0] === 'Error: ENOSPC report write',
  );
});

test('all thrown values remain failures, including falsy JavaScript rejection values', async () => {
  for (const value of [null, undefined, 0, '', false]) {
    let rejected = false;
    try {
      await withObservationCleanup(
        async () => {
          throw value;
        },
        async () => {},
        {},
      );
    } catch (actual) {
      rejected = true;
      assert.equal(actual, value);
    }
    assert(rejected);
  }
});

test('ordered cleanup always reaches report writing after close failure and keeps falsy body error', async () => {
  const calls = [];
  const report = {};
  let rejected = false;
  try {
    await withObservationCleanup(
      async () => {
        throw 0;
      },
      [
        () => {
          calls.push('close');
          throw Error('close failed');
        },
        () => calls.push('dispose'),
        () => {
          calls.push('write');
          throw Error('write failed');
        },
      ],
      report,
    );
  } catch (actual) {
    rejected = true;
    assert.equal(actual, 0);
  }
  assert(rejected);
  assert.deepEqual(calls, ['close', 'dispose', 'write']);
  assert.deepEqual(report.cleanupErrors, ['Error: close failed', 'Error: write failed']);
});

test('without body failure the first cleanup error wins and remaining cleanup still runs', async () => {
  const first = Error('first');
  const calls = [];
  const report = {};
  await assert.rejects(
    withObservationCleanup(
      async () => true,
      [
        () => {
          throw first;
        },
        () => calls.push('written'),
      ],
      report,
    ),
    e => e === first,
  );
  assert.deepEqual(calls, ['written']);
});

test('calibrateFrameClockIntervals propagates round-trip clock uncertainty and flags missing, non-monotonic, out-of-window, or changed-origin clocks', () => {
  const before = { origin: 1_700_000_000_000, now: 100, wall: 1_700_000_000_101, hostSendWallMs: 1_700_000_000_098, hostReceiveWallMs: 1_700_000_000_104 };
  const after = { origin: 1_700_000_000_000, now: 1100, wall: 1_700_000_001_102, hostSendWallMs: 1_700_000_001_099, hostReceiveWallMs: 1_700_000_001_106 };
  const calibrated = calibrateFrameClockIntervals({
    before,
    after,
    frames: [
      { index: 1, imageSha256: HASH_A, metadata: { timestamp: 1_700_000_000.25 }, receivedWall: 1_700_000_000_260 },
      { index: 2, imageSha256: HASH_B, metadata: {}, receivedWall: 1_700_000_000_300 },
      { index: 3, imageSha256: HASH_B, metadata: { timestamp: 1_700_000_000.20 }, receivedWall: 1_700_000_000_350 },
      { index: 4, imageSha256: HASH_C, metadata: { timestamp: 1_700_000_099.0 }, receivedWall: 1_700_000_000_400 },
    ],
  });
  assert.equal(calibrated.status, 'calibrated');
  assert.deepEqual(calibrated.originEpochIntervalMs, [1_699_999_999_998, 1_700_000_000_006]);
  assert.equal(calibrated.uncertaintyMs, 8);
  assert.equal(calibrated.frames[0].clockStatus, 'calibrated_interval');
  assert.deepEqual(calibrated.frames[0].perfIntervalMs, [244, 252]);
  assert.equal(calibrated.frames[1].clockStatus, 'unknown_missing_swap_timestamp');
  assert.equal(calibrated.frames[1].perfIntervalMs, null);
  assert.equal(calibrated.frames[2].clockStatus, 'unknown_non_monotonic_swap_timestamp');
  assert.equal(calibrated.frames[2].perfIntervalMs, null);
  assert.equal(calibrated.frames[3].clockStatus, 'unknown_out_of_window_swap_timestamp');
  assert.equal(calibrated.frames[3].perfIntervalMs, null);

  const originChanged = calibrateFrameClockIntervals({
    before,
    after: { ...after, origin: before.origin + 500 },
    frames: [{ index: 1, imageSha256: HASH_A, metadata: { timestamp: 1_700_000_000.25 } }],
  });
  assert.equal(originChanged.status, 'unknown_time_origin_changed');
  assert.equal(originChanged.frames[0].clockStatus, 'unknown_time_origin_changed');
});

test('evaluateVisibleFeedbackAck scores matched selected, pending and rejection ACKs separately without inflating sparse lower bounds or touching strictSelected', () => {
  const strictSelected = { dom: 'unknown', paint: 'unknown', targetNullUnknowns: 2 };
  const result = evaluateVisibleFeedbackAck({
    candidateSource: VALID_GLYPH_CALIBRATION.candidateSource,
    glyphCalibration: VALID_GLYPH_CALIBRATION,
    strictSelectedSummary: strictSelected,
    plannedInputs: [
      {
        index: 0,
        delivered: true,
        trusted: true,
        startTime: 100,
        timeOrigin: 5000,
        expectedRef: { kind: 'agent', id: 'A' },
        actualRef: { kind: 'agent', id: 'A' },
        expectedWorldId: 'world-1',
        expectedScopeGeneration: 1,
        preInputImageSha256: HASH_A,
      },
      {
        index: 1,
        delivered: true,
        trusted: true,
        startTime: 300,
        timeOrigin: 5000,
        expectedRef: { kind: 'agent', id: 'B' },
        actualRef: { kind: 'agent', id: 'B' },
        expectedWorldId: 'world-1',
        expectedScopeGeneration: 1,
        preInputImageSha256: HASH_B,
      },
      {
        index: 2,
        delivered: true,
        trusted: true,
        startTime: 500,
        timeOrigin: 5000,
        expectedRef: { kind: 'agent', id: 'C' },
        actualRef: { kind: 'agent', id: 'C' },
        expectedWorldId: 'world-1',
        expectedScopeGeneration: 1,
        preInputImageSha256: HASH_C,
      },
    ],
    feedbackTrace: {
      timeOrigin: 5000,
      endTime: 900,
      overflow: false,
      transitions: [
        { time: 50, present: false },
        {
          time: 112,
          present: true,
          intentGeneration: 1,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'A' },
          phase: 'selected',
          visibleText: 'Selected: Agent A',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
        {
          time: 315,
          present: true,
          intentGeneration: 2,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'B' },
          phase: 'pending',
          visibleText: 'Checking the selected object…',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
        {
          time: 518,
          present: true,
          intentGeneration: 3,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'C' },
          phase: 'unavailable',
          visibleText: 'This object could not be confirmed. Select again.',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
      ],
    },
    calibratedFrames: [
      // Sparse frame arrives 60ms after DOM commit; lower bound stays at DOM commit (12ms), not 72ms.
      { index: 1, clockStatus: 'calibrated_interval', perfIntervalMs: [172, 180], imageSha256: HASH_B },
      { index: 2, clockStatus: 'calibrated_interval', perfIntervalMs: [340, 348], imageSha256: HASH_C },
      { index: 3, clockStatus: 'calibrated_interval', perfIntervalMs: [550, 560], imageSha256: HASH_A },
    ],
  });

  assert.equal(result.budget100ms, 'within_100ms');
  assert.equal(result.formalP6, false);
  assert.equal(result.matchedVisibleAck, 3);
  assert.equal(result.unknownVisibleAck, 0);
  assert.deepEqual(result.rows[0].visibleAckIntervalMs, [12, 80]);
  assert.equal(result.rows[0].ackStatus, 'observed_visible_selected_ack');
  assert.deepEqual(result.rows[1].visibleAckIntervalMs, [15, 48]);
  assert.equal(result.rows[1].ackStatus, 'observed_visible_pending_ack');
  assert.deepEqual(result.rows[2].visibleAckIntervalMs, [18, 60]);
  assert.equal(result.rows[2].ackStatus, 'observed_visible_rejection_ack');
  assert.equal(result.rows[2].feedbackKind, 'rejection_or_unavailable');
  assert.deepEqual(result.phaseCounts, { pending: 1, selected: 1, unavailable: 1 });
  assert.deepEqual(result.columns.strictSelected, strictSelected);
});

test('evaluateVisibleFeedbackAck enforces negative controls: invisible pending token update, idempotent re-click, cross-intent/scope frame borrowing, occlusion, uncalibrated glyphs, and unchanged image hash', () => {
  const mkInput = (index, startTime, id, extra = {}) => ({
    index,
    delivered: true,
    trusted: true,
    startTime,
    timeOrigin: 9000,
    expectedRef: { kind: 'agent', id },
    actualRef: { kind: 'agent', id },
    expectedWorldId: 'world-1',
    expectedScopeGeneration: 1,
    ...extra,
  });

  const res = evaluateVisibleFeedbackAck({
    glyphCalibration: VALID_GLYPH_CALIBRATION,
    candidateSource: VALID_GLYPH_CALIBRATION.candidateSource,
    plannedInputs: [
      mkInput(0, 100, 'A'),
      mkInput(1, 200, 'B'), // consecutive pending with identical text -> invisible metadata-only change
      mkInput(2, 300, 'C'), // selected, then clicked again at 400 -> idempotent already selected
      mkInput(3, 400, 'C'),
      mkInput(4, 500, 'D'), // replaced at 525 before frame [520, 530] completes -> cannot borrow frame across intent
      mkInput(5, 600, 'E'), // occluded HUD -> not visibly exposed
      mkInput(6, 700, 'F', { preInputImageSha256: HASH_B }), // frame image SHA unchanged from pre-input
      mkInput(7, 800, 'G', { actualRef: { kind: 'agent', id: 'WRONG' } }), // wrong target
      mkInput(8, 850, 'H', { trusted: false }), // untrusted input
    ],
    feedbackTrace: {
      timeOrigin: 9000,
      endTime: 1000,
      overflow: false,
      transitions: [
        {
          time: 110,
          present: true,
          intentGeneration: 1,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'A' },
          phase: 'pending',
          visibleText: 'Checking the selected object…',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
        {
          time: 210,
          present: true,
          intentGeneration: 2,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'B' },
          phase: 'pending',
          visibleText: 'Checking the selected object…',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
        {
          time: 310,
          present: true,
          intentGeneration: 3,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'C' },
          phase: 'selected',
          visibleText: 'Selected: C',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
        {
          time: 510,
          present: true,
          intentGeneration: 4,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'D' },
          phase: 'pending',
          visibleText: 'Checking the selected object…',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
        {
          time: 525,
          present: true,
          intentGeneration: 4,
          scopeGeneration: 2, // scope invalidated before frame upper bound 530
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'D' },
          phase: 'unavailable',
          visibleText: 'This object could not be confirmed. Select again.',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
        {
          time: 610,
          present: true,
          intentGeneration: 5,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'E' },
          phase: 'selected',
          visibleText: 'Selected: E',
          layoutVisible: true,
          inViewport: true,
          unobscured: false,
        },
        {
          time: 710,
          present: true,
          intentGeneration: 6,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'F' },
          phase: 'selected',
          visibleText: 'Selected: F',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
      ],
    },
    calibratedFrames: [
      { index: 1, clockStatus: 'calibrated_interval', perfIntervalMs: [120, 130], imageSha256: HASH_A },
      { index: 2, clockStatus: 'calibrated_interval', perfIntervalMs: [220, 230], imageSha256: HASH_B },
      { index: 3, clockStatus: 'calibrated_interval', perfIntervalMs: [320, 330], imageSha256: HASH_C },
      { index: 4, clockStatus: 'calibrated_interval', perfIntervalMs: [520, 530], imageSha256: HASH_A },
      { index: 5, clockStatus: 'calibrated_interval', perfIntervalMs: [620, 630], imageSha256: HASH_C },
      { index: 6, clockStatus: 'calibrated_interval', perfIntervalMs: [720, 730], imageSha256: HASH_B },
    ],
  });

  assert.equal(res.rows.length, 9);
  assert.equal(res.rows[0].ackStatus, 'observed_visible_pending_ack');
  assert.equal(res.rows[1].domAcceptedMs, 10);
  assert.equal(res.rows[1].visibleAckIntervalMs, null);
  assert.equal(res.rows[1].ackStatus, 'unknown_invisible_metadata_only_change');
  assert.equal(res.rows[2].ackStatus, 'observed_visible_selected_ack');
  assert.equal(res.rows[3].domAcceptedMs, null);
  assert.equal(res.rows[3].visibleAckIntervalMs, null);
  assert.equal(res.rows[3].ackStatus, 'unknown_idempotent_already_selected');
  assert.equal(res.rows[4].ackStatus, 'unknown_no_calibrated_frame_in_intent_window');
  assert.equal(res.rows[5].ackStatus, 'unknown_feedback_not_visibly_exposed');
  assert.equal(res.rows[6].ackStatus, 'unknown_frame_unchanged_from_baseline');
  assert.equal(res.rows[7].ackStatus, 'unknown_wrong_target');
  assert.equal(res.rows[8].ackStatus, 'unknown_undelivered_or_untrusted_input');
  assert.equal(res.budget100ms, 'unknown');

  const uncalibrated = evaluateVisibleFeedbackAck({
    glyphCalibration: { ...VALID_GLYPH_CALIBRATION, occludedNegativeRejected: false },
    plannedInputs: [mkInput(0, 100, 'A')],
    feedbackTrace: {
      timeOrigin: 9000,
      endTime: 300,
      overflow: false,
      transitions: [
        {
          time: 110,
          present: true,
          intentGeneration: 1,
          scopeGeneration: 1,
          worldId: 'world-1',
          ref: { kind: 'agent', id: 'A' },
          phase: 'selected',
          visibleText: 'Selected: A',
          layoutVisible: true,
          inViewport: true,
          unobscured: true,
        },
      ],
    },
    calibratedFrames: [{ index: 1, clockStatus: 'calibrated_interval', perfIntervalMs: [120, 130], imageSha256: HASH_A }],
  });
  assert.equal(uncalibrated.rows[0].ackStatus, 'unknown_uncalibrated_glyph_visibility');
});

test('evaluateVisibleFeedbackAck detects straddling 100ms intervals, confirmed P95 > 100ms, continuous >1000ms unresponsive streaks, missing intent tokens, and trace overflow', () => {
  assert.throws(
    () => evaluateVisibleFeedbackAck({ plannedInputs: [], feedbackTrace: { overflow: true } }),
    /trace overflow/,
  );

  const mkSingle = (domTime, frameInterval, endTime = 500) =>
    evaluateVisibleFeedbackAck({
      glyphCalibration: VALID_GLYPH_CALIBRATION,
      plannedInputs: [
        {
          index: 0,
          delivered: true,
          trusted: true,
          startTime: 100,
          timeOrigin: 1000,
          expectedRef: { kind: 'agent', id: 'A' },
          actualRef: { kind: 'agent', id: 'A' },
          expectedWorldId: 'W',
          expectedScopeGeneration: 1,
        },
      ],
      feedbackTrace: {
        timeOrigin: 1000,
        endTime,
        overflow: false,
        transitions: [
          {
            time: domTime,
            present: true,
            intentGeneration: 1,
            scopeGeneration: 1,
            worldId: 'W',
            ref: { kind: 'agent', id: 'A' },
            phase: 'selected',
            visibleText: 'Selected: A',
            layoutVisible: true,
            inViewport: true,
            unobscured: true,
          },
        ],
      },
      calibratedFrames: [{ index: 1, clockStatus: 'calibrated_interval', perfIntervalMs: frameInterval, imageSha256: HASH_A }],
    });

  assert.equal(mkSingle(180, [190, 205]).budget100ms, 'interval_straddles_100ms');
  assert.equal(mkSingle(215, [220, 230]).budget100ms, 'confirmed_over_100ms');

  const unattributed = evaluateVisibleFeedbackAck({
    glyphCalibration: VALID_GLYPH_CALIBRATION,
    plannedInputs: [
      {
        index: 0,
        delivered: true,
        trusted: true,
        startTime: 10,
        timeOrigin: 1000,
        expectedRef: { kind: 'agent', id: 'A' },
        actualRef: { kind: 'agent', id: 'A' },
        expectedWorldId: 'W',
        expectedScopeGeneration: 1,
      },
    ],
    feedbackTrace: {
      timeOrigin: 1000,
      endTime: 200,
      overflow: false,
      transitions: [{ time: 20, present: true, intentGeneration: null, visibleText: 'Checking…' }],
    },
    calibratedFrames: [],
  });
  assert.equal(unattributed.rows[0].ackStatus, 'unknown_missing_intent_correlation');

  const streak = evaluateVisibleFeedbackAck({
    glyphCalibration: VALID_GLYPH_CALIBRATION,
    plannedInputs: [
      {
        index: 0,
        delivered: true,
        trusted: true,
        startTime: 100,
        timeOrigin: 1000,
        expectedRef: { kind: 'agent', id: 'A' },
        actualRef: { kind: 'agent', id: 'A' },
        expectedWorldId: 'W',
        expectedScopeGeneration: 1,
      },
      {
        index: 1,
        delivered: true,
        trusted: true,
        startTime: 700,
        timeOrigin: 1000,
        expectedRef: { kind: 'agent', id: 'B' },
        actualRef: { kind: 'agent', id: 'B' },
        expectedWorldId: 'W',
        expectedScopeGeneration: 1,
      },
    ],
    feedbackTrace: { timeOrigin: 1000, endTime: 1300, overflow: false, transitions: [] },
    calibratedFrames: [],
  });
  assert.equal(streak.confirmedUnresponsive1s, true);
  assert.equal(streak.maxConfirmedUnresponsiveStreakMs, 1200);
  assert.equal(streak.budget100ms, 'confirmed_unresponsive_over_1000ms');
});

test('installPassiveFrameAndFeedbackTraceScript records HUD intent transitions, trusted inputs and cleans up listeners', () => {
  let now = 50;
  let observerCallback = null;
  let disconnected = false;
  const listeners = new Map();
  let hud = null;
  const context = vm.createContext({
    window: {
      __QA_READ_METRICS__: () => ({ status: 'observed', render_version: 4, source_cut: 'cut-1' }),
    },
    performance: { timeOrigin: 12345, now: () => now },
    innerWidth: 1280,
    innerHeight: 720,
    getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }),
    MutationObserver: class {
      constructor(cb) {
        observerCallback = cb;
      }
      observe() {}
      disconnect() {
        disconnected = true;
      }
    },
    document: {
      body: {},
      querySelector: sel => (sel === '.pixel-world-canvas__selection' ? hud : null),
      elementFromPoint: () => hud,
      addEventListener: (type, fn) => listeners.set(type, fn),
      removeEventListener: type => listeners.delete(type),
    },
  });
  context.window.document = context.document;
  vm.runInContext(installPassiveFrameAndFeedbackTraceScript, context);

  now = 100;
  listeners.get('keydown')({
    type: 'keydown',
    key: 'Enter',
    isTrusted: true,
    timeStamp: 100,
    target: { closest: () => ({ dataset: { agentId: 'qa-agent-0007' } }) },
  });

  now = 114;
  hud = {
    isConnected: true,
    nodeType: 1,
    parentElement: null,
    dataset: {
      worldFeedbackIntent: '1',
      worldFeedbackKind: 'agent',
      worldFeedbackId: 'qa-agent-0007',
      worldFeedbackWorld: 'world-alpha',
      worldFeedbackScope: '3',
      worldFeedbackPhase: 'pending',
    },
    textContent: 'Checking the selected object…',
    contains: node => node === hud,
    querySelector: () => null,
    getBoundingClientRect: () => ({ left: 20, top: 20, right: 220, bottom: 56, width: 200, height: 36 }),
  };
  observerCallback();

  now = 240;
  const finished = JSON.parse(JSON.stringify(context.window.__VIEWER_FRAME_ACK_TRACE__.finish()));
  assert.equal(disconnected, true);
  assert.equal(listeners.size, 0);
  assert.equal(context.window.__VIEWER_FRAME_ACK_TRACE__, undefined);
  assert.equal(finished.inputs.length, 1);
  assert.deepEqual(finished.inputs[0].actualRef, { kind: 'agent', id: 'qa-agent-0007' });
  assert.equal(finished.transitions.length, 2);
  assert.equal(finished.transitions[1].intentGeneration, 1);
  assert.equal(finished.transitions[1].scopeGeneration, 3);
  assert.equal(finished.transitions[1].phase, 'pending');
});

test('probeWorldFrameCapabilities runs bounded probes over owned page-target CDP without global Tracing.start and correlates frame images to visible ACK', async () => {
  const originalWs = globalThis.WebSocket;
  const out = mkdtempSync(join(tmpdir(), 'oasis7-frame-cap-5616-'));
  const sentMethods = [];
  const originEpochMs = Date.now() - 100;
  const frame1Bytes = Buffer.from('jpeg-baseline-frame-1');
  const frame2Bytes = Buffer.from('jpeg-feedback-frame-2');
  const frame1Sha = createHash('sha256').update(frame1Bytes).digest('hex');
  const frame2Sha = createHash('sha256').update(frame2Bytes).digest('hex');
  let socket;
  let screencastBaseNow = 0;

  globalThis.WebSocket = class extends EventTarget {
    constructor() {
      super();
      socket = this;
      queueMicrotask(() => this.dispatchEvent(new Event('open')));
    }
    send(raw) {
      const msg = JSON.parse(raw);
      sentMethods.push(msg.method);
      let result = {};
      if (msg.method === 'Target.getTargets') {
        result = { targetInfos: [{ type: 'page', url: 'http://density-qa.localhost/', targetId: 'page-1' }] };
      } else if (msg.method === 'Target.attachToTarget') {
        result = { sessionId: 'sess-1' };
      } else if (msg.method === 'Browser.getVersion') {
        result = { product: 'HeadlessChrome/134.0' };
      } else if (msg.method === 'Tracing.getCategories') {
        result = { categories: ['blink', 'cc', 'gpu'] };
      } else if (msg.method === 'Runtime.evaluate') {
        const expr = msg.params.expression;
        const pageNow = Date.now() - originEpochMs;
        if (expr.includes('performance.mark')) {
          result = { result: { value: { now: pageNow, origin: originEpochMs, wall: originEpochMs + pageNow } } };
        } else if (expr.includes('__VIEWER_FRAME_ACK_TRACE__?.finish')) {
          result = {
            result: {
              value: {
                timeOrigin: originEpochMs,
                startedAt: screencastBaseNow - 5,
                endTime: Math.max(pageNow, screencastBaseNow + 200),
                overflow: false,
                inputs: [
                  {
                    type: 'keydown',
                    trusted: true,
                    startTime: screencastBaseNow + 20,
                    timeOrigin: originEpochMs,
                    actualRef: { kind: 'agent', id: 'qa-agent-0001' },
                  },
                ],
                transitions: [
                  { time: screencastBaseNow - 5, present: false },
                  {
                    time: screencastBaseNow + 32,
                    present: true,
                    intentGeneration: 1,
                    scopeGeneration: 1,
                    worldId: 'world-qa',
                    ref: { kind: 'agent', id: 'qa-agent-0001' },
                    phase: 'selected',
                    visibleText: 'Selected: qa-agent-0001',
                    layoutVisible: true,
                    inViewport: true,
                    unobscured: true,
                  },
                ],
                ecsObservations: [{ time: screencastBaseNow + 32, status: 'observed', renderVersion: 3, sourceCut: 'cut-1' }],
              },
            },
          };
        } else {
          result = { result: { value: { timeOrigin: originEpochMs, startedAt: pageNow } } };
        }
      } else if (msg.method === 'Page.startScreencast') {
        screencastBaseNow = Date.now() - originEpochMs;
        queueMicrotask(() => {
          this.dispatchEvent(
            new MessageEvent('message', {
              data: JSON.stringify({
                sessionId: 'sess-1',
                method: 'Page.screencastFrame',
                params: {
                  data: frame1Bytes.toString('base64'),
                  sessionId: 1,
                  metadata: { timestamp: (originEpochMs + screencastBaseNow + 5) / 1000 },
                },
              }),
            }),
          );
          setTimeout(() => {
            this.dispatchEvent(
              new MessageEvent('message', {
                data: JSON.stringify({
                  sessionId: 'sess-1',
                  method: 'Page.screencastFrame',
                  params: {
                    data: frame2Bytes.toString('base64'),
                    sessionId: 2,
                    metadata: { timestamp: (originEpochMs + screencastBaseNow + 65) / 1000 },
                  },
                }),
              }),
            );
          }, 75);
        });
      }
      queueMicrotask(() =>
        this.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ id: msg.id, result }) })),
      );
    }
    close() {
      this.closed = true;
    }
  };

  try {
    let observedBaselineSha = null;
    const report = await probeWorldFrameCapabilities({
      run: async args => {
        if (args[2] === 'cdp-url') return JSON.stringify({ data: { cdpUrl: 'ws://127.0.0.1:9222/devtools/browser/1' } });
        if (args[0] === 'wait') await new Promise(r => setTimeout(r, 110));
        return '';
      },
      evaluate: async () => 'http://density-qa.localhost/',
      out,
      durationMs: 1000,
      glyphCalibration: VALID_GLYPH_CALIBRATION,
      probes: [
        { id: 'pan-short', kind: 'pan', execute: async () => {} },
        {
          id: 'select-short',
          kind: 'feedback',
          execute: async ({ latestImageSha256 }) => {
            await new Promise(r => setTimeout(r, 5));
            observedBaselineSha = latestImageSha256() || frame1Sha;
          },
        },
      ],
      plannedInputs: ({ feedbackTrace }) => [
        {
          index: 0,
          delivered: true,
          trusted: true,
          startTime: feedbackTrace.inputs[0].startTime,
          timeOrigin: feedbackTrace.timeOrigin,
          expectedRef: { kind: 'agent', id: 'qa-agent-0001' },
          actualRef: feedbackTrace.inputs[0].actualRef,
          expectedWorldId: 'world-qa',
          expectedScopeGeneration: 1,
          preInputImageSha256: observedBaselineSha,
        },
      ],
    });

    assert(!sentMethods.includes('Tracing.start'));
    assert(socket.closed);
    assert.equal(report.status, 'page_image_capability_only');
    assert.equal(report.formalP6, false);
    assert.equal(report.pageImages.count, 2);
    assert.equal(report.pageImages.uniqueImageDigests, 2);
    assert.equal(report.clockCalibration.status, 'calibrated');
    assert.equal(report.visibleFeedbackAck.matchedVisibleAck, 1);
    assert.equal(report.visibleFeedbackAck.rows[0].matchedFrameSha256, frame2Sha);
    assert.equal(report.visibleFeedbackAck.rows[0].ackStatus, 'observed_visible_selected_ack');
    assert.equal(report.visibleFeedbackAck.budget100ms, 'within_100ms');

    const persisted = JSON.parse(readFileSync(join(out, 'frame-capability.json'), 'utf8'));
    assert.equal(persisted.visibleFeedbackAck.matchedVisibleAck, 1);
    const metaLines = readFileSync(join(out, 'page-frame-metadata.jsonl'), 'utf8').trim().split('\n').map(JSON.parse);
    assert.equal(metaLines.length, 2);
    assert.equal(metaLines[0].imageSha256, frame1Sha);
    assert.equal(metaLines[1].imageSha256, frame2Sha);
  } finally {
    globalThis.WebSocket = originalWs;
    rmSync(out, { recursive: true, force: true });
  }
});
