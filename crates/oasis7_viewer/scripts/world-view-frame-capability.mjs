import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createOwnedCdpSession } from './viewer-owned-cdp-session.mjs';

const MAX_PROBES_PER_ROUND = 3;
const MAX_SCREENCAST_FRAMES = 600;
const MAX_SCREENCAST_BYTES = 64 * 1024 * 1024;
const ALLOWED_FEEDBACK_PHASES = new Set(['pending', 'selected', 'unavailable']);
const ALLOWED_PROBE_KINDS = new Set(['pan', 'zoom', 'feedback']);

const sha256Hex = buffer => createHash('sha256').update(buffer).digest('hex');
const trimText = value => (typeof value === 'string' ? value.trim() : '');

const distribution = values => {
  const sorted = values.filter(v => v !== null && Number.isFinite(v)).sort((a, b) => a - b);
  const at = q => (sorted.length ? sorted[Math.max(0, Math.ceil(sorted.length * q) - 1)] : null);
  return { observed: sorted.length, p50: at(0.5), p95: at(0.95), max: sorted.at(-1) ?? null };
};

export function summarizeFrameEvents(events, options = {}) {
  const counts = {};
  for (const event of events) counts[event.name] = (counts[event.name] || 0) + 1;
  const ecsRows = Array.isArray(options.ecsObservations) ? options.ecsObservations : [];
  const observedVersions = [];
  for (const row of ecsRows) {
    if (row?.status === 'observed' && Number.isSafeInteger(row.renderVersion) && observedVersions.at(-1) !== row.renderVersion) {
      observedVersions.push(row.renderVersion);
    }
  }
  const pageImages = options.pageImages ?? null;
  return {
    eventCounts: counts,
    screenshots: events.filter(e => e.name === 'Screenshot').length,
    ecsPostUpdateObservation: {
      samples: ecsRows.length,
      distinctObservedRenderVersions: observedVersions.length,
      renderVersionAdvances: Math.max(0, observedVersions.length - 1),
      scope: 'ECS PostUpdate visibility after culling; not world render-pass submission, GPU completion, physical presentation, occlusion or readability',
    },
    screencastImages: pageImages
      ? {
          capturedFrames: pageImages.count,
          uniqueImageDigests: pageImages.uniqueImageDigests,
          reusedOrIdenticalFrames: pageImages.count - pageImages.uniqueImageDigests,
          reusedOrUiRedrawExcludedFromWorldFps: true,
        }
      : null,
    worldPassSubmission: null,
    worldGpuCompletion: null,
    worldPresentedFrames: null,
    frameBudget: 'unknown',
    formalP6: false,
    minimumInterfaceDependency:
      'Requires a single-writer world render-pass counter paired through GPU completion to physical presentation; PostUpdate notify_frame_presented, rAF, UI redraw and reused world textures do not establish presented world frames.',
    reason:
      'Browser image/swap records do not map the active world render version/pass through GPU completion to physical presentation; UI redraw and reused world textures are not new world frames.',
  };
}

export async function withObservationCleanup(body, cleanup, report) {
  let original;
  let value;
  let failed = false;
  try {
    value = await body();
  } catch (error) {
    original = error;
    failed = true;
  }
  for (const step of Array.isArray(cleanup) ? cleanup : [cleanup]) {
    try {
      await step();
    } catch (error) {
      (report.cleanupErrors ??= []).push(String(error));
      if (!failed) {
        original = error;
        failed = true;
      }
    }
  }
  if (failed) {
    if (report.cleanupErrors?.length) {
      try {
        original.observationCleanupErrors = [...report.cleanupErrors];
      } catch {}
      console.error('observation cleanup failed: ' + JSON.stringify(report.cleanupErrors));
    }
    throw original;
  }
  return value;
}

function isValidClockAnchor(anchor) {
  return Boolean(
    anchor
      && Number.isFinite(anchor.now)
      && anchor.now >= 0
      && Number.isFinite(anchor.origin)
      && anchor.origin > 0
      && Number.isFinite(anchor.wall)
      && anchor.wall > 0
      && Number.isFinite(anchor.hostSendWallMs)
      && Number.isFinite(anchor.hostReceiveWallMs)
      && anchor.hostReceiveWallMs >= anchor.hostSendWallMs,
  );
}

export function calibrateFrameClockIntervals({ before, after, frames = [] }) {
  const uncalibratedFrames = status =>
    frames.map((frame, i) => ({
      index: frame.index ?? i + 1,
      imageSha256: frame.imageSha256 ?? null,
      glyphVisible: frame.glyphVisible === true ? true : frame.glyphVisible === false ? false : null,
      swapEpochMs: null,
      perfIntervalMs: null,
      clockStatus: status,
    }));

  if (!isValidClockAnchor(before) || !isValidClockAnchor(after) || after.now < before.now || after.hostSendWallMs < before.hostSendWallMs) {
    return { status: 'unknown_invalid_clock_anchors', timeOrigin: null, originEpochIntervalMs: null, uncertaintyMs: null, frames: uncalibratedFrames('unknown_invalid_clock_anchors') };
  }
  if (before.origin !== after.origin) {
    return { status: 'unknown_time_origin_changed', timeOrigin: null, originEpochIntervalMs: null, uncertaintyMs: null, frames: uncalibratedFrames('unknown_time_origin_changed') };
  }
  // Date.now() truncates to integer ms, so true wall epoch lies in [ms, ms + 1).
  const anchorBounds = a => [
    Math.min(a.hostSendWallMs - a.now, a.wall - a.now, a.origin),
    Math.max(a.hostReceiveWallMs + 1 - a.now, a.wall + 1 - a.now, a.origin),
  ];
  const [beforeLow, beforeHigh] = anchorBounds(before);
  const [afterLow, afterHigh] = anchorBounds(after);
  const originLow = Math.min(beforeLow, afterLow);
  const originHigh = Math.max(beforeHigh, afterHigh);
  const uncertaintyMs = originHigh - originLow;
  const maxFutureToleranceMs = Math.max(50, uncertaintyMs);
  const minWindowEpochMs = Math.min(before.hostSendWallMs, before.wall, originLow + before.now) - maxFutureToleranceMs;
  const maxWindowEpochMs = Math.max(after.hostReceiveWallMs + 1, after.wall + 1, originHigh + after.now) + maxFutureToleranceMs;

  let prevSwapEpochMs = null;
  const calibrated = frames.map((frame, idx) => {
    const index = frame.index ?? idx + 1;
    const rawTs = frame.metadata?.timestamp;
    const imageSha256 = typeof frame.imageSha256 === 'string' && /^[0-9a-f]{64}$/.test(frame.imageSha256) ? frame.imageSha256 : null;
    const glyphVisible = frame.glyphVisible === true ? true : frame.glyphVisible === false ? false : null;
    const imagePath = typeof frame.imagePath === 'string' ? frame.imagePath : null;
    if (!Number.isFinite(rawTs) || rawTs <= 0) {
      return { index, imageSha256, imagePath, glyphVisible, swapEpochMs: null, perfIntervalMs: null, clockStatus: 'unknown_missing_swap_timestamp' };
    }
    const swapEpochMs = rawTs * 1000;
    if (prevSwapEpochMs !== null && swapEpochMs < prevSwapEpochMs) {
      return { index, imageSha256, imagePath, glyphVisible, swapEpochMs, perfIntervalMs: null, clockStatus: 'unknown_non_monotonic_swap_timestamp' };
    }
    const upperWallBound = Number.isFinite(frame.receivedWall)
      ? Math.min(maxWindowEpochMs, frame.receivedWall + 1 + maxFutureToleranceMs)
      : maxWindowEpochMs;
    if (swapEpochMs < minWindowEpochMs || swapEpochMs > upperWallBound) {
      return { index, imageSha256, imagePath, glyphVisible, swapEpochMs, perfIntervalMs: null, clockStatus: 'unknown_out_of_window_swap_timestamp' };
    }
    prevSwapEpochMs = swapEpochMs;
    return {
      index,
      imageSha256,
      imagePath,
      glyphVisible,
      swapEpochMs,
      perfIntervalMs: [swapEpochMs - originHigh, swapEpochMs - originLow],
      uncertaintyMs,
      clockStatus: 'calibrated_interval',
    };
  });

  return {
    status: 'calibrated',
    timeOrigin: before.origin,
    originEpochIntervalMs: [originLow, originHigh],
    uncertaintyMs,
    calibratedFrameCount: calibrated.filter(f => f.clockStatus === 'calibrated_interval').length,
    unknownFrameCount: calibrated.filter(f => f.clockStatus !== 'calibrated_interval').length,
    frames: calibrated,
  };
}

function isValidGlyphCalibration(glyphCalibration, candidateSource = null) {
  if (!glyphCalibration || glyphCalibration.passed !== true) return false;
  if (
    glyphCalibration.positiveControl !== true
    || glyphCalibration.stabilityControlAA !== true
    || glyphCalibration.transparentNegativeRejected !== true
    || glyphCalibration.occludedNegativeRejected !== true
  ) {
    return false;
  }
  if (candidateSource && glyphCalibration.candidateSource && glyphCalibration.candidateSource !== candidateSource) {
    return false;
  }
  return true;
}

function hasFullIntentCorrelation(transition) {
  return Boolean(
    transition
      && transition.present === true
      && Number.isSafeInteger(transition.intentGeneration)
      && transition.intentGeneration > 0
      && Number.isSafeInteger(transition.scopeGeneration)
      && transition.scopeGeneration > 0
      && typeof transition.worldId === 'string'
      && transition.worldId.length > 0
      && typeof transition.ref?.kind === 'string'
      && transition.ref.kind.length > 0
      && typeof transition.ref?.id === 'string'
      && transition.ref.id.length > 0
      && ALLOWED_FEEDBACK_PHASES.has(transition.phase),
  );
}

function findBaselineBefore(transitions, startTime) {
  let latest = null;
  for (const row of transitions) {
    if (Number.isFinite(row?.time) && row.time <= startTime) latest = row;
  }
  return latest;
}

function findLatestPreInputFrameSha(calibratedFrames, startTime) {
  let sha = null;
  for (const frame of calibratedFrames) {
    if (
      frame?.clockStatus === 'calibrated_interval'
      && Array.isArray(frame.perfIntervalMs)
      && Number.isFinite(frame.perfIntervalMs[1])
      && frame.perfIntervalMs[1] <= startTime
      && typeof frame.imageSha256 === 'string'
    ) {
      sha = frame.imageSha256;
    }
  }
  return sha;
}

const phaseToFeedbackKind = phase =>
  phase === 'unavailable'
    ? 'rejection_or_unavailable'
    : phase === 'pending'
      ? 'pending_acknowledgement'
      : 'selected_confirmation';

export function evaluateVisibleFeedbackAck({
  plannedInputs = [],
  feedbackTrace,
  calibratedFrames = [],
  glyphCalibration = null,
  verifyFrameGlyphs = null,
  candidateSource = null,
  strictSelectedSummary = null,
}) {
  if (feedbackTrace?.overflow) {
    throw Error('feedback observation trace overflow; no samples may be silently discarded');
  }
  if (verifyFrameGlyphs !== null && typeof verifyFrameGlyphs !== 'function') {
    throw Error('verifyFrameGlyphs must be a function or null');
  }
  const transitions = Array.isArray(feedbackTrace?.transitions)
    ? [...feedbackTrace.transitions].filter(r => Number.isFinite(r?.time)).sort((a, b) => a.time - b.time)
    : [];
  const traceOrigin = feedbackTrace?.timeOrigin;
  const traceEndTime = Number.isFinite(feedbackTrace?.endTime) ? feedbackTrace.endTime : null;
  const glyphCalibrated = isValidGlyphCalibration(glyphCalibration, candidateSource);

  const rows = plannedInputs.map((input, idx) => {
    const index = input?.index ?? idx;
    const expectedRef = input?.expectedRef ?? null;
    const baseRow = {
      index,
      expectedRef,
      expectedWorldId: input?.expectedWorldId ?? null,
      expectedScopeGeneration: input?.expectedScopeGeneration ?? null,
      feedbackPhase: null,
      feedbackKind: null,
      intentGeneration: null,
      domAcceptedMs: null,
      visibleAckIntervalMs: null,
      matchedFrameIndex: null,
      matchedFrameSha256: null,
      ackStatus: 'unknown',
      unresponsiveOver1000ms: false,
    };

    if (
      !expectedRef
      || typeof expectedRef.kind !== 'string'
      || !expectedRef.kind
      || typeof expectedRef.id !== 'string'
      || !expectedRef.id
      || typeof input?.expectedWorldId !== 'string'
      || !input.expectedWorldId
      || !Number.isSafeInteger(input?.expectedScopeGeneration)
      || input.expectedScopeGeneration <= 0
    ) {
      return { ...baseRow, ackStatus: 'unknown_invalid_planned_input_contract' };
    }
    if (!input.delivered || input.trusted !== true || !Number.isFinite(input.startTime) || input.startTime < 0) {
      return { ...baseRow, ackStatus: 'unknown_undelivered_or_untrusted_input' };
    }
    if (!Number.isFinite(traceOrigin) || traceOrigin <= 0 || input.timeOrigin !== traceOrigin) {
      return { ...baseRow, ackStatus: 'unknown_time_origin_mismatch' };
    }
    if (!input.actualRef || input.actualRef.kind !== expectedRef.kind || input.actualRef.id !== expectedRef.id) {
      return { ...baseRow, ackStatus: 'unknown_wrong_target' };
    }

    const baseline = input.baseline ?? findBaselineBefore(transitions, input.startTime);
    if (
      baseline?.present === true
      && baseline.phase === 'selected'
      && baseline.ref?.kind === expectedRef.kind
      && baseline.ref?.id === expectedRef.id
      && baseline.worldId === input.expectedWorldId
      && baseline.scopeGeneration === input.expectedScopeGeneration
    ) {
      return { ...baseRow, ackStatus: 'unknown_idempotent_already_selected' };
    }

    let earliestLaterStart = Infinity;
    for (let j = 0; j < plannedInputs.length; j++) {
      if (j === idx) continue;
      const t = plannedInputs[j]?.startTime;
      if (Number.isFinite(t) && t > input.startTime && t < earliestLaterStart) earliestLaterStart = t;
    }
    const searchCeiling = Number.isFinite(earliestLaterStart) ? earliestLaterStart : (traceEndTime ?? Infinity);
    const observedEnd = Number.isFinite(searchCeiling) ? searchCeiling : traceEndTime;
    const windowExceeded1s = Number.isFinite(observedEnd) && observedEnd - input.startTime > 1000;

    const isSameAsBaseline = t =>
      Boolean(
        baseline?.present === true
          && t.intentGeneration === baseline.intentGeneration
          && t.scopeGeneration === baseline.scopeGeneration
          && t.worldId === baseline.worldId
          && t.ref?.kind === baseline.ref?.kind
          && t.ref?.id === baseline.ref?.id
          && t.phase === baseline.phase
          && trimText(t.visibleText) === trimText(baseline.visibleText),
      );
    const candidates = transitions.filter(
      t => t.time >= input.startTime && t.time <= searchCeiling && t.present === true && !isSameAsBaseline(t),
    );

    const baselineIntentGen = Number.isSafeInteger(baseline?.intentGeneration) ? baseline.intentGeneration : 0;
    const correlatedCandidates = candidates.filter(
      t =>
        hasFullIntentCorrelation(t)
        && t.worldId === input.expectedWorldId
        && t.scopeGeneration === input.expectedScopeGeneration
        && t.ref.kind === expectedRef.kind
        && t.ref.id === expectedRef.id
        && t.intentGeneration > baselineIntentGen,
    );

    if (correlatedCandidates.length === 0) {
      const unattributed = candidates.some(t => !hasFullIntentCorrelation(t));
      const staleOrScopeMismatch = candidates.some(
        t =>
          hasFullIntentCorrelation(t)
          && (t.intentGeneration <= baselineIntentGen
            || t.worldId !== input.expectedWorldId
            || t.scopeGeneration !== input.expectedScopeGeneration),
      );
      return {
        ...baseRow,
        startTime: input.startTime,
        deliveredInput: true,
        visuallyAnsweredTime: null,
        unresponsiveOver1000ms: windowExceeded1s,
        ackStatus: unattributed
          ? 'unknown_missing_intent_correlation'
          : staleOrScopeMismatch
            ? 'unknown_generation_or_scope_mismatch'
            : 'unknown_no_matching_feedback',
      };
    }

    const targetIntentGen = correlatedCandidates[0].intentGeneration;
    const sameIntentCandidates = correlatedCandidates.filter(t => t.intentGeneration === targetIntentGen);
    const firstCorrelated = sameIntentCandidates[0];
    const domAcceptedMs = firstCorrelated.time - input.startTime;

    const baselineText = trimText(baseline?.visibleText);
    const cueChangedCandidates = sameIntentCandidates.filter(
      t => baseline?.present !== true || t.phase !== baseline.phase || trimText(t.visibleText) !== baselineText,
    );
    if (cueChangedCandidates.length === 0) {
      return {
        ...baseRow,
        startTime: input.startTime,
        deliveredInput: true,
        visuallyAnsweredTime: null,
        feedbackPhase: firstCorrelated.phase,
        feedbackKind: phaseToFeedbackKind(firstCorrelated.phase),
        intentGeneration: targetIntentGen,
        domAcceptedMs,
        unresponsiveOver1000ms: windowExceeded1s,
        ackStatus: 'unknown_invisible_metadata_only_change',
      };
    }

    const exposedCandidates = cueChangedCandidates.filter(
      t => trimText(t.visibleText).length > 0 && t.layoutVisible === true && t.inViewport === true && t.unobscured === true,
    );
    if (exposedCandidates.length === 0) {
      const sampleCue = cueChangedCandidates[0];
      return {
        ...baseRow,
        startTime: input.startTime,
        deliveredInput: true,
        visuallyAnsweredTime: null,
        feedbackPhase: sampleCue.phase,
        feedbackKind: phaseToFeedbackKind(sampleCue.phase),
        intentGeneration: targetIntentGen,
        domAcceptedMs,
        unresponsiveOver1000ms: windowExceeded1s,
        ackStatus: 'unknown_feedback_not_visibly_exposed',
      };
    }

    const firstExposed = exposedCandidates[0];
    const lowerMs = Math.max(0, firstExposed.time - input.startTime);
    const withExposedDom = {
      ...baseRow,
      startTime: input.startTime,
      deliveredInput: true,
      visuallyAnsweredTime: firstExposed.time,
      feedbackPhase: firstExposed.phase,
      feedbackKind: phaseToFeedbackKind(firstExposed.phase),
      intentGeneration: targetIntentGen,
      domAcceptedMs,
      unresponsiveOver1000ms: lowerMs > 1000,
    };

    if (!glyphCalibrated) {
      return { ...withExposedDom, ackStatus: 'unknown_uncalibrated_glyph_visibility' };
    }
    if (traceEndTime === null || traceEndTime < firstExposed.time) {
      return { ...withExposedDom, ackStatus: 'unknown_unbounded_feedback_window' };
    }

    const effectivePreInputSha =
      input.preInputImageSha256 ?? findLatestPreInputFrameSha(calibratedFrames, input.startTime);
    let sawUnchangedBaselineFrame = false;
    let sawUnverifiedFrameGlyphs = false;

    for (const candidate of exposedCandidates) {
      if (candidate.time > traceEndTime) break;
      const candText = trimText(candidate.visibleText);
      const invalidation = transitions.find(
        t =>
          t.time > candidate.time
          && (t.present !== true
            || t.intentGeneration !== candidate.intentGeneration
            || t.scopeGeneration !== candidate.scopeGeneration
            || t.worldId !== candidate.worldId
            || t.phase !== candidate.phase
            || trimText(t.visibleText) !== candText
            || t.layoutVisible !== true
            || t.inViewport !== true
            || t.unobscured !== true),
      );
      const stateEndTime = invalidation ? Math.min(invalidation.time, traceEndTime) : traceEndTime;

      for (const frame of calibratedFrames) {
        if (frame?.clockStatus !== 'calibrated_interval' || !Array.isArray(frame.perfIntervalMs) || !frame.imageSha256) {
          continue;
        }
        const [fLow, fHigh] = frame.perfIntervalMs;
        if (!Number.isFinite(fLow) || !Number.isFinite(fHigh) || fLow < candidate.time || fHigh > stateEndTime) {
          continue;
        }
        if (effectivePreInputSha && frame.imageSha256 === effectivePreInputSha) {
          sawUnchangedBaselineFrame = true;
          continue;
        }
        const glyphVerified =
          typeof verifyFrameGlyphs === 'function'
            ? verifyFrameGlyphs({ frame, transition: candidate, glyphCalibration }) === true
            : frame.glyphVisible === true;
        if (!glyphVerified) {
          sawUnverifiedFrameGlyphs = true;
          continue;
        }
        const upperMs = fHigh - input.startTime;
        return {
          ...withExposedDom,
          feedbackPhase: candidate.phase,
          feedbackKind: phaseToFeedbackKind(candidate.phase),
          visibleAckIntervalMs: [lowerMs, upperMs],
          matchedFrameIndex: frame.index,
          matchedFrameSha256: frame.imageSha256,
          ackStatus:
            candidate.phase === 'unavailable'
              ? 'observed_visible_rejection_ack'
              : candidate.phase === 'pending'
                ? 'observed_visible_pending_ack'
                : 'observed_visible_selected_ack',
        };
      }
    }

    return {
      ...withExposedDom,
      ackStatus: sawUnverifiedFrameGlyphs
        ? 'unknown_unverified_frame_glyph_visibility'
        : sawUnchangedBaselineFrame
          ? 'unknown_frame_unchanged_from_baseline'
          : 'unknown_no_calibrated_frame_in_intent_window',
    };
  });

  const chronologicalRows = [...rows]
    .filter(r => r.deliveredInput && Number.isFinite(r.startTime))
    .sort((a, b) => a.startTime - b.startTime);
  let streakStartMs = null;
  let maxConfirmedUnresponsiveStreakMs = 0;
  for (const row of chronologicalRows) {
    if (!Number.isFinite(row.visuallyAnsweredTime)) {
      if (streakStartMs === null) streakStartMs = row.startTime;
    } else {
      const spanStart = streakStartMs ?? row.startTime;
      maxConfirmedUnresponsiveStreakMs = Math.max(maxConfirmedUnresponsiveStreakMs, row.visuallyAnsweredTime - spanStart);
      streakStartMs = null;
    }
  }
  if (streakStartMs !== null && traceEndTime !== null && traceEndTime >= streakStartMs) {
    maxConfirmedUnresponsiveStreakMs = Math.max(maxConfirmedUnresponsiveStreakMs, traceEndTime - streakStartMs);
  }

  const lowerValues = rows.map(r => r.visibleAckIntervalMs?.[0] ?? null);
  const upperValues = rows.map(r => r.visibleAckIntervalMs?.[1] ?? null);
  const domDist = distribution(rows.map(r => r.domAcceptedMs));
  const lowerDist = distribution(lowerValues);
  const upperDist = distribution(upperValues);
  const matchedAckCount = rows.filter(r => r.visibleAckIntervalMs !== null).length;
  const unknownAckCount = rows.length - matchedAckCount;
  const confirmedUnresponsive1s =
    rows.some(r => r.unresponsiveOver1000ms) || maxConfirmedUnresponsiveStreakMs > 1000;
  const requiredP95Rank = rows.length ? Math.max(1, Math.ceil(rows.length * 0.95)) : 0;
  const tailAllowedAbove100 = rows.length - requiredP95Rank;
  const confirmedOver100Count = rows.filter(r => r.visibleAckIntervalMs !== null && r.visibleAckIntervalMs[0] > 100).length;

  let budget100ms = 'unknown';
  if (confirmedUnresponsive1s) {
    budget100ms = 'confirmed_unresponsive_over_1000ms';
  } else if (rows.length > 0 && confirmedOver100Count > tailAllowedAbove100) {
    budget100ms = 'confirmed_over_100ms';
  } else if (rows.length > 0 && unknownAckCount === 0) {
    if (upperDist.max !== null && upperDist.max > 1000) {
      budget100ms = 'unverified_1000ms_upper_bound';
    } else if (upperDist.p95 !== null && upperDist.p95 <= 100) {
      budget100ms = 'within_100ms';
    } else if (lowerDist.p95 !== null && lowerDist.p95 > 100) {
      budget100ms = 'confirmed_over_100ms';
    } else {
      budget100ms = 'interval_straddles_100ms';
    }
  }

  const publicRows = rows.map(({ startTime: _s, deliveredInput: _d, visuallyAnsweredTime: _v, ...rest }) => rest);
  return {
    scope: 'component-scoped local UI visible ACK column; never replaces strictSelected, network/world completion, or formal P6',
    glyphCalibrationVerified: glyphCalibrated,
    samples: publicRows.length,
    matchedVisibleAck: matchedAckCount,
    unknownVisibleAck: unknownAckCount,
    maxConfirmedUnresponsiveStreakMs,
    phaseCounts: {
      pending: publicRows.filter(r => r.feedbackPhase === 'pending').length,
      selected: publicRows.filter(r => r.feedbackPhase === 'selected').length,
      unavailable: publicRows.filter(r => r.feedbackPhase === 'unavailable').length,
    },
    columns: {
      localDomAcceptanceMs: { ...domDist, unknown: publicRows.length - domDist.observed },
      visibleAckLowerMs: { ...lowerDist, unknown: unknownAckCount },
      visibleAckUpperMs: { ...upperDist, unknown: unknownAckCount },
      visibleAckP95IntervalMs:
        unknownAckCount === 0 && publicRows.length > 0 ? [lowerDist.p95, upperDist.p95] : null,
      strictSelected:
        strictSelectedSummary ?? {
          status: 'independent_unmodified',
          note: 'strict selected DOM/EventTiming/rAF columns and target=null unknowns remain untouched',
        },
      networkOrWorldCompletion: {
        status: 'independent_not_claimed',
        note: 'local UI ACK never certifies authoritative query completion or Runtime receipt',
      },
    },
    budget100ms,
    confirmedUnresponsive1s,
    formalP6: false,
    rows: publicRows,
  };
}

function installPassiveFrameAndFeedbackTrace() {
  window.__VIEWER_FRAME_ACK_TRACE__?.dispose?.();
  const limit = 4096;
  const trace = {
    timeOrigin: performance.timeOrigin,
    startedAt: performance.now(),
    endTime: null,
    overflow: false,
    inputs: [],
    transitions: [],
    ecsObservations: [],
  };
  const push = (list, item) => {
    if (list.length >= limit) trace.overflow = true;
    else list.push(item);
  };
  const parsePositiveInt = raw => {
    if (typeof raw !== 'string' || !/^[1-9][0-9]*$/.test(raw)) return null;
    const n = Number(raw);
    return Number.isSafeInteger(n) ? n : null;
  };
  let lastEcsKey = '';
  const readEcs = () => {
    const m = window.__QA_READ_METRICS__?.();
    if (!m || typeof m !== 'object') return;
    const status = m.status ?? null;
    const renderVersion = Number.isSafeInteger(m.render_version) ? m.render_version : null;
    const sourceCut = m.source_cut ?? null;
    const key = JSON.stringify([status, renderVersion, sourceCut]);
    if (key !== lastEcsKey) {
      lastEcsKey = key;
      push(trace.ecsObservations, { time: performance.now(), status, renderVersion, sourceCut });
    }
  };
  const readFeedbackSnapshot = () => {
    const root = document.querySelector('.pixel-world-canvas__selection');
    if (!root || !root.isConnected) {
      return {
        time: performance.now(),
        present: false,
        intentGeneration: null,
        scopeGeneration: null,
        worldId: null,
        ref: null,
        phase: null,
        visibleText: '',
        layoutVisible: false,
        inViewport: false,
        unobscured: false,
      };
    }
    const statusEl = root.querySelector('[data-world-selection-status]');
    const labelEl = statusEl || root.querySelector('span') || root;
    const rect = labelEl.getBoundingClientRect();
    let layoutVisible = rect.width > 0 && rect.height > 0;
    for (let cur = labelEl; cur && cur.nodeType === 1 && layoutVisible; cur = cur.parentElement) {
      const style = getComputedStyle(cur);
      if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) === 0) {
        layoutVisible = false;
      }
    }
    const inViewport =
      layoutVisible && rect.right > 0 && rect.bottom > 0 && rect.left < innerWidth && rect.top < innerHeight;
    let unobscured = false;
    if (inViewport) {
      const cx = rect.left + rect.width / 2;
      const cy = rect.top + rect.height / 2;
      if (cx >= 0 && cx < innerWidth && cy >= 0 && cy < innerHeight) {
        const hit = document.elementFromPoint(cx, cy);
        unobscured = Boolean(hit && (labelEl === hit || labelEl.contains(hit)));
      }
    }
    const kind = root.dataset.worldFeedbackKind || null;
    const id = root.dataset.worldFeedbackId || null;
    return {
      time: performance.now(),
      present: true,
      intentGeneration: parsePositiveInt(root.dataset.worldFeedbackIntent),
      scopeGeneration: parsePositiveInt(root.dataset.worldFeedbackScope),
      worldId: root.dataset.worldFeedbackWorld || null,
      ref: kind && id ? { kind, id } : null,
      phase: root.dataset.worldFeedbackPhase || statusEl?.dataset?.worldSelectionStatus || null,
      visibleText: (labelEl.textContent || ''),
      layoutVisible,
      inViewport,
      unobscured,
    };
  };
  let lastKey = '';
  const recordIfChanged = () => {
    const snap = readFeedbackSnapshot();
    const key = JSON.stringify([
      snap.present,
      snap.intentGeneration,
      snap.scopeGeneration,
      snap.worldId,
      snap.ref?.kind,
      snap.ref?.id,
      snap.phase,
      snap.visibleText,
      snap.layoutVisible,
      snap.inViewport,
      snap.unobscured,
    ]);
    if (key !== lastKey) {
      lastKey = key;
      push(trace.transitions, snap);
    }
    readEcs();
  };
  const onInput = event => {
    if (event.type === 'keydown' && event.key !== 'Enter') return;
    const targetBtn = event.target?.closest?.('.pixel-world-renderer-target');
    const ref = targetBtn
      ? targetBtn.dataset.agentId
        ? { kind: 'agent', id: targetBtn.dataset.agentId }
        : targetBtn.dataset.locationId
          ? { kind: 'location', id: targetBtn.dataset.locationId }
          : targetBtn.dataset.moduleId
            ? { kind: 'module', id: targetBtn.dataset.moduleId }
            : null
      : null;
    push(trace.inputs, {
      type: event.type,
      trusted: event.isTrusted === true,
      startTime: event.timeStamp,
      timeOrigin: performance.timeOrigin,
      actualRef: ref,
      baseline: readFeedbackSnapshot(),
    });
    readEcs();
  };
  recordIfChanged();
  const observer = new MutationObserver(recordIfChanged);
  observer.observe(document.body, {
    subtree: true,
    childList: true,
    characterData: true,
    attributes: true,
    attributeFilter: [
      'data-world-feedback-intent',
      'data-world-feedback-kind',
      'data-world-feedback-id',
      'data-world-feedback-world',
      'data-world-feedback-scope',
      'data-world-feedback-phase',
      'data-world-selection-status',
      'data-selected',
      'class',
      'style',
      'hidden',
    ],
  });
  for (const type of ['keydown', 'pointerdown', 'click', 'wheel']) {
    document.addEventListener(type, onInput, true);
  }
  trace.finish = () => {
    recordIfChanged();
    trace.endTime = performance.now();
    observer.disconnect();
    for (const type of ['keydown', 'pointerdown', 'click', 'wheel']) {
      document.removeEventListener(type, onInput, true);
    }
    const snapshot = {
      timeOrigin: trace.timeOrigin,
      startedAt: trace.startedAt,
      endTime: trace.endTime,
      overflow: trace.overflow,
      inputs: trace.inputs,
      transitions: trace.transitions,
      ecsObservations: trace.ecsObservations,
    };
    delete window.__VIEWER_FRAME_ACK_TRACE__;
    return snapshot;
  };
  trace.dispose = () => {
    try {
      trace.finish();
    } catch {
      delete window.__VIEWER_FRAME_ACK_TRACE__;
    }
  };
  window.__VIEWER_FRAME_ACK_TRACE__ = trace;
  return { timeOrigin: trace.timeOrigin, startedAt: trace.startedAt };
}

export const installPassiveFrameAndFeedbackTraceScript = `(${installPassiveFrameAndFeedbackTrace.toString()})()`;

function validateProbes(probes, action) {
  if (action !== undefined && probes !== undefined) {
    throw Error('pass either pre-declared probes or a single action callback, not both');
  }
  if (probes === undefined) return action ? [{ id: 'custom-action', kind: 'feedback', execute: action }] : [];
  if (!Array.isArray(probes) || probes.length > MAX_PROBES_PER_ROUND) {
    throw Error(`frame probe allows at most ${MAX_PROBES_PER_ROUND} short probes per round`);
  }
  return probes.map((probe, index) => {
    if (!probe || typeof probe !== 'object' || !ALLOWED_PROBE_KINDS.has(probe.kind) || typeof probe.execute !== 'function') {
      throw Error(`invalid short probe descriptor at index ${index}`);
    }
    return { id: typeof probe.id === 'string' && probe.id ? probe.id : `${probe.kind}-${index + 1}`, kind: probe.kind, execute: probe.execute };
  });
}

// Page-target images only. No browser-global trace is started, including when
// one page happens to exist: another page could be created while tracing.
export async function probeWorldFrameCapabilities({
  run,
  evaluate,
  out,
  durationMs = 3000,
  action,
  probes,
  plannedInputs,
  glyphCalibration = null,
  verifyFrameGlyphs = null,
  candidateSource = null,
  strictSelectedSummary = null,
}) {
  if (!Number.isFinite(durationMs) || durationMs < 1000 || durationMs > 10000) {
    throw Error('frame probe duration must be 1..10 seconds');
  }
  if (plannedInputs !== undefined && !Array.isArray(plannedInputs) && typeof plannedInputs !== 'function') {
    throw Error('plannedInputs must be an array or a function returning planned input records');
  }
  if (verifyFrameGlyphs !== null && typeof verifyFrameGlyphs !== 'function') {
    throw Error('verifyFrameGlyphs must be a function or null');
  }
  const declaredProbes = validateProbes(probes, action);
  const session = await createOwnedCdpSession(run, evaluate);
  const report = {
    durationMs,
    declaredProbes: declaredProbes.map(({ id, kind }) => ({ id, kind })),
    scope: 'bounded page image capability and read-only intent-correlated visible ACK observation; not P6 acceptance',
    browserTrace: 'not started: session-tab ownership does not prove exclusive browser process ownership',
    formalP6: false,
  };
  return withObservationCleanup(
    async () => {
      try {
        report.initialPageCount = session.pageCount;
        try {
          report.browser = await session.browser('Browser.getVersion');
          report.traceCategories = await session.browser('Tracing.getCategories');
        } catch (error) {
          report.browserInventory = { status: 'unavailable', reason: String(error) };
        }
        const captured = await observePageImages({ session, run, out, durationMs, declaredProbes, report });
        report.pageImages = captured.summary;
        report.clockCalibration = captured.clockCalibration;
        report.observation = summarizeFrameEvents([], {
          ecsObservations: captured.feedbackTrace?.ecsObservations ?? [],
          pageImages: captured.summary,
        });
        const resolvedInputs =
          typeof plannedInputs === 'function'
            ? plannedInputs({ feedbackTrace: captured.feedbackTrace, clockCalibration: captured.clockCalibration })
            : plannedInputs;
        if (Array.isArray(resolvedInputs)) {
          report.visibleFeedbackAck = evaluateVisibleFeedbackAck({
            plannedInputs: resolvedInputs,
            feedbackTrace: captured.feedbackTrace,
            calibratedFrames: captured.clockCalibration.frames,
            glyphCalibration,
            verifyFrameGlyphs,
            candidateSource,
            strictSelectedSummary,
          });
        }
        report.status = 'page_image_capability_only';
        return report;
      } catch (error) {
        report.status = 'failed';
        report.error = String(error);
        throw error;
      }
    },
    [
      () => session.close(),
      () => writeFileSync(resolve(out, 'frame-capability.json'), JSON.stringify(report, null, 2)),
    ],
    report,
  );
}

async function captureClockAnchor(session, markName) {
  const hostSendWallMs = Date.now();
  const r = await session.page('Runtime.evaluate', {
    expression: `(()=>{performance.mark(${JSON.stringify(markName)});return {now:performance.now(),origin:performance.timeOrigin,wall:Date.now()};})()`,
    returnByValue: true,
  });
  const hostReceiveWallMs = Date.now();
  return { ...r.result.value, mark: markName, hostSendWallMs, hostReceiveWallMs };
}

async function observePageImages({ session, run, out, durationMs, declaredProbes, report }) {
  const dir = resolve(out, 'page-frame-images');
  mkdirSync(dir, { recursive: true });
  let count = 0;
  let bytes = 0;
  let overflow = false;
  let error = null;
  const pending = new Set();
  const frames = [];
  const uniqueDigests = new Set();
  let feedbackTrace = null;
  let before = null;
  let screencastStarted = false;

  const remove = session.onPageEvent(event => {
    if (event.method !== 'Page.screencastFrame') return;
    const row = event.params;
    const receivedWall = Date.now();
    count++;
    const data = Buffer.from(row.data, 'base64');
    bytes += data.length;
    if (count > MAX_SCREENCAST_FRAMES || bytes > MAX_SCREENCAST_BYTES) {
      overflow = true;
    } else {
      const imageSha256 = sha256Hex(data);
      const imagePath = resolve(dir, String(count).padStart(4, '0') + '.jpg');
      uniqueDigests.add(imageSha256);
      frames.push({ index: count, bytes: data.length, imageSha256, imagePath, metadata: row.metadata, receivedWall });
      try {
        writeFileSync(imagePath, data);
        appendFileSync(
          resolve(out, 'page-frame-metadata.jsonl'),
          JSON.stringify({
            index: count,
            bytes: data.length,
            imageSha256,
            metadata: row.metadata,
            sessionId: row.sessionId,
            receivedWall,
          }) + '\n',
        );
      } catch (e) {
        error = String(e);
      }
    }
    const ack = session
      .page('Page.screencastFrameAck', { sessionId: row.sessionId })
      .catch(e => {
        error = String(e);
      })
      .finally(() => pending.delete(ack));
    pending.add(ack);
  });

  const probeRecords = [];
  await withObservationCleanup(
    async () => {
      await session.page('Runtime.evaluate', {
        expression: installPassiveFrameAndFeedbackTraceScript,
        returnByValue: true,
      });
      before = await captureClockAnchor(session, 'oasis7-frame-capability-start');
      await session.page('Page.startScreencast', { format: 'jpeg', quality: 80, everyNthFrame: 1 });
      screencastStarted = true;
      for (const probe of declaredProbes) {
        const startedWallMs = Date.now();
        await probe.execute({ session, latestImageSha256: () => frames.at(-1)?.imageSha256 ?? null });
        probeRecords.push({ id: probe.id, kind: probe.kind, startedWallMs, completedWallMs: Date.now() });
      }
      await run(['wait', String(durationMs)]);
    },
    async () => {
      try {
        if (screencastStarted) await session.page('Page.stopScreencast');
      } finally {
        remove();
        await Promise.all(pending);
        try {
          const finished = await session.page('Runtime.evaluate', {
            expression: 'window.__VIEWER_FRAME_ACK_TRACE__?.finish?.() ?? null',
            returnByValue: true,
          });
          feedbackTrace = finished?.result?.value ?? null;
          if (feedbackTrace) {
            report.passiveTrace = {
              timeOrigin: feedbackTrace.timeOrigin ?? null,
              overflow: feedbackTrace.overflow ?? null,
              observedInputs: feedbackTrace.inputs?.length ?? 0,
              observedFeedbackTransitions: feedbackTrace.transitions?.length ?? 0,
              observedEcsSnapshots: feedbackTrace.ecsObservations?.length ?? 0,
            };
            writeFileSync(resolve(out, 'passive-feedback-trace.json'), JSON.stringify(feedbackTrace, null, 2));
          }
        } catch (traceErr) {
          (report.cleanupErrors ??= []).push(String(traceErr));
        }
        report.probeExecutions = probeRecords;
        report.pageImageCollection = { count, bytes, uniqueImageDigests: uniqueDigests.size, overflow, error };
      }
    },
    report,
  );

  const after = await captureClockAnchor(session, 'oasis7-frame-capability-end');
  if (count === 0) throw Error('page image capability returned no frames');
  if (overflow || error) {
    throw Error('page image observation incomplete: ' + JSON.stringify({ overflow, error, count, bytes }));
  }
  const clockCalibration = calibrateFrameClockIntervals({ before, after, frames });
  return {
    feedbackTrace,
    clockCalibration,
    summary: {
      count,
      bytes,
      uniqueImageDigests: uniqueDigests.size,
      before,
      after,
      clockMapping:
        clockCalibration.status === 'calibrated'
          ? 'auditable round-trip performance/timeOrigin/wall anchor interval propagated to screencast swap timestamps'
          : `uncalibrated (${clockCalibration.status}); visible ACK timing remains unknown`,
      coverage:
        'page-target screencast; sparse images bound upper visibility only, never every-frame delivery, physical presentation, GPU completion or new world texture proof',
    },
  };
}
