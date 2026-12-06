#!/usr/bin/env python3
"""Read bounded ordinary Cargo Unit diagnostics; never execute artifact content.

The report counts observations, not unique Cargo compilation units. Feature
splits are hypotheses for graph review; no observed event implies wall-clock
savings. Cold weights are optional, exact-identity diagnostic evidence.
"""
import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
import re
import sys

MAX_BYTES = 10 * 1024 * 1024
MAX_ROWS = 20002
HEX = re.compile(r'[0-9a-f]{16}')
SHA = re.compile(r'[0-9a-f]{40}')
ENV_KEYS = ('tested_sha', 'image', 'toolchain')
LIB_KINDS = {'lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro'}


def load_rows(path):
    with path.open('rb') as stream:
        raw = stream.read(MAX_BYTES + 1)
    if len(raw) > MAX_BYTES:
        raise ValueError('unit report exceeds byte limit')
    lines = raw.splitlines()
    if not lines or len(lines) > MAX_ROWS:
        raise ValueError('invalid unit report row count')
    return [json.loads(line) for line in lines]


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True)


def validate_unit(row):
    for name in ('package', 'target'):
        if not isinstance(row.get(name), str) or not row[name]:
            raise ValueError('invalid unit logical identity')
    for name in ('features', 'kind', 'crate_types'):
        values = row.get(name)
        if (not isinstance(values, list) or any(not isinstance(v, str) for v in values)
                or len(set(values)) != len(values)):
            raise ValueError('invalid unit configuration list')
    if (not isinstance(row.get('profile'), dict)
            or type(row.get('fresh')) is not bool or type(row.get('local')) is not bool):
        raise ValueError('invalid unit profile or freshness')
    fingerprint = row.get('fingerprint')
    if fingerprint is not None and (not isinstance(fingerprint, str) or not HEX.fullmatch(fingerprint)):
        raise ValueError('invalid observed fingerprint')
    if row.get('compile_kind') not in ('host', 'target', 'unknown'):
        raise ValueError('invalid compilation kind')


def library(row):
    return not row['profile'].get('test') and bool(row['kind']) and set(row['kind']) <= LIB_KINDS


def weight_identity(row, invocation):
    """An exact observation key, not a claim to reconstruct Cargo Unit DAG."""
    if (not row.get('fingerprint') or row.get('compile_kind') == 'unknown'
            or not row.get('target_triple') or not invocation.get('command_sha256')):
        return None
    return canonical({
        'package': row['package'], 'target': row['target'],
        'kind': sorted(row['kind']), 'crate_types': sorted(row['crate_types']),
        'features': sorted(row['features']), 'profile': row['profile'],
        'compile_kind': row['compile_kind'], 'target_triple': row['target_triple'],
        'fingerprint': row['fingerprint'], 'command_sha256': invocation['command_sha256'],
    })


def cold_weights(document, header):
    if document is None:
        return {}, 'not_supplied'
    if not isinstance(document, dict) or document.get('schema_version') != 1:
        raise ValueError('invalid cold weight schema')
    environment = document.get('environment')
    if (not isinstance(environment, dict)
            or not all(isinstance(header.get(k), str) and header[k] for k in ENV_KEYS)
            or not SHA.fullmatch(header['tested_sha'])
            or any(environment.get(k) != header.get(k) for k in ENV_KEYS)):
        return {}, 'incompatible_environment'
    weights = {}
    for record in document['units']:
        if not isinstance(record, dict) or record.get('fresh') is not False:
            raise ValueError('cold weight must come from a rebuilt observation')
        unit, invocation = record['unit'], record['invocation']
        validate_unit(unit)
        if unit['fresh'] is not False:
            raise ValueError('cold weight cannot describe fresh artifact')
        key = weight_identity(unit, invocation)
        duration = record['duration_ms']
        if (key is None or type(duration) not in (int, float)
                or not math.isfinite(duration) or duration <= 0 or key in weights):
            raise ValueError('ambiguous or invalid cold weight')
        weights[key] = duration
    return weights, 'matched_environment'



TIMING_IDENTITY_KEYS = ('source_sha', 'tested_sha', 'policy_sha', 'run', 'attempt',
                        'job', 'partition', 'image', 'toolchain')


def correlate_timings(header, invocations, finished, units, timing_rows, *, complete,
                      measured_durations=None):
    """Conservative per-invocation pairing of measured rebuilt library rows.

    Cargo HTML labels omit full compiler identity. Match only a unique
    package/version library target in both streams (plus features when
    supplied); do not promote a label match to an exact cold weight or DAG.
    """
    if timing_rows is None:
        return {'status': 'not_supplied', 'matches': [], 'unknown_rebuilt_libraries': None}
    if (not isinstance(timing_rows, list) or len(timing_rows) < 2
            or len(timing_rows) > MAX_ROWS or any(not isinstance(row, dict) for row in timing_rows)):
        raise ValueError('invalid timing observations')
    timing_header, summary = timing_rows[0], timing_rows[-1]
    required = ('source_sha', 'tested_sha', 'policy_sha', 'run', 'attempt', 'job', 'toolchain')
    if (timing_header.get('event') != 'timing_run' or timing_header.get('schema_version') != 1
            or any(not isinstance(header.get(key), str) or not header[key] for key in required)
            or any(timing_header.get(key) != header.get(key) for key in TIMING_IDENTITY_KEYS)):
        raise ValueError('timing and Unit run identities differ')
    if summary.get('event') != 'timing_summary':
        return {'status': 'incomplete', 'matches': [], 'unknown_rebuilt_libraries': None}
    if not complete or summary.get('truncated') is not False:
        return {'status': 'incomplete', 'matches': [], 'unknown_rebuilt_libraries': None}
    local = defaultdict(list)
    for unit in units:
        if not unit['fresh'] and unit['local'] and library(unit):
            local[(unit['invocation'], unit.get('package_label'))].append(unit)
    samples, seen, matched = 0, set(), []
    edges = []
    unknown_samples = 0
    for event in timing_rows[1:-1]:
        invocation = event.get('invocation')
        if (type(invocation) is not int or invocation not in invocations
                or invocation in seen or invocation not in finished):
            raise ValueError('timing invocation missing or repeated')
        seen.add(invocation)
        if event.get('event') == 'timing_unknown':
            unknown_samples += 1
            continue
        if (event.get('event') != 'timing_sample'
                or event.get('source') != 'cargo-stable-html-unit-data'
                or type(finished[invocation].get('exit_code')) is not int
                or finished[invocation]['exit_code'] != 0
                or not isinstance(event.get('units'), list) or len(event['units']) > 10000):
            raise ValueError('invalid timing sample')
        samples += 1
        labels = defaultdict(list)
        ids = set()
        for item in event['units']:
            if (not isinstance(item, dict) or type(item.get('i')) is not int
                    or item['i'] < 0 or item['i'] in ids
                    or any(not isinstance(item.get(key), str) for key in ('name', 'version', 'target', 'mode'))
                    or type(item.get('duration_ms')) is not int or not 0 <= item['duration_ms'] <= 86400000):
                raise ValueError('invalid timing unit')
            ids.add(item['i'])
            # Cargo uses the empty target label for a normal library build.
            # Other labels include tests, custom build scripts and executables.
            if item['target'] == '' and item['mode'] == 'todo':
                labels[item['name'] + '@' + item['version']].append(item)
        for item in event['units']:
            for field in ('unblocked_units', 'unblocked_rmeta_units'):
                destinations = item.get(field, [])
                if (not isinstance(destinations, list)
                        or any(type(index) is not int or index not in ids or index == item['i']
                               for index in destinations)
                        or len(set(destinations)) != len(destinations)):
                    raise ValueError('invalid timing unblock indices')
        matched_indices = {}
        for label, candidates in labels.items():
            observed = local.get((invocation, label), [])
            if len(candidates) != 1 or len(observed) != 1:
                continue
            sample, unit = candidates[0], observed[0]
            if 'features' in sample:
                features = sample['features']
                if not isinstance(features, list) or sorted(features) != sorted(unit['features']):
                    continue
            observation = {'invocation': invocation, 'variant': invocations[invocation]['variant'],
                            'warmup': invocations[invocation]['warmup'],
                            'package': unit['package'], 'target': unit['target'],
                            'features': sorted(unit['features']), 'fingerprint': unit.get('fingerprint'),
                            'duration_ms': sample['duration_ms'],
                            'evidence': 'unique_rebuilt_library_label_in_same_invocation'}
            matched.append(observation)
            if measured_durations is not None:
                measured_durations[id(unit)] = sample['duration_ms']
            if sample['duration_ms'] > 0:
                matched_indices[sample['i']] = observation
        for item in event['units']:
            origin = matched_indices.get(item['i'])
            if origin is None:
                continue
            for field, stage in (('unblocked_units', 'full'), ('unblocked_rmeta_units', 'rmeta')):
                for index in item.get(field, []):
                    destination = matched_indices.get(index)
                    if destination is not None:
                        edges.append({'invocation': invocation, 'variant': origin['variant'],
                                      'warmup': origin['warmup'], 'stage': stage,
                                      'origin': origin['package'], 'origin_features': origin['features'],
                                      'destination': destination['package'],
                                      'destination_features': destination['features'],
                                      'origin_duration_ms': origin['duration_ms'],
                                      'destination_duration_ms': destination['duration_ms']})
    if summary.get('samples') != samples or summary.get('missing') != unknown_samples:
        raise ValueError('timing summary does not match observed samples')
    matched.sort(key=lambda row: (-row['duration_ms'], row['package'], row['invocation']))
    edges.sort(key=lambda edge: (edge['invocation'], edge['origin'], edge['destination'], edge['stage']))
    return {'status': 'measured_partial_identity', 'sampled_invocations': samples,
            'unknown_invocations': len(invocations) - samples,
            'matches': matched[:100], 'matched_rebuilt_libraries': len(matched),
            'unknown_rebuilt_libraries': sum(len(items) for items in local.values()) - len(matched),
            'measured_library_duration_ms_sum': sum(row['duration_ms'] for row in matched),
            'duration_sum_is_wall_clock': False,
            'observed_library_unblock_count': len(edges),
            'observed_library_unblocks': edges[:100],
            'unblock_evidence': 'observed_cargo_timing_edges_not_complete_dag'}



def default_token_candidates(units, invocations):
    """Locate observed default-token splits, never infer resolver equivalence."""
    groups = defaultdict(lambda: {False: [], True: []})
    for unit in units:
        inv = invocations[unit['invocation']]
        if (inv['warmup'] or not unit['local'] or not library(unit)
                or unit['compile_kind'] not in ('host', 'target')
                or not isinstance(unit.get('target_triple'), str)
                or not unit['target_triple'] or not unit.get('fingerprint')):
            continue
        features = set(unit['features'])
        key = canonical({
            'package': unit['package'], 'target': unit['target'],
            'kind': sorted(unit['kind']), 'crate_types': sorted(unit['crate_types']),
            'profile': unit['profile'], 'compile_kind': unit['compile_kind'],
            'target_triple': unit['target_triple'],
            'features_without_default': sorted(features - {'default'}),
        })
        groups[key]['default' in features].append(unit)

    def summarize(side):
        variants = sorted({invocations[u['invocation']]['variant'] for u in side})
        fingerprints = sorted({u['fingerprint'] for u in side})
        return {'observations': len(side), 'fresh': sum(u['fresh'] for u in side),
                'rebuilt': sum(not u['fresh'] for u in side),
                'variants': variants[:30], 'variant_count': len(variants),
                'fingerprints': fingerprints[:30], 'fingerprint_count': len(fingerprints)}

    candidates = []
    for key, sides in groups.items():
        without, with_default = sides[False], sides[True]
        if not without or not with_default:
            continue
        # Require at least one cross-variant pair with different fingerprints.
        # Count rather than enumerate pairs to keep work linear in observations.
        pairs = Counter((invocations[u['invocation']]['variant'], u['fingerprint'])
                        for u in with_default)
        variants = Counter()
        fingerprints = Counter()
        for (variant, fingerprint), count in pairs.items():
            variants[variant] += count
            fingerprints[fingerprint] += count
        if not any(len(with_default) - variants[v] - fingerprints[f] + pairs[v, f] > 0
                   for u in without
                   for v, f in [(invocations[u['invocation']]['variant'], u['fingerprint'])]):
            continue
        candidates.append(dict(json.loads(key), without_default=summarize(without),
                               with_default=summarize(with_default),
                               evidence='same_observed_layout_default_token_difference',
                               dependency_closure_equivalent=None))
    candidates.sort(key=lambda row: (-(row['without_default']['rebuilt']
                                       + row['with_default']['rebuilt']),
                                      canonical(row)))
    return {'count': len(candidates), 'candidates': candidates[:50],
            'complete_resolver_equivalence_proven': False}


def same_config_fingerprint_candidates(units, invocations, measured_durations, *, successful):
    """Find cross-variant fingerprint splits with identical observed layout/features.

    This is diagnostic evidence only: dependency closure, compiler inputs and
    whether a rebuild is avoidable are still unknown. Count measured costs
    before truncating presentation lists; missing timings stay unknown.
    """
    if not successful:
        return {'status': 'run_not_successful', 'count': 0, 'candidates': [],
                'duration_sum_is_wall_clock': False}
    groups = defaultdict(list)
    for unit in units:
        if (invocations[unit['invocation']]['warmup'] or not unit['local'] or not library(unit)
                or unit['compile_kind'] not in ('host', 'target')
                or not isinstance(unit.get('target_triple'), str) or not unit['target_triple']
                or not unit.get('fingerprint')):
            continue
        key = canonical({'package': unit['package'], 'target': unit['target'],
                         'kind': sorted(unit['kind']), 'crate_types': sorted(unit['crate_types']),
                         'profile': unit['profile'], 'compile_kind': unit['compile_kind'],
                         'target_triple': unit['target_triple'], 'features': sorted(unit['features'])})
        groups[key].append(unit)

    def summarize(observations):
        rebuilt = [u for u in observations if not u['fresh']]
        measured = [measured_durations[id(u)] for u in rebuilt if id(u) in measured_durations]
        variants = sorted({invocations[u['invocation']]['variant'] for u in observations})
        return {'observations': len(observations), 'fresh': len(observations) - len(rebuilt),
                'rebuilt': len(rebuilt), 'measured_rebuilt': len(measured),
                'unknown_rebuilt': len(rebuilt) - len(measured),
                'measured_duration_ms_sum': sum(measured) if measured else None,
                'variants': variants[:30], 'variant_count': len(variants)}

    candidates = []
    for key, observations in groups.items():
        by_fingerprint = defaultdict(list)
        for unit in observations:
            by_fingerprint[unit['fingerprint']].append(unit)
        summary = summarize(observations)
        if len(by_fingerprint) < 2 or summary['variant_count'] < 2:
            continue
        detail = [dict(fingerprint=fp, **summarize(items))
                  for fp, items in by_fingerprint.items()]
        detail.sort(key=lambda row: (-(row['measured_duration_ms_sum'] or 0),
                                     -row['rebuilt'], row['fingerprint']))
        candidates.append(dict(json.loads(key), **summary,
                               fingerprint_count=len(detail),
                               rebuilt_fingerprint_count=sum(row['rebuilt'] > 0 for row in detail),
                               fingerprints=detail[:30],
                               evidence='same_observed_layout_and_features_distinct_fingerprints',
                               dependency_closure_equivalent=None))
    candidates.sort(key=lambda row: (-(row['measured_duration_ms_sum'] or 0),
                                     -row['rebuilt'], canonical(row)))
    return {'status': 'observed_candidates', 'count': len(candidates),
            'candidates': candidates[:50], 'duration_sum_is_wall_clock': False,
            'complete_resolver_equivalence_proven': False}


def analyze(rows, cold=None, timing_rows=None):
    if (not isinstance(rows, list) or len(rows) < 2 or len(rows) > MAX_ROWS
            or any(not isinstance(row, dict) for row in rows)):
        raise ValueError('invalid unit observations')
    header, footer = rows[0], rows[-1]
    if header.get('event') != 'run' or header.get('schema_version') != 1:
        raise ValueError('missing unit run header')
    complete = footer.get('event') == 'summary' and footer.get('complete') is True
    weights, weight_status = cold_weights(cold, header)
    invocations, finished = {}, {}
    units = []
    current = None
    for row in rows[1:]:
        event = row.get('event')
        if event == 'summary':
            if row is not footer:
                raise ValueError('summary must be last')
        elif event == 'invocation':
            key = row.get('id')
            if type(key) is not int or key < 1 or key in invocations or current is not None:
                raise ValueError('invalid invocation ordering')
            if not isinstance(row.get('variant'), str) or type(row.get('warmup')) is not bool:
                raise ValueError('invalid invocation descriptor')
            invocations[key] = row
            current = key
        elif event == 'invocation_end':
            key = row.get('id')
            if key != current or key not in invocations:
                raise ValueError('invalid invocation end')
            finished[key] = row
            current = None
        elif event == 'unit':
            validate_unit(row)
            if row.get('invocation') != current or current not in invocations:
                raise ValueError('unit outside invocation')
            units.append(row)
        else:
            raise ValueError('unknown unit observation event')
    complete = (complete and current is None and set(invocations) == set(finished)
                and footer.get('dropped') == 0 and footer.get('events') == len(rows) - 1)
    counts = defaultdict(Counter)
    groups = defaultdict(list)
    matched = total_weight = fresh_weight = library_total = identity_eligible = 0
    for unit in units:
        inv = invocations[unit['invocation']]
        kind = 'library' if library(unit) else 'other'
        scope = 'local' if unit['local'] else 'dependency'
        key = (unit['invocation'], scope, kind)
        counts[key]['fresh' if unit['fresh'] else 'rebuilt'] += 1
        if not inv['warmup'] and unit['local'] and kind == 'library':
            library_total += 1
            identity = weight_identity(unit, inv)
            identity_eligible += identity is not None
            weight = weights.get(identity)
            if weight is not None:
                matched += 1
                total_weight += weight
                fresh_weight += weight if unit['fresh'] else 0
        if not inv['warmup'] and kind == 'library':
            key = (unit['package'], unit['target'], tuple(sorted(unit['kind'])),
                   canonical(unit['profile']))
            groups[key].append(unit)
    splits = []
    for key, observations in groups.items():
        features = {tuple(sorted(u['features'])) for u in observations}
        variants = {invocations[u['invocation']]['variant'] for u in observations}
        if len(features) > 1 and len(variants) > 1:
            splits.append({'package': key[0], 'target': key[1],
                           'kind': list(key[2]), 'profile': json.loads(key[3]),
                           'features': [list(v) for v in sorted(features)],
                           'variants': sorted(variants),
                           'rebuilt_events': sum(not u['fresh'] for u in observations),
                           'evidence': 'observed_feature_difference_not_equivalence'})
    splits.sort(key=lambda row: (-row['rebuilt_events'], row['package'], row['target']))
    # A partial set of exact matches is a useful diagnostic, not a
    # denominator for the entire local library population.
    successful = (complete and footer.get('build_success') is True
                  and bool(invocations)
                  and all(type(end.get('exit_code')) is int and end['exit_code'] == 0
                          for end in finished.values()))
    if not complete:
        coverage_status = 'incomplete_run'
    elif not successful:
        coverage_status = 'unsuccessful_run'
    elif weight_status != 'matched_environment':
        coverage_status = weight_status
    elif library_total == 0:
        coverage_status = 'no_observations'
    elif matched == 0:
        coverage_status = 'unmatched'
    elif matched < library_total:
        coverage_status = 'partial'
    else:
        coverage_status = 'complete'
    matched_ratio = fresh_weight / total_weight if successful and total_weight else None
    measured_durations = {}
    timing_evidence = correlate_timings(header, invocations, finished, units, timing_rows,
                                        complete=complete, measured_durations=measured_durations)
    return {
        'schema_version': 1, 'complete': complete,
        'build_success': footer.get('build_success') if footer.get('event') == 'summary' else None,
        'environment': {key: header.get(key) for key in ENV_KEYS},
        'invocation_counts': [
            {'invocation': key[0], 'variant': invocations[key[0]]['variant'],
             'warmup': invocations[key[0]]['warmup'], 'scope': key[1], 'kind': key[2],
             'fresh': value['fresh'], 'rebuilt': value['rebuilt']}
            for key, value in sorted(counts.items())],
        'observed_feature_split_count': len(splits), 'split_candidates': splits[:50],
        'default_token_split_evidence': default_token_candidates(units, invocations),
        'weight_status': weight_status, 'local_library_observations': library_total,
        'cold_weight_matches': matched,
        'cold_weight_identity_eligible': identity_eligible,
        'cold_weight_identity_unknown': library_total - identity_eligible,
        'cold_weight_coverage_status': coverage_status,
        'cold_weight_unmatched': library_total - matched,
        'cold_weight_observation_coverage': matched / library_total if library_total else None,
        'weighted_library_fresh_matched_only': matched_ratio,
        'weighted_library_fresh': matched_ratio if coverage_status == 'complete' else None,
        'timing_evidence': timing_evidence,
        'same_config_fingerprint_evidence': same_config_fingerprint_candidates(
            units, invocations, measured_durations, successful=successful),
        'critical_path_saved_seconds': None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('observations', type=Path)
    parser.add_argument('--cold-weights', type=Path)
    parser.add_argument('--timings', type=Path, help='paired timings.jsonl from the same producer run')
    args = parser.parse_args()
    try:
        cold = None
        if args.cold_weights:
            with args.cold_weights.open('rb') as stream:
                raw = stream.read(MAX_BYTES + 1)
            if len(raw) > MAX_BYTES:
                raise ValueError('cold weights exceed byte limit')
            cold = json.loads(raw)
        result = analyze(load_rows(args.observations), cold,
                         load_rows(args.timings) if args.timings else None)
    except (OSError, ValueError, KeyError, TypeError, RecursionError) as error:
        parser.exit(2, f'unit diagnostics rejected: {type(error).__name__}: {error}\n')
    print(json.dumps(result, sort_keys=True, indent=2))
    return 0


if __name__ == '__main__':
    sys.exit(main())
