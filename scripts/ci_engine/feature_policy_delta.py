"""Conservative, declaration-only feature policy delta classification.

dark: #8397 — do not route CI on this result until the trusted planner,
feature inventory checker and independent platform obligations are wired.
"""

from __future__ import annotations

import json
from pathlib import PurePosixPath

_FACT_LENGTHS = {
    'feature': 4,
    'feature-token': 5,
    'internal-optional': 8,
    'internal-no-default': 8,
    'internal-dependency-feature': 9,
}
_ENTRY_KEYS = {'fact', 'state', 'reason', 'owner_role', 'issue', 'exit_condition'}


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate JSON key')
        result[key] = value
    return result


def _reject_constant(value):
    raise ValueError('non-finite JSON constant')


def _canonical(value):
    return json.dumps(value, sort_keys=True, allow_nan=False, separators=(',', ':'))


def _decode(blob):
    doc = json.loads(blob, object_pairs_hook=_unique_object, parse_constant=_reject_constant)
    if (not isinstance(doc, dict)
            or set(doc) != {'revision', 'feature_policy', 'rules', 'source_rules'}
            or type(doc['revision']) is not int or doc['revision'] != 1
            or not isinstance(doc['rules'], list) or not isinstance(doc['source_rules'], list)):
        raise ValueError('unsupported architecture registry')
    policy = doc['feature_policy']
    if (not isinstance(policy, dict) or set(policy) != {'revision', 'entries'}
            or type(policy['revision']) is not int or policy['revision'] != 1
            or not isinstance(policy['entries'], list)):
        raise ValueError('unsupported feature policy')
    entries = {}
    for entry in policy['entries']:
        if (not isinstance(entry, dict) or set(entry) != _ENTRY_KEYS
                or entry['state'] not in ('active', 'pending')
                or type(entry['issue']) is not int or entry['issue'] <= 0
                or any(not isinstance(entry[k], str) or not entry[k].strip()
                       for k in ('reason', 'owner_role', 'exit_condition'))):
            raise ValueError('unsupported feature policy entry')
        fact = entry['fact']
        if (not isinstance(fact, list) or not fact
                or any(not isinstance(v, str) or not v or '*' in v for v in fact)
                or _FACT_LENGTHS.get(fact[0]) != len(fact)):
            raise ValueError('unsupported feature fact')
        for index in (2,) if fact[0] in ('feature', 'feature-token') else (2, 4):
            value = fact[index]
            path = PurePosixPath(value)
            if (path.is_absolute() or path.name != 'Cargo.toml' or '..' in path.parts
                    or '\\' in value or path.as_posix() != value):
                raise ValueError('invalid manifest identity')
        if tuple(fact) in entries:
            raise ValueError('duplicate feature fact')
        entries[tuple(fact)] = entry
    return _canonical({k: v for k, v in doc.items() if k != 'feature_policy'}), entries


def classify_feature_policy_delta(trusted_blob, comparisons):
    """Return (retired, consumed) exact facts, or None for unchanged/unsupported.

    All inputs are immutable registry JSON blobs acquired by the trusted caller.
    A pending approval must exist unchanged in the trusted registry and in the
    before tree. This checks only structural eligibility, never actual manifest
    inventory, platform applicability, or authorization to narrow a plan.
    """
    try:
        trusted_rules, trusted = _decode(trusted_blob)
        retired, consumed = set(), set()
        for before_blob, after_blob in comparisons:
            before_rules, before = _decode(before_blob)
            after_rules, after = _decode(after_blob)
            if before_rules != trusted_rules or after_rules != trusted_rules:
                return None
            if set(after) - set(before):
                return None
            if list(after) != [fact for fact in before if fact in after]:
                return None
            for fact, old in before.items():
                if fact not in after:
                    if old['state'] != 'active' or trusted.get(fact) != old:
                        return None
                    retired.add(fact)
                    continue
                new = after[fact]
                if new == old:
                    continue
                if (old['state'] != 'pending' or trusted.get(fact) != old
                        or new != dict(old, state='active')):
                    return None
                consumed.add(fact)
        if retired & consumed or not (retired or consumed):
            return None
        return tuple(sorted(retired)), tuple(sorted(consumed))
    except (ValueError, TypeError, KeyError, UnicodeError, RecursionError, OverflowError):
        return None
