#!/usr/bin/env python3
"""Exercise retention and API failures without credentials or remote mutations."""
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch
from urllib.error import HTTPError

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('maintenance', Path(__file__).resolve().parents[1] / 'ci-cache-maintenance.py')
maintenance = importlib.util.module_from_spec(spec)
spec.loader.exec_module(maintenance)

PREFIX = 'formal-workspace-v2-ubuntu24-X64-1.96.0-nightly-2025-12-11-'
START = '2026-10-19T09:00:00Z'


def cache(number, *, compatibility='a', size=560_000_000, created=None, accessed=None, **overrides):
    created = created or f'2026-10-19T08:{number % 60:02d}:00Z'
    result = {'id': number, 'key': f'{PREFIX}{compatibility * 64}-{number:040x}',
              'ref': 'refs/heads/main', 'version': 'v1', 'size_in_bytes': size,
              'created_at': created, 'last_accessed_at': accessed or created}
    result.update(overrides)
    return result


def api_with(*snapshots):
    api = Mock()
    api.list_caches.side_effect = list(snapshots)
    api.list_active_runs.return_value = []
    api.delete_cache.return_value = True
    return api


def rust_cache(number, namespace, *, environment='a', dependencies='b', **overrides):
    return cache(number, key=f'v0-rust-{namespace}-Linux-x64-{environment * 8}-{dependencies * 8}',
                 **overrides)


def active_run(number=42, *, created='2026-10-19T07:00:00Z', status='in_progress', **overrides):
    result = dict(id=number, created_at=created, status=status, head_sha=f'{number:040x}',
                  path='.github/workflows/rust.yml', repository={'full_name': 'nil-studio/oasis7'})
    result.update(overrides)
    return result


class RetentionTests(unittest.TestCase):
    def plan(self, entries, **kwargs):
        return maintenance.plan_retention(entries, entries[-1]['key'], START, **kwargs)

    def test_sha_snapshots_stop_accumulating_within_one_compatibility(self):
        entries = [cache(i) for i in range(1, 7)]
        plan = self.plan(entries)
        self.assertEqual(plan['protected_ids'], [5, 6])
        self.assertEqual({item['id'] for item in plan['delete']}, {1, 2, 3, 4})
        self.assertEqual(plan['projected_bytes'], 1_120_000_000)

    def test_old_compatibility_groups_have_no_resident_allowance_below_the_budget(self):
        entries = [cache(1, compatibility='b'), cache(2, compatibility='c'), cache(3), cache(4)]
        plan = self.plan(entries)
        self.assertEqual([item['id'] for item in plan['delete']], [1, 2])
        self.assertEqual(plan['projected_bytes'], 1_120_000_000)
        self.assertLessEqual(plan['projected_bytes'], maintenance.FORMAL_MAX_BYTES)

    def test_old_active_run_protects_caches_accessed_before_the_current_run(self):
        entries = [cache(1, compatibility='b', created='2026-10-19T06:00:00Z',
                         accessed='2026-10-19T07:30:00Z'), cache(2), cache(3)]
        plan = self.plan(entries, active_runs=[active_run()])
        self.assertEqual(plan['delete'], [])
        self.assertIn(1, plan['protected_ids'])
        self.assertEqual(plan['protection_started_at'], '2026-10-19T07:00:00Z')

    def test_old_run_finishing_late_preserves_newer_run_even_with_new_compatibility(self):
        entries = [cache(1), cache(2),
                   cache(3, compatibility='b', created='2026-10-19T09:10:00Z'),
                   cache(4, created='2026-10-19T09:20:00Z')]
        plan = self.plan(entries, max_bytes=1)
        self.assertTrue({2, 3, 4}.issubset(plan['protected_ids']))
        self.assertEqual([item['id'] for item in plan['delete']], [1])
        self.assertGreater(plan['protected_over_budget_bytes'], 0)

    def test_equal_timestamp_recent_access_and_incomplete_upload_are_protected(self):
        entries = [cache(1, compatibility='b', accessed=START),
                   cache(2, compatibility='c', created=START),
                   cache(3, size=0), cache(4), cache(5)]
        plan = self.plan(entries, max_bytes=1)
        self.assertEqual(plan['delete'], [])
        self.assertEqual(plan['protected_ids'], [1, 2, 3, 4, 5])

    def test_other_refs_unknown_keys_and_other_families_are_never_deleted(self):
        outsiders = [cache(11, ref='refs/pull/4/merge'), cache(12, ref='refs/tags/v1.0.0'),
                     cache(13, key='formal-workspace-v2-ubuntu24-lookalike'),
                     cache(14, key='v0-rust-ci-full-regression-trusted-v2-Linux-x64-env-deps')]
        entries = [cache(1), *outsiders, cache(2), cache(3)]
        plan = self.plan(entries, max_bytes=1)
        self.assertEqual([item['id'] for item in plan['delete']], [1])
        summary = maintenance.inventory_summary(entries)
        self.assertEqual(summary['total_count'], len(entries))
        self.assertEqual(summary['total_bytes'], sum(item['size_in_bytes'] for item in entries))
        self.assertTrue(any(group['family'] == 'unknown' for group in summary['groups']))

    def test_current_must_be_present_complete_and_unique_across_versions(self):
        current = cache(3)
        bad_lists = [[cache(1)], [cache(1), current, dict(current, id=4, version='v2')],
                     [cache(1), dict(current, size_in_bytes=0)]]
        for entries in bad_lists:
            with self.subTest(entries=entries), self.assertRaises(maintenance.MaintenanceError):
                maintenance.plan_retention(entries, current['key'], START)

    def test_recovery_point_requires_matching_cache_version(self):
        entries = [cache(1), cache(2, version='v2'), cache(3)]
        plan = self.plan(entries, max_bytes=1)
        self.assertEqual(plan['protected_ids'], [1, 3])
        self.assertEqual([item['id'] for item in plan['delete']], [2])

    def test_invalid_api_fields_cannot_produce_a_deletion_plan(self):
        for override in ({'id': True}, {'size_in_bytes': -1}, {'created_at': 'bad'},
                         {'last_accessed_at': '2026-10-19T08:00:00'}, {'version': ''}):
            with self.subTest(override=override), self.assertRaises(maintenance.MaintenanceError):
                self.plan([cache(1, **override), cache(2), cache(3)])

    def test_dry_run_never_deletes(self):
        entries = [cache(1), cache(2), cache(3)]
        api = api_with(entries)
        report = maintenance.maintain(api, entries[-1]['key'], START)
        self.assertEqual(report['status'], 'dry-run')
        self.assertEqual(len(report['plan']['delete']), 1)
        api.delete_cache.assert_not_called()

    def test_second_inventory_can_cancel_deletion_after_recent_access(self):
        first = [cache(1), cache(2), cache(3), cache(4)]
        second = [dict(first[0], last_accessed_at=START), *first[1:]]
        api = api_with(first, second, [second[0], *second[2:]])
        report = maintenance.maintain(api, first[-1]['key'], START, apply=True)
        api.delete_cache.assert_called_once_with(2)
        self.assertEqual(report['deleted_ids'], [2])
        self.assertEqual(report['after']['total_count'], 3)

    def test_second_inventory_cannot_expand_deletions_or_reuse_changed_identity(self):
        first = [cache(1), cache(2), cache(3)]
        second = [dict(first[0], version='v2'), cache(10, compatibility='b'), *first[1:]]
        api = api_with(first, second, second)
        report = maintenance.maintain(api, first[-1]['key'], START, apply=True)
        api.delete_cache.assert_not_called()
        self.assertEqual(report['deleted_ids'], [])

    def test_later_inventory_failure_or_missing_current_causes_zero_deletes(self):
        entries = [cache(1), cache(2), cache(3)]
        changed_current = [*entries[:-1], dict(entries[-1], id=30, version='replacement')]
        for failure in (maintenance.MaintenanceError('page two failed'), entries[:-1], changed_current):
            with self.subTest(failure=failure):
                api = api_with(entries, failure, entries)
                report = maintenance.maintain(api, entries[-1]['key'], START, apply=True)
                api.delete_cache.assert_not_called()
                self.assertEqual(report['status'], 'skipped')
                self.assertTrue(report['warnings'])
                self.assertIsNone(report['after'])

    def test_delete_error_stops_remaining_ids_and_readback_is_observed(self):
        entries = [cache(i) for i in range(1, 6)]
        api = api_with(entries, entries, entries[1:])
        api.delete_cache.side_effect = [True, maintenance.MaintenanceError('HTTP 403')]
        report = maintenance.maintain(api, entries[-1]['key'], START, apply=True)
        self.assertEqual([call.args[0] for call in api.delete_cache.call_args_list], [1, 2])
        self.assertEqual(report['deleted_ids'], [1])
        self.assertEqual(report['status'], 'partial')
        self.assertEqual(report['after']['total_count'], 4)
        self.assertTrue(report['warnings'])

    def test_already_evicted_ids_and_unavailable_readback_are_not_claimed_as_reclaimed_bytes(self):
        entries = [cache(1), cache(2), cache(3)]
        api = api_with(entries, entries, maintenance.MaintenanceError('readback unavailable'))
        api.delete_cache.return_value = False
        report = maintenance.maintain(api, entries[-1]['key'], START, apply=True)
        self.assertEqual(report['already_absent_ids'], [1])
        self.assertEqual(report['deleted_ids'], [])
        self.assertIsNone(report['after'])
        self.assertIn('unknown', maintenance.render_summary(report).lower())

    def test_repeat_application_is_idempotent(self):
        remaining = [cache(2), cache(3)]
        api = api_with(remaining, remaining, remaining)
        report = maintenance.maintain(api, remaining[-1]['key'], START, apply=True)
        api.delete_cache.assert_not_called()
        self.assertEqual(report['after']['total_bytes'], 1_120_000_000)


class WorkspaceRetentionTests(unittest.TestCase):
    @staticmethod
    def entry(number, name='ecs', compatibility='a', **changes):
        prefix = {'ecs': 'ecs-workspace-v2', 'ordinary': 'ordinary-workspace-v2-' + 'f' * 64,
                  'formal': 'formal-workspace-v3', 'formal-debug': 'formal-debug-workspace-v1',
                  'formal-endpoint': 'formal-endpoint-workspace-v1'}[name]
        return cache(number, key=f'{prefix}-{compatibility * 64}-{number:040x}', **changes)

    def test_confirmed_third_ecs_generation_keeps_current_and_recovery(self):
        entries = [self.entry(i) for i in (1, 2, 3)]
        report = maintenance.maintain(api_with(entries, entries, entries[1:]),
                                      entries[-1]['key'], START, apply=True)
        self.assertEqual(report['status'], 'completed')
        self.assertEqual(report['deleted_ids'], [1])
        self.assertEqual(report['plan']['protected_ids'], [2, 3])

    def test_formal_component_retention_does_not_retire_the_other_component_or_legacy(self):
        debug = [self.entry(i, 'formal-debug', size=100) for i in (1, 2, 3)]
        endpoint = [self.entry(i, 'formal-endpoint', size=100) for i in (4, 5, 6)]
        legacy = [self.entry(i, 'formal', size=100) for i in (7, 8, 9)]
        entries = debug + endpoint + legacy
        for selected, expected in (([debug[-1]['key']], {1}),
                                   ([endpoint[-1]['key']], {4}),
                                   ([debug[-1]['key'], endpoint[-1]['key']], {1, 4})):
            with self.subTest(selected=selected):
                plan = maintenance.plan_retention(entries, selected, START)
                self.assertEqual({item['id'] for item in plan['delete']}, expected)

    def test_split_formal_recovery_keeps_each_complete_anchor(self):
        entries = [self.entry(1, 'formal', size=100),
                   self.entry(2, 'formal-debug', size=100),
                   self.entry(3, 'formal-endpoint', size=100)]
        plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=1,
            verified_head_sha=f'{99:040x}', is_ancestor=lambda older, newer: True)
        self.assertEqual(plan['delete'], [])
        self.assertEqual(set(plan['workspace_recovery']['recovery_ids']), {1, 2, 3})

    def test_multiple_explicit_families_preserve_every_unanchored_family(self):
        formal = [cache(1), self.entry(2, 'formal'), self.entry(3, 'formal')]
        ordinary = [self.entry(i, 'ordinary', size=100) for i in (4, 5, 6)]
        ecs = [self.entry(i) for i in (7, 8, 9)]
        entries = [*formal, *ordinary, *ecs]
        keys = [formal[-1]['key'], ordinary[-1]['key']]
        plan = maintenance.plan_retention(entries, keys, START)
        self.assertEqual({item['id'] for item in plan['delete']}, {1, 4})
        self.assertEqual(set(plan['families']), {'formal', 'ordinary'})
        self.assertTrue({2, 3, 5, 6}.issubset(plan['protected_ids']))

    def test_each_anchor_must_be_complete_unique_and_stable(self):
        formal = self.entry(3, 'formal')
        ordinary = self.entry(6, 'ordinary')
        entries = [self.entry(1, 'formal'), formal, ordinary]
        keys = [formal['key'], ordinary['key']]
        for second in (entries[:-1], [*entries[:-1], dict(ordinary, size_in_bytes=0)],
                       [*entries, dict(ordinary, id=60, version='other')],
                       [*entries[:-1], dict(ordinary, id=60)]):
            with self.subTest(second=second):
                api = api_with(entries, second)
                result = maintenance.maintain(api, keys, START, apply=True)
                self.assertEqual(result['status'], 'skipped')
                api.delete_cache.assert_not_called()

    def test_ambiguous_same_family_anchors_are_rejected(self):
        entries = [self.entry(i) for i in (1, 2, 3)]
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.plan_retention(entries, [entry['key'] for entry in entries], START)

    def test_duplicate_same_anchor_is_idempotent_and_empty_anchors_are_report_only(self):
        entries = [self.entry(i) for i in (1, 2, 3)]
        key = entries[-1]['key']
        plan = maintenance.plan_retention(entries, [key, key], START)
        self.assertEqual(plan['current_keys'], [key])
        self.assertEqual(plan['current_key'], key)
        api = api_with(entries)
        report = maintenance.maintain(api, [])
        self.assertEqual(report['status'], 'dry-run')
        self.assertIsNone(report['plan'])
        self.assertEqual(report['before']['total_bytes'], sum(entry['size_in_bytes'] for entry in entries))
        api.list_active_runs.assert_not_called()
        api.delete_cache.assert_not_called()
        self.assertEqual(maintenance.maintain(api, [], START, apply=True)['status'], 'skipped')
        api.delete_cache.assert_not_called()

    def test_legacy_ecs_migration_preserves_activity_unknown_schemas_and_other_refs(self):
        old = self.entry(1)
        old['key'] = old['key'].replace('ecs-workspace-v2-', 'ecs-workspace-v1-')
        entries = [old, dict(old, id=10, last_accessed_at=START), dict(old, id=11, size_in_bytes=0),
                   dict(old, id=12, ref='refs/pull/1/merge'), dict(old, id=13, key=old['key'] + '-extra'),
                   self.entry(2), self.entry(3)]
        plan = maintenance.plan_retention(entries, entries[-1]['key'], START)
        self.assertEqual([entry['id'] for entry in plan['delete']], [1])
        self.assertEqual(plan['protected_ids'], [2, 3, 10, 11])

    def test_each_family_retains_its_budget_and_protected_excess(self):
        # Keep both protected generations over the resident budget when the
        # configured upload ceiling changes; the retention contract is unchanged.
        upload = maintenance.policy.FAMILIES['ordinary']['max_upload_bytes']
        entries = [self.entry(1, 'ordinary', size=upload + 1),
                   self.entry(2, 'ordinary', size=upload + 1), self.entry(3, size=1)]
        plan = maintenance.plan_retention(entries, [entries[1]['key'], entries[2]['key']], START)
        self.assertEqual(plan['families']['ordinary']['max_bytes'], 2 * upload)
        self.assertEqual(plan['families']['ecs']['max_bytes'], 3 * 1024 ** 3)
        self.assertEqual(plan['protected_over_budget_bytes'], 2)
        self.assertEqual(plan['delete'], [])

    def test_revalidation_across_families_can_only_shrink_candidates(self):
        first = [*(self.entry(i, 'formal') for i in (1, 2, 3)),
                 *(self.entry(i, 'ordinary', size=100) for i in (4, 5, 6))]
        second = [dict(first[0], last_accessed_at=START), *first[1:],
                  self.entry(7, 'ordinary', compatibility='b', size=100)]
        api = api_with(first, second, [entry for entry in second if entry['id'] != 4])
        result = maintenance.maintain(api, [first[2]['key'], first[5]['key']], START, apply=True)
        self.assertEqual(result['deleted_ids'], [4])
        api.delete_cache.assert_called_once_with(4)


class BootstrapTests(unittest.TestCase):
    def test_one_complete_recovery_per_retired_prefix_and_cache_version(self):
        entries = [cache(1), cache(2), cache(3, compatibility='b'), cache(4, compatibility='b'),
                   cache(5, version='v2'), cache(6, version='v2')]
        plan = maintenance.plan_bootstrap(entries, START)
        self.assertEqual([item['id'] for item in plan['delete']], [1, 3, 5])
        self.assertEqual(plan['retired_schemas']['recovery_ids'], [2, 4, 6])
        self.assertEqual(plan['protected_ids'], [2, 4, 6])
        self.assertEqual(plan['current_keys'], [])
        api = api_with(entries, entries, [entries[i] for i in (1, 3, 5)])
        result = maintenance.maintain(api, run_started_at=START, bootstrap=True, apply=True)
        self.assertEqual(result['status'], 'completed')
        self.assertEqual(result['deleted_ids'], [1, 3, 5])
        self.assertEqual(result['stable_recovery_ids'], [2, 4, 6])
        self.assertIn('retired', maintenance.render_summary(result).lower())

    def test_current_schemas_unknown_hashes_and_other_refs_have_no_bootstrap_deletion(self):
        entries = [cache(1), cache(2),
                   *(WorkspaceRetentionTests.entry(i, name) for i, name in
                     ((3, 'formal'), (4, 'ordinary'), (5, 'ecs'))),
                   rust_cache(6, 'ci-shared-native-trusted-v4'),
                   rust_cache(7, 'ci-shared-native-trusted-v4', environment='c'),
                   cache(8, ref='refs/pull/1/merge'), cache(9, ref='refs/tags/v1.0.0'),
                   cache(10, key=cache(10)['key'] + '-extra')]
        plan = maintenance.plan_bootstrap(entries, START)
        self.assertEqual([item['id'] for item in plan['delete']], [1])
        self.assertEqual(plan['retired_schemas']['managed_count'], 2)

    def test_known_retired_ecs_schema_is_bounded_per_compatibility(self):
        entries = [WorkspaceRetentionTests.entry(i) for i in (1, 2)]
        entries = [dict(item, key=item['key'].replace('ecs-workspace-v2-', 'ecs-workspace-v1-'))
                   for item in entries]
        plan = maintenance.plan_bootstrap(entries, START)
        self.assertEqual([item['id'] for item in plan['delete']], [1])
        self.assertEqual(plan['retired_schemas']['recovery_ids'], [2])

    def test_activity_incomplete_and_single_recovery_are_preserved(self):
        entries = [cache(1, accessed=START), cache(2, size=0), cache(3), cache(4),
                   cache(5, compatibility='b')]
        plan = maintenance.plan_bootstrap(entries, START)
        self.assertEqual([item['id'] for item in plan['delete']], [3])
        self.assertEqual(plan['protected_ids'], [1, 2, 4, 5])
        active = maintenance.plan_bootstrap(entries, START, active_runs=[active_run()])
        self.assertEqual(active['delete'], [])
        self.assertEqual(active['protection_started_at'], '2026-10-19T07:00:00Z')
        self.assertEqual(maintenance.plan_bootstrap([cache(1, size=0)], START)['delete'], [])

    def test_timestamp_ties_and_ambiguous_exact_keys_block_the_affected_group(self):
        for ambiguous in ([cache(1, created='2026-10-19T08:03:00Z'), cache(2), cache(3)],
                          [cache(1), cache(2), dict(cache(2), id=3, version='v2')],
                          [cache(1), cache(2), dict(cache(2), id=3)]):
            with self.subTest(ambiguous=ambiguous):
                entries = [*ambiguous, cache(4, compatibility='b'), cache(5, compatibility='b')]
                plan = maintenance.plan_bootstrap(entries, START)
                self.assertEqual([item['id'] for item in plan['delete']], [4])
                self.assertTrue(plan['retired_schemas']['blocked_groups'])
                self.assertTrue({1, 2, 3}.issubset(plan['protected_ids']))

    def test_recovery_identity_must_survive_both_complete_inventories(self):
        first = [cache(1), cache(2), cache(3)]
        for second in (first[:-1], [*first[:-1], dict(first[-1], version='other')],
                       [*first[:-1], dict(first[-1], size_in_bytes=0)],
                       [*first[:-1], dict(first[-1], created_at='2026-10-19T08:04:00Z')],
                       [*first, cache(4)]):
            with self.subTest(second=second):
                api = api_with(first, second, second)
                result = maintenance.maintain(api, run_started_at=START, bootstrap=True, apply=True)
                api.delete_cache.assert_not_called()
                self.assertEqual(result['deleted_ids'], [])

    def test_revalidation_only_shrinks_candidates_and_protects_new_activity(self):
        first = [cache(1), cache(2), cache(3)]
        second = [dict(first[0], last_accessed_at=START), *first[1:],
                  cache(10, compatibility='b'), cache(11, compatibility='b')]
        api = api_with(first, second, [item for item in second if item['id'] != 2])
        result = maintenance.maintain(api, run_started_at=START, bootstrap=True, apply=True)
        self.assertEqual(result['deleted_ids'], [2])
        api.delete_cache.assert_called_once_with(2)
        api = api_with(first, [dict(first[0], version='other'), *first[1:]], first)
        result = maintenance.maintain(api, run_started_at=START, bootstrap=True, apply=True)
        self.assertEqual(result['deleted_ids'], [2])

    def test_partial_inventory_or_activity_api_failure_defers_all_deletions(self):
        entries = [cache(1), cache(2)]
        for failure_at in ('first inventory', 'second inventory', 'first active', 'second active'):
            with self.subTest(failure_at=failure_at):
                error = maintenance.MaintenanceError('incomplete API observation')
                snapshots = [entries, entries, entries]
                if 'inventory' in failure_at:
                    snapshots[0 if failure_at.startswith('first') else 1] = error
                api = api_with(*snapshots)
                if 'active' in failure_at:
                    api.list_active_runs.side_effect = [error] if failure_at.startswith('first') else [[], error]
                result = maintenance.maintain(api, run_started_at=START, bootstrap=True, apply=True)
                self.assertEqual(result['status'], 'skipped')
                api.delete_cache.assert_not_called()

    def test_bootstrap_preserves_native_namespaces_even_with_complete_replacement(self):
        old = rust_cache(1, 'ci-full-regression-trusted-v2')
        new = rust_cache(2, 'ci-shared-native-trusted-v4')
        entries = [old, new, cache(3), cache(4)]
        api = api_with(entries, entries, entries[1:])
        result = maintenance.maintain(api, run_started_at=START, bootstrap=True, apply=True)
        self.assertEqual(result['deleted_ids'], [3])
        self.assertEqual(result['stable_replacement_ids'], {})
        second = [old, dict(new, version='changed'), *entries[2:]]
        api = api_with(entries, second, second)
        result = maintenance.maintain(api, run_started_at=START, bootstrap=True, apply=True)
        self.assertEqual(result['deleted_ids'], [3])

    def test_bootstrap_dry_run_is_read_only_and_apply_requires_a_boundary(self):
        entries = [cache(1), cache(2)]
        api = api_with(entries)
        result = maintenance.maintain(api, run_started_at=START, bootstrap=True)
        self.assertEqual(result['status'], 'dry-run')
        self.assertEqual([item['id'] for item in result['plan']['delete']], [1])
        api.delete_cache.assert_not_called()
        for key, boundary in ((None, None), (entries[-1]['key'], START)):
            api = api_with(entries)
            result = maintenance.maintain(api, key, boundary, bootstrap=True, apply=True)
            self.assertEqual(result['status'], 'skipped')
            api.list_caches.assert_not_called()
            api.delete_cache.assert_not_called()


class DependencyRetentionTests(unittest.TestCase):
    NAMESPACES = ('ci-shared-native-trusted-v4', 'oasis7-ecs-native-linux-ecs-v2',
                  'ci-formal-debug-deps-trusted-v1', 'ci-formal-endpoint-deps-trusted-v1')

    def test_component_image_namespaces_cannot_replace_other_images_linkers_or_versions(self):
        namespaces = (
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        )
        for namespace in namespaces:
            with self.subTest(namespace=namespace):
                entries = [self.dependency(1, namespace), self.dependency(2, namespace),
                           self.dependency(3, namespace, environment='b'),
                           self.dependency(4, namespace, version='other'),
                           self.dependency(5, maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE)]
                plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=1)
                self.assertEqual([entry['id'] for entry in plan['delete']], [1])
                self.assertEqual(set(plan['dependencies']['recovery_ids']), {2, 3, 4, 5})

    def test_release_web_image_and_legacy_host_recovery_remain_separate(self):
        image = 'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64'
        host = 'release-packages-web-wasm-trusted-v3'
        entries = [self.dependency(1, image), self.dependency(2, host)]
        plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=1)
        self.assertEqual(plan['delete'], [])
        self.assertEqual(set(plan['dependencies']['recovery_ids']), {1, 2})

    def test_formal_dependency_profiles_cannot_replace_one_another_or_shared_native(self):
        entries = [self.dependency(i, namespace) for i, namespace in enumerate(
            ('ci-formal-debug-deps-trusted-v1', 'ci-formal-endpoint-deps-trusted-v1',
             'ci-shared-native-trusted-v4'), start=1)]
        plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=1)
        self.assertEqual(plan['delete'], [])
        self.assertEqual(set(plan['dependencies']['recovery_ids']), {1, 2, 3})

    @staticmethod
    def dependency(number, namespace='ci-shared-native-trusted-v4', *, environment='a', **changes):
        return cache(number, key=f'v0-rust-{namespace}-Linux-x64-{environment * 8}-{number:08x}', **changes)

    @staticmethod
    def plan(entries, bootstrap, **kwargs):
        if bootstrap:
            return maintenance.plan_bootstrap(entries, START, **kwargs)
        anchor = WorkspaceRetentionTests.entry(90, 'ordinary')
        return maintenance.plan_retention([*entries, anchor], anchor['key'], START, **kwargs)

    @staticmethod
    def apply(first, second, after, bootstrap, active=None):
        if not bootstrap:
            anchor = WorkspaceRetentionTests.entry(90, 'ordinary')
            first, second, after = [*first, anchor], [*second, anchor], [*after, anchor]
        api = api_with(first, second, after)
        if active is not None:
            api.list_active_runs.side_effect = active
        report = maintenance.maintain(api, None if bootstrap else anchor['key'], START,
                                      bootstrap=bootstrap, apply=True)
        return api, report

    def test_each_namespace_environment_and_version_keeps_its_own_latest_complete_snapshot(self):
        for bootstrap in (True, False):
            # The old bootstrap API remains restricted to its original two
            # namespaces. Current workflow startup uses full recovery mode.
            namespaces = self.NAMESPACES[:2] if bootstrap else self.NAMESPACES
            for namespace in namespaces:
                with self.subTest(bootstrap=bootstrap, namespace=namespace):
                    entries = [self.dependency(1, namespace), self.dependency(2, namespace),
                               self.dependency(3, namespace, environment='b'),
                               self.dependency(4, namespace, environment='b'),
                               self.dependency(5, namespace, version='other'),
                               self.dependency(6, namespace, version='other')]
                    plan = self.plan(entries, bootstrap)
                    self.assertEqual([entry['id'] for entry in plan['delete']], [1, 3, 5])
                    self.assertEqual(plan['dependencies']['recovery_ids'], [2, 4, 6])
                    self.assertEqual(plan['dependencies']['protected_ids'], [2, 4, 6])
                    after = [entries[i] for i in (1, 3, 5)]
                    api, report = self.apply(entries, entries, after, bootstrap)
                    self.assertEqual(report['deleted_ids'], [1, 3, 5])
                    self.assertEqual(report['deleted_dependency_ids'], [1, 3, 5])
                    self.assertEqual(report['deleted_workspace_ids'], [])
                    self.assertEqual(report['stable_dependency_recovery_ids'], [2, 4, 6])
                    self.assertEqual([call.args[0] for call in api.delete_cache.call_args_list], [1, 3, 5])

    def test_allowlist_requires_exact_main_linux_x64_and_two_eight_hex_hashes(self):
        valid = [self.dependency(1), self.dependency(2)]
        outsider = self.dependency(10)
        variants = [dict(outsider, ref='refs/pull/4/merge'), dict(outsider, ref='refs/tags/v1'),
                    self.dependency(10, 'unregistered-trusted-v3'),
                    dict(outsider, key=outsider['key'].replace('Linux-x64', 'Linux-arm64')),
                    dict(outsider, key=outsider['key'].replace('Linux-x64', 'Windows-x64')),
                    dict(outsider, key=outsider['key'].replace('aaaaaaaa', 'aaaaaaa')),
                    dict(outsider, key=outsider['key'].replace('0000000a', '000000a')),
                    dict(outsider, key=outsider['key'].replace('0000000a', '0000000g')),
                    dict(outsider, key=outsider['key'] + '-extra'),
                    WorkspaceRetentionTests.entry(10, 'ordinary'),
                    WorkspaceRetentionTests.entry(10, 'formal'), WorkspaceRetentionTests.entry(10, 'ecs')]
        entries = [*valid, *(dict(entry, id=20 + i) for i, entry in enumerate(variants))]
        for bootstrap in (True, False):
            with self.subTest(bootstrap=bootstrap):
                plan = self.plan(entries, bootstrap)
                self.assertEqual([entry['id'] for entry in plan['dependencies']['delete']], [1])
                self.assertEqual(plan['dependencies']['managed_count'], 2)
                if bootstrap:
                    self.assertEqual([entry['id'] for entry in plan['delete']], [1])

    def test_activity_zero_bytes_and_only_complete_recovery_are_never_deleted(self):
        entries = [self.dependency(1, accessed=START), self.dependency(2, size=0),
                   self.dependency(3), self.dependency(4), self.dependency(5, environment='b')]
        for bootstrap in (True, False):
            with self.subTest(bootstrap=bootstrap):
                plan = self.plan(entries, bootstrap)
                self.assertEqual([entry['id'] for entry in plan['dependencies']['delete']], [3])
                self.assertEqual(plan['dependencies']['protected_ids'], [1, 2, 4, 5])
                active = self.plan(entries, bootstrap, active_runs=[active_run()])
                self.assertEqual(active['dependencies']['delete'], [])
                self.assertEqual(active['protection_started_at'], '2026-10-19T07:00:00Z')
                empty = self.plan([self.dependency(1, size=0)], bootstrap)
                self.assertEqual(empty['dependencies']['delete'], [])
                self.assertEqual(empty['dependencies']['recovery_ids'], [])

    def test_timestamp_ties_and_exact_key_ambiguity_hold_only_the_affected_groups(self):
        for first in ([self.dependency(1, created='2026-10-19T08:03:00Z'), self.dependency(2), self.dependency(3)],
                      [self.dependency(1), self.dependency(2), dict(self.dependency(2), id=3, version='v2')],
                      [self.dependency(1), self.dependency(2), dict(self.dependency(2), id=3)]):
            entries = [*first, self.dependency(4, environment='b'), self.dependency(5, environment='b')]
            for bootstrap in (True, False):
                with self.subTest(first=first, bootstrap=bootstrap):
                    plan = self.plan(entries, bootstrap)
                    self.assertEqual([entry['id'] for entry in plan['delete']], [4])
                    self.assertTrue(plan['dependencies']['blocked_groups'])
                    self.assertTrue({1, 2, 3}.issubset(plan['dependencies']['protected_ids']))

    def test_missing_changed_or_new_recovery_anchor_prevents_group_deletion(self):
        first = [self.dependency(1), self.dependency(2), self.dependency(3)]
        variations = [first[:-1], [*first[:-1], dict(first[-1], version='other')],
                      [*first[:-1], dict(first[-1], id=30)],
                      [*first[:-1], dict(first[-1], size_in_bytes=0)],
                      [*first[:-1], dict(first[-1], size_in_bytes=1)],
                      [*first[:-1], dict(first[-1], created_at='2026-10-19T08:04:00Z')],
                      [*first, self.dependency(4)], [*first, dict(first[-1], id=30, version='other')]]
        for second in variations:
            for bootstrap in (True, False):
                with self.subTest(second=second, bootstrap=bootstrap):
                    api, report = self.apply(first, second, second, bootstrap)
                    api.delete_cache.assert_not_called()
                    self.assertEqual(report['deleted_dependency_ids'], [])

    def test_candidate_intersection_identity_and_new_activity_only_shrink_mutations(self):
        first = [self.dependency(1), self.dependency(2), self.dependency(3)]
        second = [dict(first[0], last_accessed_at=START), *first[1:],
                  self.dependency(10, environment='b'), self.dependency(11, environment='b')]
        for bootstrap in (True, False):
            with self.subTest(bootstrap=bootstrap):
                api, report = self.apply(first, second, [item for item in second if item['id'] != 2], bootstrap)
                self.assertEqual(report['deleted_dependency_ids'], [2])
                api.delete_cache.assert_called_once_with(2)
                changed = [dict(first[0], size_in_bytes=1), *first[1:]]
                api, report = self.apply(first, changed, [changed[0], changed[2]], bootstrap)
                self.assertEqual(report['deleted_dependency_ids'], [2])
                api, report = self.apply(first, first, first, bootstrap, active=[[], [active_run()]])
                api.delete_cache.assert_not_called()
                self.assertEqual(report['deleted_dependency_ids'], [])

    def test_either_inventory_or_active_run_failure_prevents_all_dependency_deletes(self):
        entries = [self.dependency(1), self.dependency(2)]
        for bootstrap in (True, False):
            for failure_at in ('first inventory', 'second inventory', 'first active', 'second active'):
                with self.subTest(bootstrap=bootstrap, failure_at=failure_at):
                    anchor = WorkspaceRetentionTests.entry(90, 'ordinary')
                    observed = entries if bootstrap else [*entries, anchor]
                    snapshots = [observed, observed, observed]
                    error = maintenance.MaintenanceError('incomplete API observation')
                    if 'inventory' in failure_at:
                        snapshots[0 if failure_at.startswith('first') else 1] = error
                    api = api_with(*snapshots)
                    if 'active' in failure_at:
                        api.list_active_runs.side_effect = [error] if failure_at.startswith('first') else [[], error]
                    result = maintenance.maintain(api, None if bootstrap else anchor['key'], START,
                                                  bootstrap=bootstrap, apply=True)
                    self.assertEqual(result['status'], 'skipped')
                    api.delete_cache.assert_not_called()

    def test_namespace_retirement_and_dependency_redundancy_preserve_the_recovery_anchor(self):
        old = rust_cache(1, 'ci-full-regression-trusted-v2')
        entries = [old, self.dependency(2), self.dependency(3)]
        for bootstrap in (True, False):
            with self.subTest(bootstrap=bootstrap):
                expected = [2] if bootstrap else [1, 2]
                after = [entry for entry in entries if entry['id'] not in expected]
                api, report = self.apply(entries, entries, after, bootstrap)
                self.assertEqual(report['deleted_ids'], expected)
                self.assertEqual(report['deleted_dependency_ids'], [2])
                self.assertEqual(report['deleted_namespace_ids'], [] if bootstrap else [1])
                self.assertIn(3, report['plan']['dependencies']['protected_ids'])
                self.assertNotIn(3, [entry['id'] for entry in report['plan']['retired_namespaces']['delete']])
                self.assertEqual(report['stable_dependency_recovery_ids'], [3])

    def test_summary_separates_plans_from_successful_dependency_workspace_and_namespace_deletes(self):
        entries = [self.dependency(1), self.dependency(2), cache(3), cache(4), cache(5),
                   rust_cache(6, 'ci-full-regression-trusted-v2')]
        api = api_with(entries, entries, [entries[i] for i in (1, 3, 4, 5)])
        api.delete_cache.side_effect = [True, False, maintenance.MaintenanceError('HTTP 403')]
        report = maintenance.maintain(api, entries[4]['key'], START, apply=True)
        self.assertEqual(report['status'], 'partial')
        self.assertEqual(report['deleted_ids'], [1])
        self.assertEqual(report['already_absent_ids'], [3])
        self.assertEqual(report['deleted_dependency_ids'], [1])
        self.assertEqual(report['deleted_workspace_ids'], [])
        self.assertEqual(report['deleted_namespace_ids'], [])
        summary = maintenance.render_summary(report)
        self.assertIn('Dependency snapshots', summary)
        self.assertIn('dependency: [1]; workspace: []; retired namespaces: []', summary)
        self.assertIn('Planned bytes are not measured reclamation', summary)


class RetiredNamespaceTests(unittest.TestCase):
    migrations = {
        'ci-shared-native-trusted-v3': 'ci-shared-native-trusted-v4',
        'ci-full-regression-trusted-v2': 'ci-shared-native-trusted-v4',
        **{f'release-packages-release-gate-{shard}-trusted-v2': 'ci-shared-native-trusted-v4'
           for shard in ('runtime-core', 'runtime-support', 'runtime-sync', 'soak')},
        'release-packages-web-wasm-trusted-v2': 'release-packages-web-wasm-trusted-v3',
        'oasis7-ecs-native-linux-packaging-v1': 'oasis7-ecs-native-linux-ecs-v2',
        'oasis7-ecs-native-linux-ecs-v1': 'oasis7-ecs-native-linux-ecs-v2',
        'ci-ordinary-image-f121df903f97527a7097134d39f25822c46a3775152768a9cbd591fe65ee987c':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-714b3f428097659c56639b37083269f04a67f1dcbde56cdcef501a7b18d3c7a8':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-33c05cc739031fe501ec946fe88c1bce664c0c7dacba2ed7499b31e6ca4571bd':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-d0654390e7ca8f91c131590ea831b9ea4f2984df43862c2ba7346c8aa3c92e92':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-0b13d0b5ba9051617eb6ab77a5af324f066af79bb2753d664b780535c2fe13a3':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-822b05e151a77828e600b742ac3ec80449fbc41be107fcd724b20ce01a5afbf2':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-cdc889675ddb97eb24bb13bf1f49722efb4750d2a01094b8676996c4f95f46c6':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-d35b866df7219a041165b3da463865465f8c3ab481a315c2b9a5afe23c92cecc':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-bc886637f7bf153dfb60df5c8f56e82949a8f4d9ec2ffd571750eae2fe1a795f':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-components-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-components-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-components-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-57c5784d5c038fbd43037bdf2b6c1bdaed3a5e4433354b21a5eee39797da3aa6':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-wasm-build-5e3dc8fb747a34365bee2111549e2f81c00dbc78e418d98c2bef8d5c8821d35c':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-wasm-build-a6e7dfa8d470523269307e814d3d7e23d7c7f70e8a36c996edbedfad7323780b':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-bcd9594800f20b3cbf015cfb0a2b7ee521ba4433e06961516e392f2664783adf':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-package-runtime-9b6b5e9dc7d503d4c1ad98b05291fa7b1d3d8537de514505c18afe307c60780b':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-package-runtime-b11500c84ee7dbbe0334361784b7fe56a28b3002d738b4347bfaf4a7153b183f':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-1fdcfa0cf785b53080b6e9d1518b17b3c5e14b6605824138520d96d7de3f73f5':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'ci-rust-release-web-c1f5148d4b671f0a79531f563266d3a2c3f01e69b481288782e5f67eedb787ef':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'ci-rust-release-web-3b9962679f4ac2f5a22ae7e22e17985fe8fa220127be5172560869f9e4d23c02':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-068f6982d684c23a39e4b52e56f35f307da388c5893c7837c10b5882ec7dd9fb':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-676a45c38095a2c94d3cb359544974943b0ca4bf5249c7937e758cbccb7dc0d0':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-f82ed31030868c2df156d9a6b678e178bf5fd55e2ba4a103402695132413731d':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-0ef40b72abb6374efbb3817fe9f4bf6b9a1603c87de17e7b614623f9fabdde19':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-38fa5cf05b07dce99dd5ccba8cc93f14e2e0f1ed0f24cf2ee885c7dca0aa40e2':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-76a98251fa3f46201acdbc569b640a310ec2a0602377383a59a2c71d3e0488bc':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-1736ef5c44873cb7162f306acc99f85925a90938b603541137ef63200366249f':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-ea4818a73ce27a815172ccb52e65653850cdf40ea06fc2318d4ce41f5618f947':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-d8fc7b966e931de83594030ffcb77f65cdaab3ec1d70f3445c44540878c97e7b':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-098efa0b715c5ff6dcd6ca3f445bba5803954c04b92176264fd833f733383188':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-package-runtime-24235ad808a0785f0fc881efd0ec241bb461bc23ee2f6c4de87f0fbf6e144e04':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-c1bf7a7e97dfc77004f957dc0ca3b89f06508bee4985fc276b69feec3fe1a78b':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'ci-rust-wasm-build-2eb093d12f816412378099d49263ebf2160f1dadc969601d241486583deb8bac':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'hosted-login-linux-x86-64-ci-rust-build-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-d61c0b8676834eb65bb83faaa8783703587d22e17c9706abdae682de6982b757-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-full-regression-208280010b30a8700cf439cd75240c82baded41ea03ea64b7775e1fed77f6762-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-formal-debug-deps-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-ec707b5b4b78e77e3e04e199aba71887330910776da56b642f498e85be5d25e3':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-package-runtime-6189a66e4726a72874f542c8096df518e9c84421e1a4288c3103bf55a94752ea':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-a353a9ff408443b74e75d899b9f7ecd4b4ff478ddf6ef29b9d2d7b388f666d1f':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'ci-rust-wasm-build-32088e5f8fb0f1f3619c17276f992ca51dd23dc2b6e9fe3b6fd816122d499bcb':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'hosted-login-linux-x86-64-ci-rust-build-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-394c5e13de54519b9e525c85a1317d834452a4a712b2173a407516364c3a5832':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-package-runtime-6177008e082daed6a13eee474fbe229c4051e626cc36fceb5235db58b9522829':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-b3048bd6023e45e3cd686178574fabf5c064e50f079f5bd5a8d2d49131ce2e1d':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'ci-rust-wasm-build-fce7e8448bd37e49e86331c8965c77f66b0d0b41a0bd4ac698d98f8c43bbbd84':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'hosted-login-linux-x86-64-ci-rust-build-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-cb950a06f21d6fa6f04c1084b7507706e54e991e9dddde13c1e683597c3ae374-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-ordinary-image-3ce82bb5ced58ad8034d2e68f6a5e18dead5379a10c925b514feb2bef76944c7':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-eab066ffac2c4efb02a50a0b041cb9c1ab8cecf1398d522d6a6cc7ce13fb7d25':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-b82c6a5e3a8776f05793a0814b991497a51583e43aaa32d8652f3888cae283c6':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-0178f5c625ca3e1a816c0f13f402c5f23aa93ee675a113d61e6e742b7b9d57b7':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-ff94536c694c8e5ceb0105ded899ffe6633b1af0816981225e44bc344fecc296-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-ordinary-image-41840a98040170a1c38da249c6e0673d06d56fdc37a04c7c07bf11fe452be542':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-build-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-fefdc6b65eb225295eefbc3ae96188bc3c35c1fddc5c1a08c13d999d65bcf460':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-17b37dd25cc07deceb403f315b0fc3752421e51e8b5ba4787d9b7885b4ed6589':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-release-web-cff632540869b58e080b09d22b13218498034fda019fd5327e9da7fe2e0e8ce0':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-3f6f8d4cdbf89ab1826de7b089d5cbe1c18a3e1b559612c48db5b20d032b7575-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-build-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-ordinary-image-43b1947a9f5f2aade48713c17cacfa94a974a4ae2beb9109717c7e2aa975aa93':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-ff97610913643acc35ef33fa36ad75d615df2536abbb45609b80e86558b4610f-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-build-components-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-934d63924a0223abc49f6a9353ff5dddd2d36be2eed9ac891a3946c1829bc84d':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-a5e52c88121f152ee9cb3a13c68883620719fd89c4acd3ec4b076bdb6d93b352':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-viewer-0fd5eb8ae5d030fa81e95778f93d67b429990748718ba8dadc4bb2da16e6de7a':
            'ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-release-web-fb2595eb37b9236e7387ba4da6f17cef942f8ab85b722f92e7843380e318d5e2':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-package-native-linux-x64-packaging-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-7770a165373461eb883e6cc4075018e112bbdeed9328c9f4be64125e9f8404e1':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-6f1f3d81ac63fde2e11572af68f12fbd6c22e75977cb90c345b31bbd3fedc367-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-build-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-716c363c299a0c7ff5f3c5368f28f033bbcd4ea68d9dc134f1a1580d664c8623':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-7d284330b8393bb840ffe7cfc3af550e7d7d55e2f0649369505eee5242d587ab':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-viewer-ba6be97a2abd42265427dc31f27acbf9e371a4b85737ed905bb1056e1dff8cf6':
            'ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-release-web-4cf1cfe044cf59c8823ff36d233e8b3390c9cd9be0fc36e9cc21441baa18c436':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-package-native-linux-x64-packaging-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-6d290529ce98adeb965c2f160137dc2bbf626820f3187d2682b81c41e14b801c':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-1a6598d1e5d1b9885c00dc06fea588697b5a111bedc7af04737d4882e4bdeb5d-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-build-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-edcb58c4eff21404b190c57dd43ece58631ffd4e5f25804a194e8d81b53a4714':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-ce17182606b77898aa3abe809e0e5b5ed7ab50678790b91f138e7ed64d88a0dc':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-viewer-d60ae932ee2afea3e1cf76b2aa04f77cef34b3ada0ca1969ff4a3b9012cf1224':
            'ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-release-web-13e399d89558c7adc8418ce61dfcc619b19c29cd55764eccb34314a9b9fe9882':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-package-native-linux-x64-packaging-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-2a86cc1409166de7dc2a62d174262ba9bd780df7b743b4288a3be46ab35ed0dc-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-release-web-5a58ad02d1380e0156f59a2482e3bc22cdea90628ef5c9b3cbd929938447d704':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'ci-rust-build-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-package-native-linux-x64-packaging-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-7a8197da2c0d5622db261699856abfc335c6792f409f9c50495343efe5fe7d10':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-80393e83cfc505932688273cc39946379c1a020999b5f1fefc9815bb4d599704-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-build-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-f77de433e2a68b4039808d7b587201d3966013bb845a66c96fbe95baeeebd3eb':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-cdb42de121a5bcbb0234398f38b926db27aa40618f26f951515063e2470f5ffd':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-viewer-faaf405440e74c3591891d21bb0c22a5fd06e97aa7a9ce498af815df5673efed':
            'ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-ecs-native-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-debug-deps-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-release-web-f89650763c08c7f3020e5af63a1a8b9a35985fad10c13eaf28ce190a3ee415a2':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-package-native-linux-x64-packaging-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
            'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
            'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b':
            'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
            'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616':
            'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1':
            'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
        'ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
            maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
            'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae':
            'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e':
            'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55':
            'ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
            'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
            'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    }

    def test_only_enumerated_namespaces_retire_after_their_replacement_exists(self):
        self.assertEqual(self.migrations, maintenance.RETIRED_NAMESPACES)
        self.assertTrue(set(maintenance.DEPENDENCY_PLATFORMS).isdisjoint(maintenance.RETIRED_NAMESPACES))
        self.assertLessEqual(set(maintenance.RETIRED_NAMESPACES.values()), set(maintenance.DEPENDENCY_PLATFORMS))
        for old, new in self.migrations.items():
            with self.subTest(old=old):
                entries = [rust_cache(1, old), rust_cache(2, new), cache(3)]
                plan = maintenance.plan_retention(entries, entries[-1]['key'], START)
                self.assertEqual([entry['id'] for entry in plan['delete']], [1])
                self.assertEqual(plan['delete'][0]['replacement_family'], new)

    def test_structural_image_digest_predecessors_retire_and_pre_evict_without_manual_enumeration(self):
        unenumerated_viewer = 'ci-rust-viewer-' + '9' * 64
        active_viewer = next(ns for ns in maintenance.DEPENDENCY_PLATFORMS if ns.startswith('ci-rust-viewer-'))
        unenumerated_full = 'ci-rust-full-regression-' + '8' * 64 + '-native-v1'
        active_full = next(ns for ns in maintenance.DEPENDENCY_PLATFORMS if ns.startswith('ci-rust-full-regression-'))
        self.assertNotIn(unenumerated_viewer, maintenance.RETIRED_NAMESPACES)
        self.assertNotIn(unenumerated_full, maintenance.RETIRED_NAMESPACES)

        for old_ns, new_ns in ((unenumerated_viewer, active_viewer), (unenumerated_full, active_full)):
            with self.subTest(old_ns=old_ns):
                old_entry = rust_cache(1, old_ns, size=2_000_000_000)
                new_entry = rust_cache(2, new_ns, size=2_000_000_000)
                anchor = cache(3)
                # 1) Replacement-verified retirement in retention & maintain(apply=True).
                ret_plan = maintenance.plan_retention([old_entry, new_entry, anchor], anchor['key'], START)
                self.assertEqual([e['id'] for e in ret_plan['delete']], [1])
                self.assertEqual(ret_plan['delete'][0]['replacement_family'], new_ns)

                api = api_with([old_entry, new_entry], [old_entry, new_entry], [new_entry])
                api.request.return_value = {'max_cache_size_gb': 30}
                rep = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                                           repository_budget_bytes=30_000_000_000)
                self.assertEqual(rep['status'], 'completed')
                self.assertEqual(rep['deleted_namespace_ids'], [1])

                # 2) High-watermark pre-eviction before replacement exists when pool is above 30GB - 6GB.
                active_other = rust_cache(10, active_viewer if old_ns == unenumerated_full else active_full,
                                          size=23_500_000_000)
                pre_plan = maintenance.plan_recovery(
                    [old_entry, active_other], START, repository_limit_bytes=30_000_000_000,
                )
                self.assertEqual([e['id'] for e in pre_plan['delete']], [1])
                self.assertEqual(pre_plan['delete'][0]['reason'], 'high-watermark retired image pre-eviction')

        # 3) Negative boundaries: unknown stem, non-64-hex suffix, non-main ref, or active digest never derive retirement.
        for bad_family in (
            'ci-unknown-stem-' + '9' * 64,
            'ci-rust-viewer-9999',
            'ci-rust-viewer-' + '9' * 64 + '-unknown-v2',
            active_viewer,
        ):
            self.assertIsNone(maintenance.retired_image_replacement(bad_family), bad_family)
        pr_entry = dict(rust_cache(99, unenumerated_viewer), ref='refs/pull/42/merge')
        self.assertNotIn(unenumerated_viewer, maintenance.effective_retired_namespaces([pr_entry]))

    def test_native_v4_retirement_preserves_each_environment_and_archive_version(self):
        old = rust_cache(1, 'ci-shared-native-trusted-v3')
        new = rust_cache(2, 'ci-shared-native-trusted-v4')
        current = cache(3)
        invalid = [[], [dict(new, size_in_bytes=0)], [dict(new, ref='refs/pull/1/merge')],
                   [rust_cache(2, 'ci-shared-native-trusted-v4', environment='b')],
                   [dict(new, version='another-archive')],
                   [dict(new, key=new['key'].replace('Linux-x64', 'Linux-arm64'))]]
        for replacements in invalid:
            with self.subTest(replacements=replacements):
                plan = maintenance.plan_retention([old, *replacements, current], current['key'], START)
                self.assertEqual(plan['delete'], [])
        for protected in (dict(old, last_accessed_at=START), dict(old, size_in_bytes=0)):
            plan = maintenance.plan_retention([protected, new, current], current['key'], START)
            self.assertEqual(plan['delete'], [])
        plan = maintenance.plan_retention([old, new, current], current['key'], START,
                                         active_runs=[active_run()])
        self.assertEqual(plan['delete'], [])

    def test_native_v4_retirement_revalidates_its_compatible_successor(self):
        old = rust_cache(1, 'ci-shared-native-trusted-v3')
        matching = rust_cache(2, 'ci-shared-native-trusted-v4')
        unrelated = rust_cache(3, 'ci-shared-native-trusted-v4', environment='b')
        current = cache(4)
        first = [old, matching, unrelated, current]
        for successors in ([], [dict(matching, size_in_bytes=0)],
                           [dict(matching, version='different')], [dict(matching, id=5)],
                           [dict(matching, size_in_bytes=matching['size_in_bytes'] + 1)]):
            with self.subTest(successors=successors):
                second = [old, *successors, unrelated, current]
                api = api_with(first, second, second)
                report = maintenance.maintain(api, current['key'], START, apply=True)
                self.assertEqual(report['deleted_ids'], [])
                api.delete_cache.assert_not_called()
        api = api_with(first, first, first[1:])
        report = maintenance.maintain(api, current['key'], START, apply=True)
        api.delete_cache.assert_called_once_with(1)
        self.assertEqual(report['deleted_ids'], [1])

    def test_missing_incomplete_other_ref_and_lookalike_replacements_do_not_authorize_retirement(self):
        old = rust_cache(1, 'oasis7-ecs-native-linux-packaging-v1')
        new = rust_cache(2, 'oasis7-ecs-native-linux-ecs-v2')
        invalid = [[], [dict(new, size_in_bytes=0)], [dict(new, ref='refs/pull/1/merge')],
                   [dict(new, key=new['key'] + '-extra')],
                   [dict(new, key=new['key'].replace('aaaaaaaa', 'aaaaaaa'))],
                   [dict(new, key=new['key'].replace('Linux-x64', 'Linux-arm64'))]]
        for replacements in invalid:
            with self.subTest(replacements=replacements):
                entries = [old, *replacements, cache(3)]
                plan = maintenance.plan_retention(entries, entries[-1]['key'], START)
                self.assertEqual(plan['delete'], [])

    def test_other_refs_unknown_namespaces_and_all_new_environment_keys_are_preserved(self):
        old = rust_cache(1, 'ci-full-regression-trusted-v2')
        new = rust_cache(2, 'ci-shared-native-trusted-v4')
        entries = [dict(old, ref='refs/tags/v1.0.0'), new,
                   rust_cache(3, 'ci-shared-native-trusted-v4', environment='c'),
                   rust_cache(4, 'unregistered-trusted-v2'),
                   dict(old, id=5, key=old['key'] + '-suffix'), cache(6)]
        plan = maintenance.plan_retention(entries, entries[-1]['key'], START)
        self.assertEqual(plan['delete'], [])
        families = {entry['family'] for entry in maintenance.inventory_summary(entries)['groups']}
        self.assertIn('rust/ci-shared-native-trusted-v4', families)
        self.assertEqual(maintenance.family(rust_cache(7, 'oasis7-ecs-native-linux-ecs-v2')['key']),
                         'rust/oasis7-ecs-native-linux-ecs-v2')

    def test_active_access_and_incomplete_old_cache_are_protected(self):
        entries = [rust_cache(1, 'ci-full-regression-trusted-v2',
                              created='2026-10-19T06:00:00Z', accessed='2026-10-19T07:30:00Z'),
                   rust_cache(2, 'ci-full-regression-trusted-v2', size=0),
                   rust_cache(3, 'ci-shared-native-trusted-v4'), cache(4)]
        plan = maintenance.plan_retention(entries, entries[-1]['key'], START,
                                          active_runs=[active_run()])
        self.assertEqual(plan['delete'], [])

    def test_replacement_identity_must_survive_both_inventories(self):
        old = rust_cache(1, 'oasis7-ecs-native-linux-packaging-v1')
        new = rust_cache(2, 'oasis7-ecs-native-linux-ecs-v2')
        first = [old, new, cache(3)]
        replacements = [[], [dict(new, version='v2')], [dict(new, size_in_bytes=0)],
                        [dict(new, size_in_bytes=new['size_in_bytes'] + 1)],
                        [rust_cache(4, 'oasis7-ecs-native-linux-ecs-v2', environment='c')]]
        for replacement in replacements:
            with self.subTest(replacement=replacement):
                second = [old, *replacement, first[-1]]
                api = api_with(first, second, second)
                report = maintenance.maintain(api, first[-1]['key'], START, apply=True)
                api.delete_cache.assert_not_called()
                self.assertEqual(report['deleted_ids'], [])

    def test_one_stable_replacement_is_enough_without_picking_a_newest_environment(self):
        old = rust_cache(1, 'release-packages-web-wasm-trusted-v2')
        replacement_a = rust_cache(2, 'release-packages-web-wasm-trusted-v3')
        replacement_b = rust_cache(3, 'release-packages-web-wasm-trusted-v3', environment='c')
        current = cache(4)
        first = [old, replacement_a, replacement_b, current]
        second = [old, replacement_a, dict(replacement_b, size_in_bytes=0), current]
        api = api_with(first, second, second[1:])
        report = maintenance.maintain(api, current['key'], START, apply=True)
        api.delete_cache.assert_called_once_with(1)
        self.assertEqual(report['deleted_ids'], [1])

    def test_later_replacement_and_later_active_run_cannot_expand_the_deletion_set(self):
        old = rust_cache(1, 'ci-full-regression-trusted-v2')
        new = rust_cache(2, 'ci-shared-native-trusted-v4')
        current = cache(3)
        first, second = [old, current], [old, new, current]
        api = api_with(first, second, second)
        report = maintenance.maintain(api, current['key'], START, apply=True)
        api.delete_cache.assert_not_called()
        self.assertEqual(report['deleted_ids'], [])

        api = api_with(second, second, second)
        api.list_active_runs.side_effect = [[], [active_run()]]
        report = maintenance.maintain(api, current['key'], START, apply=True)
        api.delete_cache.assert_not_called()
        self.assertEqual(report['deleted_ids'], [])

    def test_either_active_run_inventory_failure_prevents_all_deletes(self):
        entries = [rust_cache(1, 'ci-full-regression-trusted-v2'),
                   rust_cache(2, 'ci-shared-native-trusted-v4'), cache(3)]
        for snapshots in ([maintenance.MaintenanceError('active page two failed')],
                          [[], maintenance.MaintenanceError('active page two failed')]):
            with self.subTest(snapshots=snapshots):
                api = api_with(entries, entries, entries)
                api.list_active_runs.side_effect = snapshots
                report = maintenance.maintain(api, entries[-1]['key'], START, apply=True)
                api.delete_cache.assert_not_called()
                self.assertEqual(report['status'], 'skipped')
                self.assertTrue(report['warnings'])


class RecoveryTests(unittest.TestCase):
    entry = staticmethod(WorkspaceRetentionTests.entry)
    LIMIT = 10_000_000_000

    @staticmethod
    def observed_inventory():
        """Replay 2026-10-25 post-#5062 byte counts; identities/times are synthetic.

        The 15-entry, 9,394,586,444-byte snapshot came from the repository cache
        inventory after runs 40195821864 and 40199887081. This tests a quiet
        later maintenance window, not permission to delete those live IDs.
        """
        entries = [WorkspaceRetentionTests.entry(i, name, size=size) for i, name, size in (
            (1, 'ordinary', 674_443_658), (2, 'ordinary', 674_568_948),
            (3, 'formal', 705_744_026), (4, 'formal', 705_666_025),
            (5, 'formal', 705_655_691), (6, 'ecs', 897_049_399))]
        entries += [rust_cache(7, 'ci-shared-native-trusted-v4', size=2_463_911_046),
                    rust_cache(8, 'oasis7-ecs-native-linux-ecs-v2', size=722_718_920)]
        entries += [cache(i, key=key, size=size) for i, key, size in (
            (9, 'release-macos-fixture', 551_305_373),
            (10, 'release-windows-fixture', 594_105_718),
            (11, 'release-web-fixture', 578_693_347),
            (12, 'node-cache-fixture', 103_942_381), (13, 'wasm-bindgen-fixture', 8_685_766),
            (14, 'oasis7-cache-permission-sentinel-fixture', 287),
            (15, 'trunk-archive-fixture', 8_095_859))]
        return entries

    def plan(self, entries, **kwargs):
        return maintenance.plan_recovery(entries, START, repository_limit_bytes=self.LIMIT, **kwargs)

    def apply(self, first, second=None, after=None, **kwargs):
        api = api_with(first, first if second is None else second, first if after is None else after)
        api.request.return_value = {'max_cache_size_gb': 10}
        report = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                                      repository_budget_bytes=self.LIMIT, **kwargs)
        return api, report

    def test_existing_anchors_recover_unconfirmed_saves_and_default_two_generations(self):
        entries = [self.entry(i, 'formal') for i in (1, 2, 3)]
        api, report = self.apply(entries, after=entries[1:])
        self.assertEqual(report['status'], 'completed')
        self.assertEqual(report['deleted_workspace_ids'], [1])
        self.assertEqual(report['plan']['current_keys'], [])
        self.assertEqual(report['stable_workspace_recovery_ids'], [3])
        api.delete_cache.assert_called_once_with(1)
        summary = maintenance.render_summary(report)
        self.assertIn('rotation headroom', summary)
        self.assertIn('2,684,354,560', summary)

    def test_pressure_reclaims_only_extra_generations_until_target_is_met(self):
        entries = [self.entry(i, 'formal', size=100) for i in (1, 2, 3)]
        reserve = maintenance.policy.DEPENDENCY_ROTATION_HEADROOM_BYTES
        normal = maintenance.plan_recovery(entries, START, repository_limit_bytes=reserve + 200)
        pressure = maintenance.plan_recovery(entries, START, repository_limit_bytes=reserve + 199)
        self.assertEqual([entry['id'] for entry in normal['delete']], [1])
        self.assertEqual([entry['id'] for entry in pressure['delete']], [1, 2])
        self.assertEqual(pressure['rotation']['projected_headroom_deficit_bytes'], 0)
        self.assertEqual(pressure['workspace_recovery']['recovery_ids'], [3])

    def test_family_pressure_reclaims_extras_even_when_repository_has_free_space(self):
        # Keep two anchors below the policy budget and three generations above it.
        entry_size = maintenance.FORMAL_MAX_BYTES * 7 // 16
        entries = [self.entry(i, 'formal', compatibility=group, size=entry_size)
                   for i, group in ((1, 'a'), (2, 'a'), (3, 'b'), (4, 'b'))]
        plan = self.plan(entries)
        self.assertEqual([entry['id'] for entry in plan['delete']], [1, 3])
        self.assertEqual(plan['workspace_recovery']['recovery_ids'], [2, 4])
        self.assertEqual(plan['families']['formal']['projected_bytes'], 2 * entry_size)
        self.assertLess(plan['families']['formal']['projected_bytes'], maintenance.FORMAL_MAX_BYTES)
        remaining = [entries[1], entries[3]]
        admission = maintenance.policy.save_policy(remaining, self.entry(5, 'formal', compatibility='c')['key'],
                                                   798_904_222, self.LIMIT)
        self.assertTrue(admission['capacity_allowed'])

    def test_observed_inventory_full_upload_sequence_and_later_catch_up(self):
        entries = self.observed_inventory()
        self.assertEqual(maintenance.inventory_summary(entries)['total_bytes'], 9_394_586_444)
        plan = self.plan(entries)
        deleted = {entry['id'] for entry in plan['delete']}
        self.assertEqual(deleted, {1, 3, 4})
        remaining = [entry for entry in entries if entry['id'] not in deleted]
        api, report = self.apply(entries, after=remaining)
        self.assertEqual(report['after']['total_bytes'], 7_308_732_735)
        self.assertEqual(report['rotation_after']['available_repository_bytes'], 2_691_267_265)
        self.assertEqual(report['rotation_after']['headroom_deficit_bytes'], 0)
        for scope, upload in (('ordinary', 764_291_602), ('formal', 798_904_222)):
            key = self.entry(20, scope)['key']
            self.assertTrue(maintenance.policy.save_policy(remaining, key, upload, self.LIMIT)['capacity_allowed'])
            full = maintenance.policy.save_policy(remaining, key, upload, self.LIMIT,
                reserved_repository_bytes=maintenance.policy.DEPENDENCY_ROTATION_HEADROOM_BYTES)
            self.assertFalse(full['capacity_allowed'])
            self.assertEqual(full['reason'], 'dependency rotation headroom')
        # Exercise the unchanged final-archive admission with a sparse fixture:
        # only its actual file length matters at this checkpoint, not old sizes.
        spec = importlib.util.spec_from_file_location('rotation_admission',
            HERE / 'ci-rust-cache-admission.py')
        admission = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(admission)
        env = dict(GITHUB_ACTIONS='true', RUNNER_OS='Linux', RUNNER_ARCH='X64',
            GITHUB_REPOSITORY='nil-studio/oasis7', GITHUB_REF='refs/heads/main',
            GITHUB_SHA='a' * 40, GITHUB_WORKFLOW_SHA='a' * 40, GITHUB_RUN_ID='42',
            GITHUB_EVENT_NAME='schedule', GITHUB_JOB='shared-native-cache',
            GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/rust-cache.yml@refs/heads/main',
            OASIS7_DEPENDENCY_CACHE_FAMILY='shared-native',
            OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES=str(self.LIMIT))
        env['INPUT_SHARED-KEY'] = 'ci-shared-native-trusted-v4'
        client = Mock(repository='nil-studio/oasis7')
        client.list_caches.return_value = remaining
        run = dict(id=42, head_sha='a' * 40, head_branch='main', event='schedule',
                   path='.github/workflows/rust-cache.yml', repository={'full_name': 'nil-studio/oasis7'})
        client.request.side_effect = lambda method, path: run if path == '/actions/runs/42' else {'max_cache_size_gb': 10}
        with tempfile.TemporaryDirectory() as directory:
            payload = Path(directory) / 'cache.tzst'
            with payload.open('wb') as stream:
                stream.truncate(2_463_911_046)
            with patch.object(admission.subprocess, 'check_output', return_value='a' * 40):
                allowed = admission.check_archive(payload, env, client)
            self.assertFalse(allowed['allowed'])
            self.assertEqual(allowed['reason'], 'ordinary workspace headroom')
            self.assertEqual(allowed['projected_repository_bytes'], 9_772_643_781)
        newer = rust_cache(16, 'ci-shared-native-trusted-v4', dependencies='c', size=2_463_911_046)
        grown = [dict(entry, last_accessed_at=START) if entry['id'] == 7 else entry for entry in remaining]
        grown.append(newer)
        self.assertNotIn(7, [entry['id'] for entry in self.plan(grown)['delete']])
        later = maintenance.plan_recovery(grown, '2026-10-19T10:00:00Z', repository_limit_bytes=self.LIMIT)
        self.assertEqual([entry['id'] for entry in later['delete']], [7])
        client.delete_cache.assert_not_called()

    def test_each_prefix_version_and_other_ref_keep_their_own_recovery(self):
        entries = [self.entry(1, 'formal'), self.entry(2, 'formal'),
                   self.entry(3, 'formal', compatibility='b'), self.entry(4, 'formal', compatibility='b'),
                   self.entry(5, 'formal', version='v2'), self.entry(6, 'formal', version='v2'),
                   self.entry(7, 'formal', ref='refs/pull/1/merge'),
                   cache(8, key='formal-workspace-v3-lookalike')]
        plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=1)
        self.assertEqual({entry['id'] for entry in plan['delete']}, {1, 3, 5})
        self.assertEqual(plan['workspace_recovery']['recovery_ids'], [2, 4, 6])
        self.assertGreater(plan['rotation']['projected_headroom_deficit_bytes'], 0)

    def test_ambiguous_or_incomplete_groups_are_never_pressure_candidates(self):
        for changed in (lambda entries: [*entries, dict(entries[-1], id=4, version='other')],
                        lambda entries: [entries[0], dict(entries[1], created_at=entries[2]['created_at']), entries[2]],
                        lambda entries: [dict(entry, size_in_bytes=0) for entry in entries]):
            entries = changed([self.entry(i, 'formal') for i in (1, 2, 3)])
            plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=1)
            self.assertEqual(plan['delete'], [])
            self.assertTrue(plan['workspace_recovery']['blocked_groups'])

    def test_activity_and_zero_bytes_take_priority_over_headroom(self):
        entries = [self.entry(1, 'formal', size=0), self.entry(2, 'formal', accessed=START),
                   self.entry(3, 'formal')]
        plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=1)
        self.assertEqual(plan['delete'], [])
        plan = self.plan(self.observed_inventory(), active_runs=[active_run()])
        self.assertEqual(plan['delete'], [])
        self.assertGreater(plan['rotation']['projected_headroom_deficit_bytes'], 0)

    def test_anchor_changes_defer_the_entire_affected_group(self):
        first = [self.entry(i, 'formal') for i in (1, 2, 3)]
        for replacement in (None, dict(first[-1], size_in_bytes=0), dict(first[-1], version='other'),
                            dict(first[-1], size_in_bytes=1), dict(first[-1], created_at=START),
                            dict(first[-1], id=4)):
            with self.subTest(replacement=replacement):
                second = first[:-1] + ([] if replacement is None else [replacement])
                api, report = self.apply(first, second=second)
                self.assertEqual(report['deleted_ids'], [])
                api.delete_cache.assert_not_called()

    def test_revalidation_cannot_switch_to_another_preexisting_stable_anchor(self):
        entries = [self.entry(i, 'formal') for i in (1, 2, 3, 4)]
        api, report = self.apply(entries, second=entries[:-1], after=entries[:-1], current_key=entries[2]['key'])
        self.assertEqual(report['deleted_ids'], [])
        self.assertEqual(report['stable_workspace_recovery_ids'], [3])
        api.delete_cache.assert_not_called()

    def test_revalidation_may_only_shrink_and_activity_can_cancel_pressure(self):
        first = self.observed_inventory()
        second = [dict(entry, last_accessed_at=START) if entry['id'] in (1, 3, 4) else entry for entry in first]
        second.append(self.entry(20, 'formal', compatibility='d'))
        api, report = self.apply(first, second=second, after=second)
        api.delete_cache.assert_not_called()
        self.assertGreater(report['rotation_after']['headroom_deficit_bytes'], 0)

    def test_confirmed_current_is_required_to_retire_other_compatibilities(self):
        entries = [self.entry(1, 'ordinary', compatibility='b', size=100), self.entry(2, 'ordinary', size=100),
                   self.entry(3, 'ordinary', size=100)]
        self.assertEqual(self.plan(entries)['delete'], [])
        explicit = self.plan(entries, current_key=entries[-1]['key'])
        self.assertEqual([entry['id'] for entry in explicit['delete']], [1])
        pressure = maintenance.plan_recovery(entries, START, current_key=entries[-1]['key'], repository_limit_bytes=1)
        self.assertEqual([entry['id'] for entry in pressure['delete']], [1, 2])
        self.assertIn(3, pressure['protected_ids'])
        for invalid in ([*entries, dict(entries[-1], id=4, version='other')], entries[:-1],
                        [*entries[:-1], dict(entries[-1], size_in_bytes=0)]):
            with self.subTest(invalid=invalid), self.assertRaises(maintenance.MaintenanceError):
                self.plan(invalid, current_key=entries[-1]['key'])

    def test_older_exact_current_and_newest_compatible_anchor_both_survive_pressure(self):
        entries = [self.entry(i, 'formal') for i in (1, 2, 3)]
        plan = maintenance.plan_recovery(entries, START, current_key=entries[1]['key'], repository_limit_bytes=1)
        self.assertEqual([entry['id'] for entry in plan['delete']], [1])
        self.assertEqual(plan['workspace_recovery']['recovery_ids'], [2, 3])
        self.assertTrue({2, 3}.issubset(plan['protected_ids']))

    def test_quota_denial_is_narrow_and_partial_delete_readback_remains_truthful(self):
        entries = self.observed_inventory()
        for message, allowed in (('Resource not accessible by integration', True), ('API rate limit exceeded', False)):
            def quota(*args):
                error = HTTPError('https://api.github.com', 403, 'denied', {},
                                  io.BytesIO(json.dumps({'message': message}).encode()))
                raise maintenance.MaintenanceApiError('GET', error)
            api = api_with(entries, entries, entries)
            api.request.side_effect = quota
            report = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                                          repository_budget_bytes=self.LIMIT)
            self.assertEqual(report['status'], 'completed' if allowed else 'skipped')
            if allowed:
                self.assertEqual(report['capacity_before']['capacity_basis'], 'verified_configured_budget')
                self.assertIsNone(report['capacity_before']['live_repository_limit_bytes'])
            else:
                api.delete_cache.assert_not_called()
        api = api_with(entries, entries, maintenance.MaintenanceError('readback failed'))
        api.request.return_value = {'max_cache_size_gb': 10}
        api.delete_cache.side_effect = [True, maintenance.MaintenanceError('DELETE failed')]
        report = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                                      repository_budget_bytes=self.LIMIT)
        self.assertEqual(report['status'], 'partial')
        self.assertEqual(report['deleted_ids'], [1])
        self.assertIsNone(report['after'])
        self.assertIsNone(report['rotation_after'])
        self.assertEqual(api.delete_cache.call_count, 2)

    def test_failed_inventory_or_quota_does_not_delete_and_repeated_recovery_is_idempotent(self):
        entries = [self.entry(i, 'formal') for i in (1, 2, 3)]
        for failure in (maintenance.MaintenanceError('page two failed'),):
            api, report = self.apply(entries, second=failure)
            self.assertEqual(report['deleted_ids'], [])
            api.delete_cache.assert_not_called()
        api = api_with(entries)
        api.request.return_value = {'max_cache_size_gb': 0}
        result = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                                      repository_budget_bytes=self.LIMIT)
        self.assertEqual(result['status'], 'skipped')
        api.delete_cache.assert_not_called()
        api, result = self.apply(entries[1:])
        self.assertEqual(result['deleted_ids'], [])
        self.assertEqual(result['status'], 'completed')


class CapacityClosureTests(unittest.TestCase):
    entry = staticmethod(WorkspaceRetentionTests.entry)
    HEAD = f'{99:040x}'

    @staticmethod
    def ancestry(older, newer):
        # Independent synthetic linear Git history; cache creation order is irrelevant.
        return int(older, 16) <= int(newer, 16)

    def plan(self, entries, **options):
        return maintenance.plan_recovery(entries, START, repository_limit_bytes=1,
            verified_head_sha=self.HEAD, is_ancestor=self.ancestry, **options)

    def test_pressure_can_retire_a_superseded_group_without_a_new_saved_key(self):
        entries = [self.entry(1, 'ordinary', compatibility='a'),
                   self.entry(2, 'ordinary', compatibility='b')]
        plan = self.plan(entries)
        self.assertEqual([item['id'] for item in plan['delete']], [1])
        self.assertEqual(plan['delete'][0]['recovery_id'], 2)
        self.assertEqual(plan['workspace_recovery']['recovery_ids'], [2])
        self.assertEqual(plan['current_keys'], [])
        quiet = maintenance.plan_recovery(entries, START, repository_limit_bytes=10_000_000_000,
            verified_head_sha=self.HEAD, is_ancestor=self.ancestry)
        self.assertEqual(quiet['delete'], [])

    def test_source_history_not_creation_time_selects_a_permanent_successor(self):
        entries = [self.entry(1, 'ordinary', compatibility='a', created='2026-10-19T08:59:00Z'),
                   self.entry(2, 'ordinary', compatibility='b', created='2026-10-19T08:01:00Z'),
                   self.entry(3, 'ordinary', compatibility='c', created='2026-10-19T08:02:00Z')]
        plan = self.plan(entries)
        self.assertEqual({item['id'] for item in plan['delete']}, {1, 2})
        self.assertTrue(all(item['recovery_id'] == 3 for item in plan['delete']))
        self.assertEqual(plan['workspace_recovery']['recovery_ids'], [3])

    def test_group_generation_deletions_never_depend_on_an_anchor_being_retired(self):
        entries = [self.entry(i, 'ordinary', compatibility='a') for i in (1, 2, 3)]
        entries.append(self.entry(4, 'ordinary', compatibility='b'))
        plan = self.plan(entries)
        self.assertEqual({item['id'] for item in plan['delete']}, {1, 2, 3})
        self.assertTrue(all(item['recovery_id'] == 4 for item in plan['delete']))

    def test_lineage_does_not_cross_version_schema_same_source_or_unrelated_history(self):
        old = self.entry(1, 'ordinary', compatibility='a')
        new = self.entry(2, 'ordinary', compatibility='b')
        variants = [dict(new, version='v2'), dict(new, ref='refs/pull/1/merge'),
                    dict(new, key=new['key'][:-40] + old['key'][-40:]),
                    dict(new, key=new['key'][:-40] + f'{100:040x}'),
                    self.entry(2, 'formal', compatibility='b')]
        for replacement in variants:
            with self.subTest(replacement=replacement):
                self.assertEqual(self.plan([old, replacement])['delete'], [])
        plan = maintenance.plan_recovery([old, new], START, repository_limit_bytes=1,
            verified_head_sha=self.HEAD, is_ancestor=lambda older, newer: newer == self.HEAD)
        self.assertEqual(plan['delete'], [])

    def test_lineage_preserves_activity_ambiguity_and_explicit_current(self):
        old = self.entry(1, 'ordinary', compatibility='a')
        new = self.entry(2, 'ordinary', compatibility='b')
        for entries in ([dict(old, last_accessed_at=START), new],
                        [old, dict(new, size_in_bytes=0)],
                        [old, new, dict(new, id=3, version='other')],
                        [old, new, self.entry(3, 'ordinary', compatibility='b', created=new['created_at'])]):
            with self.subTest(entries=entries):
                self.assertNotIn(1, [item['id'] for item in self.plan(entries)['delete']])
        plan = self.plan([old, new], current_key=old['key'])
        self.assertNotIn(1, [item['id'] for item in plan['delete']])

    def test_changed_or_missing_lineage_anchor_cannot_authorize_a_delete(self):
        entries = [self.entry(1, 'ordinary', compatibility='a'),
                   self.entry(2, 'ordinary', compatibility='b')]
        for second in ([entries[0]], [entries[0], dict(entries[1], size_in_bytes=1)],
                       [entries[0], dict(entries[1], version='v2')],
                       [dict(entries[0], last_accessed_at=START), entries[1]]):
            api = api_with(entries, second, second)
            api.request.return_value = {'max_cache_size_gb': 1}
            api.is_ancestor.side_effect = self.ancestry
            report = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                repository_budget_bytes=1, verified_head_sha=self.HEAD)
            self.assertEqual(report['deleted_ids'], [])
            api.delete_cache.assert_not_called()

    def test_lineage_apply_confirms_observed_deletes_and_cannot_switch_successors(self):
        entries = [self.entry(1, 'ordinary', compatibility='a'),
                   self.entry(2, 'ordinary', compatibility='b'),
                   self.entry(3, 'ordinary', compatibility='c')]
        api = api_with(entries, entries, entries[2:])
        api.request.return_value = {'max_cache_size_gb': 10}
        api.is_ancestor.side_effect = self.ancestry
        report = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
            repository_budget_bytes=1, verified_head_sha=self.HEAD)
        self.assertEqual(report['status'], 'completed')
        self.assertEqual(report['deleted_ids'], [1, 2])
        self.assertEqual(report['stable_workspace_recovery_ids'], [3])
        self.assertEqual(report['after']['total_bytes'], entries[2]['size_in_bytes'])
        for second in (entries[:2], entries + [self.entry(4, 'ordinary', compatibility='d')]):
            api = api_with(entries, second, second)
            api.request.return_value = {'max_cache_size_gb': 10}
            api.is_ancestor.side_effect = self.ancestry
            report = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                repository_budget_bytes=1, verified_head_sha=self.HEAD)
            self.assertEqual(report['deleted_ids'], [])
            api.delete_cache.assert_not_called()

    def test_family_only_lineage_pressure_stops_once_the_family_has_room(self):
        # Three full uploads exceed the two-generation resident budget; after
        # one proven old lineage is retired, two must remain at the exact limit.
        upload = maintenance.policy.FAMILIES['ordinary']['max_upload_bytes']
        entries = [self.entry(i, 'ordinary', compatibility=group, size=upload)
                   for i, group in ((1, 'a'), (2, 'b'), (3, 'c'))]
        plan = maintenance.plan_recovery(entries, START, repository_limit_bytes=20_000_000_000,
            verified_head_sha=self.HEAD, is_ancestor=self.ancestry)
        self.assertEqual([item['id'] for item in plan['delete']], [1])
        self.assertEqual(plan['workspace_recovery']['recovery_ids'], [2, 3])
        self.assertEqual(plan['families']['ordinary']['max_bytes'], 2 * upload)
        self.assertEqual(plan['families']['ordinary']['projected_bytes'], 2 * upload)

    def test_late_old_source_cannot_hide_a_newer_source_inside_its_group(self):
        entries = [self.entry(1, 'ordinary', compatibility='a', created='2026-10-19T08:59:00Z'),
                   self.entry(3, 'ordinary', compatibility='a', created='2026-10-19T08:01:00Z'),
                   self.entry(2, 'ordinary', compatibility='b', created='2026-10-19T08:02:00Z')]
        plan = self.plan(entries)
        self.assertNotIn(1, [item['id'] for item in plan['delete']])
        self.assertEqual(plan['workspace_recovery']['source_lineage'], [])

    def test_ancestry_failures_prevent_deletion_including_other_planned_groups(self):
        entries = [self.entry(1, 'ordinary', compatibility='a'),
                   self.entry(2, 'ordinary', compatibility='b'),
                   rust_cache(3, 'ci-shared-native-trusted-v4', dependencies='a'),
                   rust_cache(4, 'ci-shared-native-trusted-v4', dependencies='b')]
        api = api_with(entries)
        api.request.return_value = {'max_cache_size_gb': 10}
        api.is_ancestor.side_effect = maintenance.MaintenanceError('source API permission or total budget failed')
        report = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
            repository_budget_bytes=1, verified_head_sha=self.HEAD)
        self.assertEqual(report['status'], 'skipped')
        api.delete_cache.assert_not_called()

    def test_release_retains_platform_environment_and_version_restore_boundaries(self):
        namespaces = [('release-packages-web-wasm-trusted-v3', 'Linux-x64'),
                      ('oasis7-package-native-Linux-native-packaging-trusted-v2', 'Linux-x64'),
                      ('release-packages-package-native-Windows-native-trusted-v2', 'Windows_NT-x64'),
                      ('release-packages-package-native-macOS-x86_64-apple-darwin-trusted-v2', 'Darwin-arm64')]
        entries = []
        for offset, (namespace, platform) in enumerate(namespaces):
            for generation in (1, 2):
                number = offset * 10 + generation
                entries.append(cache(number, key=f'v0-rust-{namespace}-{platform}-aaaaaaaa-{generation:08x}'))
        outsiders = [dict(entries[0], id=80, ref='refs/tags/v1.0.0'),
                     dict(entries[2], id=81, key=entries[2]['key'].replace('Linux-x64', 'Linux-arm64')),
                     dict(entries[-2], id=82, key=entries[-2]['key'].replace('aaaaaaaa-', 'bbbbbbbb-')),
                     dict(entries[-2], id=83, version='other',
                          key=entries[-2]['key'].rsplit('-', 1)[0] + '-ffffffff')]
        plan = maintenance.plan_recovery(entries + outsiders, START, repository_limit_bytes=1)
        self.assertEqual({item['id'] for item in plan['delete']}, {1, 11, 21, 31})
        legacy = maintenance.plan_bootstrap(entries + outsiders, START)
        self.assertEqual(legacy['delete'], [])

    def test_reverse_compare_verifies_both_immutable_sources_and_reuses_evidence(self):
        older, newer = f'{1:040x}', f'{2:040x}'
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        response = dict(status='behind', ahead_by=0, behind_by=1, total_commits=0,
            base_commit={'sha': newer}, merge_base_commit={'sha': older}, commits=[])
        api.request = Mock(return_value=response)
        self.assertTrue(api.is_ancestor(older, newer))
        self.assertTrue(api.is_ancestor(older, newer))
        api.request.assert_called_once_with('GET', f'/compare/{newer}...{older}?per_page=1')
        for changes in ({'base_commit': {'sha': older}}, {'merge_base_commit': {'sha': newer}},
                        {'merge_base_commit': {'sha': None}},
                        {'ahead_by': True}, {'behind_by': 0}, {'total_commits': 1},
                        {'commits': [{'sha': newer}]}, {'status': 'identical'}):
            bad = maintenance.GitHubApi('nil-studio/oasis7', '')
            bad.request = Mock(return_value=dict(response, **changes))
            with self.subTest(changes=changes), self.assertRaises(maintenance.MaintenanceError):
                bad.is_ancestor(older, newer)

    def test_unavailable_ancestry_is_bounded_without_spending_the_global_request_reserve(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        def response(method, path):
            newer, older = path.removeprefix('/compare/').removesuffix('?per_page=1').split('...')
            return dict(status='behind', ahead_by=0, behind_by=1, total_commits=0,
                        base_commit={'sha': newer}, merge_base_commit={'sha': older}, commits=[])
        api.request = Mock(side_effect=response)
        for number in range(1, maintenance.MAX_ANCESTRY_REQUESTS + 1):
            self.assertTrue(api.is_ancestor(f'{number:040x}', self.HEAD))
        self.assertIsNone(api.is_ancestor(f'{98:040x}', self.HEAD))
        self.assertTrue(api.ancestry_deferred)
        self.assertEqual(api.request.call_count, maintenance.MAX_ANCESTRY_REQUESTS)
        missing = maintenance.GitHubApi('nil-studio/oasis7', '')
        missing.request = Mock(side_effect=maintenance.MaintenanceApiError('GET',
            HTTPError('https://api.github.com/', 404, '', {}, io.BytesIO(b'{}'))))
        self.assertIsNone(missing.is_ancestor(f'{1:040x}', self.HEAD))
        self.assertIsNone(missing.is_ancestor(f'{1:040x}', self.HEAD))
        missing.request.assert_called_once()
        self.assertTrue(missing.ancestry_deferred)
        denied = maintenance.GitHubApi('nil-studio/oasis7', '')
        denied.request = Mock(side_effect=maintenance.MaintenanceApiError('GET',
            HTTPError('https://api.github.com/', 403, '', {}, io.BytesIO(b'{}'))))
        with self.assertRaises(maintenance.MaintenanceApiError):
            denied.is_ancestor(f'{1:040x}', self.HEAD)

    def test_only_strict_read_only_compare_paths_join_the_api_boundary(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', 'not-a-real-token')
        api.opener.open = Mock()
        for method, path in [('DELETE', '/compare/' + 'a' * 40 + '...' + 'b' * 40 + '?per_page=1'),
                             ('GET', '/compare/main...feature?per_page=1'),
                             ('GET', '/compare/' + 'a' * 40 + '...' + 'b' * 40 + '?per_page=100'),
                             ('GET', '/git/refs/heads/main')]:
            with self.subTest(method=method, path=path), self.assertRaises(maintenance.MaintenanceError):
                api.request(method, path)
        api.opener.open.assert_not_called()


class ActiveRunRetryTests(unittest.TestCase):
    def test_count_drift_restarts_the_entire_status_inventory_without_reusing_partial_runs(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        stale = active_run(100, status='requested')
        api.request = Mock(side_effect=[{'total_count': 1, 'workflow_runs': [stale]},
            {'total_count': 1, 'workflow_runs': []},
            *[{'total_count': 0, 'workflow_runs': []} for _ in range(4)],
            {'total_count': 1, 'workflow_runs': [active_run(200)]}])
        self.assertEqual([run['id'] for run in api.list_active_runs()], [200])
        paths = [call.args[1] for call in api.request.call_args_list]
        self.assertIn('status=requested', paths[2])
        self.assertEqual(api.active_run_inventory_retries, 1)

    def test_only_complete_retries_can_unlock_two_plan_revalidation(self):
        entries = [WorkspaceRetentionTests.entry(i, 'formal') for i in (1, 2, 3)]
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        api.list_caches = Mock(side_effect=[entries, entries, entries[1:]])
        answers = iter([{'total_count': 1, 'workflow_runs': []},
                        *[{'total_count': 0, 'workflow_runs': []} for _ in range(10)]])
        api.request = Mock(side_effect=lambda method, path: {'max_cache_size_gb': 10}
                           if path == '/actions/cache/storage-limit' else next(answers))
        api.delete_cache = Mock(return_value=True)
        result = maintenance.maintain(api, run_started_at=START, recover=True, apply=True,
                                      repository_budget_bytes=10_000_000_000)
        self.assertEqual(result['status'], 'completed')
        self.assertEqual(result['active_run_inventory_retries'], 1)
        api.delete_cache.assert_called_once_with(1)

    def test_three_incomplete_attempts_never_delete_and_report_exact_attempt_budget(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        entries = [WorkspaceRetentionTests.entry(i, 'formal') for i in (1, 2, 3)]
        api.list_caches = Mock(return_value=entries)
        api.request = Mock(return_value={'total_count': 1, 'workflow_runs': []})
        api.delete_cache = Mock()
        result = maintenance.maintain(api, entries[-1]['key'], START, apply=True)
        self.assertEqual(result['status'], 'skipped')
        self.assertEqual(api.request.call_count, 3)
        self.assertEqual(result['active_run_inventory_retries'], 2)
        self.assertIn('active run pagination ended before total_count', result['warnings'][0])
        api.delete_cache.assert_not_called()

    def test_malformed_identity_and_api_errors_are_not_retried(self):
        for response in ({'total_count': 1, 'workflow_runs': [active_run(head_sha='bad')]},
                         {'total_count': 1001, 'workflow_runs': []},
                         maintenance.MaintenanceError('cache API request/time budget exhausted')):
            api = maintenance.GitHubApi('nil-studio/oasis7', '')
            api.request = Mock(side_effect=response) if isinstance(response, Exception) else Mock(return_value=response)
            with self.assertRaises(maintenance.MaintenanceError):
                api.list_active_runs()
            self.assertEqual(api.request.call_count, 1)

    def test_retry_does_not_reset_request_or_time_budget(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        api.requests = maintenance.MAX_REQUESTS - 1
        response = Mock()
        response.read.return_value = b'{"total_count":1,"workflow_runs":[]}'
        opened = Mock()
        opened.__enter__ = Mock(return_value=response)
        opened.__exit__ = Mock(return_value=None)
        api.opener.open = Mock(return_value=opened)
        deadline = api.deadline
        with self.assertRaisesRegex(maintenance.MaintenanceError, 'budget exhausted'):
            api.list_active_runs()
        self.assertEqual(api.requests, maintenance.MAX_REQUESTS)
        self.assertEqual(api.deadline, deadline)
        self.assertEqual(api.opener.open.call_count, 1)
        self.assertEqual(api.active_run_inventory_retries, 1)
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        api.deadline = 0
        with self.assertRaisesRegex(maintenance.MaintenanceError, 'budget exhausted'):
            api.list_active_runs()
        self.assertEqual(api.active_run_inventory_retries, 0)


class ApiTests(unittest.TestCase):
    def test_active_run_statuses_are_completely_paginated_and_cross_status_moves_are_deduplicated(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        runs = [active_run(i, status='requested') for i in range(1, 102)]
        responses = [{'total_count': 101, 'workflow_runs': runs[:100]},
                     {'total_count': 101, 'workflow_runs': runs[100:]},
                     {'total_count': 0, 'workflow_runs': []},
                     {'total_count': 0, 'workflow_runs': []},
                     {'total_count': 0, 'workflow_runs': []},
                     {'total_count': 1, 'workflow_runs': [dict(runs[0], status='in_progress')]}]
        api.request = Mock(side_effect=responses)
        actual = api.list_active_runs()
        self.assertEqual({run['id'] for run in actual}, set(range(1, 102)))
        paths = [call.args[1] for call in api.request.call_args_list]
        self.assertTrue(any('page=2' in path for path in paths))
        for status in ('requested', 'pending', 'waiting', 'queued', 'in_progress'):
            self.assertTrue(any(f'status={status}' in path for path in paths), status)

    def test_active_run_incomplete_or_inconsistent_pages_fail_closed(self):
        runs = [active_run(i, status='requested') for i in range(1, 101)]
        failures = [{'total_count': 101, 'workflow_runs': []},
                    {'total_count': 101, 'workflow_runs': [runs[0]]},
                    {'total_count': 102, 'workflow_runs': [active_run(101)]},
                    maintenance.MaintenanceError('HTTP 500')]
        for second in failures:
            with self.subTest(second=second):
                api = maintenance.GitHubApi('nil-studio/oasis7', '')
                api.request = Mock(side_effect=[{'total_count': 101, 'workflow_runs': runs}, second] * 3)
                with self.assertRaises(maintenance.MaintenanceError):
                    api.list_active_runs()

    def test_active_run_unknown_identity_status_and_api_filter_limit_fail_closed(self):
        invalid = [active_run(id=True), active_run(created='bad'), active_run(status='unknown'),
                   active_run(head_sha='bad'), active_run(repository={'full_name': 'other/repo'})]
        for run in invalid:
            with self.subTest(run=run):
                api = maintenance.GitHubApi('nil-studio/oasis7', '')
                api.request = Mock(return_value={'total_count': 1, 'workflow_runs': [run]})
                with self.assertRaises(maintenance.MaintenanceError):
                    api.list_active_runs()
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        api.request = Mock(return_value={'total_count': 1001, 'workflow_runs': []})
        with self.assertRaises(maintenance.MaintenanceError):
            api.list_active_runs()

    def test_complete_pagination_and_deterministic_created_sort(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', '')
        entries = [cache(i) for i in range(1, 102)]
        api.request = Mock(side_effect=[{'total_count': 101, 'actions_caches': entries[:100]},
                                       {'total_count': 101, 'actions_caches': entries[100:]}])
        self.assertEqual(api.list_caches(), entries)
        paths = [call.args[1] for call in api.request.call_args_list]
        self.assertIn('page=2', paths[1])
        self.assertIn('sort=created_at', paths[0])
        self.assertIn('direction=asc', paths[0])

    def test_truncated_duplicate_changed_count_and_failed_page_are_rejected(self):
        entries = [cache(i) for i in range(1, 101)]
        failures = [{'total_count': 101, 'actions_caches': []},
                    {'total_count': 101, 'actions_caches': [entries[0]]},
                    {'total_count': 102, 'actions_caches': [cache(101)]},
                    maintenance.MaintenanceError('HTTP 500')]
        for second in failures:
            with self.subTest(second=second):
                api = maintenance.GitHubApi('nil-studio/oasis7', '')
                api.request = Mock(side_effect=[{'total_count': 101, 'actions_caches': entries}, second])
                with self.assertRaises(maintenance.MaintenanceError):
                    api.list_caches()

    def test_api_origin_requests_and_runtime_are_bounded(self):
        for repo in ('../x', 'owner/../other', 'https://example.com/repo'):
            with self.subTest(repo=repo), self.assertRaises(maintenance.MaintenanceError):
                maintenance.GitHubApi(repo, 'secret')
        api = maintenance.GitHubApi('nil-studio/oasis7', 'secret')
        with self.assertRaises(maintenance.MaintenanceError):
            api.request('GET', 'https://example.com/caches')
        api.requests = maintenance.MAX_REQUESTS
        with self.assertRaisesRegex(maintenance.MaintenanceError, 'budget'):
            api.request('GET', '/actions/caches')
        api.requests = 0
        api.deadline = 0
        with self.assertRaisesRegex(maintenance.MaintenanceError, 'budget'):
            api.request('GET', '/actions/caches')

    def test_http_diagnostics_expose_only_validated_fields(self):
        api = maintenance.GitHubApi('nil-studio/oasis7', 'secret-token')
        error = HTTPError('https://example.com/secret-url', 403, 'secret-reason', {
            'X-Accepted-GitHub-Permissions': 'actions=read',
            'X-GitHub-Request-Id': 'ABCD:1234:5678',
            'X-RateLimit-Remaining': '123',
            'Authorization': 'secret-token',
            'Set-Cookie': 'secret-cookie',
        }, io.BytesIO(b'{"message":"Resource not accessible by integration","secret":"secret-body"}'))
        api.opener.open = Mock(side_effect=error)
        with self.assertRaises(maintenance.MaintenanceApiError) as caught:
            api.request('GET', '/actions/cache/storage-limit')
        failure = caught.exception
        self.assertEqual(failure.status, 403)
        self.assertFalse(failure.rate_limited)
        self.assertEqual(failure.diagnostics, dict(http_status=403, accepted_permissions='actions=read',
                         request_id='ABCD:1234:5678', rate_limit_remaining=123, category='integration_access'))
        self.assertNotIn('secret', str(failure) + json.dumps(failure.diagnostics))

    def test_http_diagnostics_distinguish_rate_limits_and_reject_injected_headers(self):
        for headers, body in [({'X-RateLimit-Remaining': '0'}, b'{}'),
                              ({'Retry-After': '30'}, b'{}'),
                              ({'Retry-After': '0'}, b'{}'),
                              ({'Retry-After': 'Wed, 21 Oct 2026 10:00:00 GMT'}, b'{}'),
                              ({}, b'{"message":"API rate limit exceeded for secret-user"}')]:
            with self.subTest(headers=headers, body=body):
                error = HTTPError('secret-url', 403, 'secret', dict(headers,
                    **{'X-Accepted-GitHub-Permissions': 'actions=read\nsecret',
                       'X-GitHub-Request-Id': 'secret-token'}), io.BytesIO(body))
                failure = maintenance.MaintenanceApiError('GET', error)
                self.assertTrue(failure.rate_limited)
                self.assertNotIn('accepted_permissions', failure.diagnostics)
                self.assertNotIn('request_id', failure.diagnostics)
                self.assertNotIn('secret', str(failure) + json.dumps(failure.diagnostics))
class PlannerPreflightTests(unittest.TestCase):
    def test_preflight_runs_native_inventory_without_api_or_credentials(self):
        with patch.object(maintenance, 'GitHubApi', side_effect=AssertionError), \
                patch.object(maintenance, 'inventory_summary', wraps=maintenance.inventory_summary) as summary:
            self.assertEqual(maintenance.main(['--check-planner']), 0)
            summary.assert_called_once_with([])

    def test_preflight_rejects_invalid_output_and_cannot_apply(self):
        with patch.object(maintenance, 'inventory_summary', return_value={'total_count': 1}):
            with self.assertRaises(maintenance.MaintenanceError):
                maintenance.main(['--check-planner'])
        with patch('sys.stderr', io.StringIO()), self.assertRaises(SystemExit) as error:
            maintenance.main(['--check-planner', '--apply', '--recover'])
        self.assertEqual(error.exception.code, 2)


class TrustTests(unittest.TestCase):
    def test_rust_component_anchors_need_the_same_current_main_source(self):
        api = Mock(repository='nil-studio/oasis7')
        api.request.return_value = self.run_metadata()
        keys = [WorkspaceRetentionTests.entry(3, name)['key']
                for name in ('formal-debug', 'formal-endpoint')]
        self.assertEqual(maintenance.trusted_run_start(api, self.environment(), keys, recover=True), START)
        for invalid in ([keys[0], keys[1][:-40] + 'b' * 40],
                        [WorkspaceRetentionTests.entry(3, 'ecs')['key']]):
            with self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, self.environment(), invalid, recover=True)

    def environment(self):
        return {'GITHUB_ACTIONS': 'true', 'GITHUB_REPOSITORY': 'nil-studio/oasis7',
                'GITHUB_REF': 'refs/heads/main', 'GITHUB_SHA': f'{3:040x}',
                'GITHUB_WORKFLOW_SHA': f'{3:040x}',
                'GITHUB_EVENT_NAME': 'push', 'GITHUB_RUN_ID': '42',
                'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main'}

    def run_metadata(self):
        return {'id': 42, 'head_sha': f'{3:040x}', 'head_branch': 'main',
                'event': 'push', 'path': '.github/workflows/rust.yml', 'created_at': START,
                'repository': {'full_name': 'nil-studio/oasis7'}}

    def test_ordinary_recovery_requires_isolated_main_job(self):
        api = Mock(repository='nil-studio/oasis7')
        path = '.github/workflows/ordinary-cache.yml'
        env = dict(self.environment(), GITHUB_JOB='cache-maintenance',
                   GITHUB_WORKFLOW_REF=f'{api.repository}/{path}@refs/heads/main')
        api.request.return_value = dict(self.run_metadata(), path=path)
        self.assertEqual(maintenance.trusted_run_start(api, env, recover=True), START)
        for change in (dict(GITHUB_JOB='ordinary-cache-retry'), dict(GITHUB_REF='refs/pull/2/merge'),
                       dict(GITHUB_EVENT_NAME='workflow_dispatch')):
            with self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, env | change, recover=True)
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, env, bootstrap=True)

        # workflow_run post-warmup recovery requires verified completed main rust-cache.yml upstream payload.
        with tempfile.TemporaryDirectory() as td:
            event_file = Path(td) / 'event.json'
            valid_payload = {
                'workflow': {'path': '.github/workflows/rust-cache.yml'},
                'workflow_run': {
                    'head_branch': 'main',
                    'conclusion': 'success',
                    'path': '.github/workflows/rust-cache.yml',
                    'head_repository': {'full_name': 'nil-studio/oasis7'},
                },
            }
            event_file.write_text(json.dumps(valid_payload), encoding='utf-8')
            wf_env = dict(env, GITHUB_EVENT_NAME='workflow_run', GITHUB_EVENT_PATH=str(event_file))
            api.request.return_value = dict(self.run_metadata(), path=path, event='workflow_run')
            self.assertEqual(maintenance.trusted_run_start(api, wf_env, recover=True), START)

            for bad_mutation in (
                {'workflow_run': dict(valid_payload['workflow_run'], head_branch='topic')},
                {'workflow_run': dict(valid_payload['workflow_run'], conclusion=None)},
                {'workflow_run': dict(valid_payload['workflow_run'], conclusion='')},
                {'workflow_run': dict(valid_payload['workflow_run'], conclusion='cancelled')},
                {'workflow_run': dict(valid_payload['workflow_run'], conclusion='skipped')},
                {'workflow_run': dict(valid_payload['workflow_run'], head_repository={'full_name': 'fork/oasis7'})},
                {'workflow': {'path': '.github/workflows/rust.yml'},
                 'workflow_run': dict(valid_payload['workflow_run'], path='.github/workflows/rust.yml')},
            ):
                event_file.write_text(json.dumps(dict(valid_payload, **bad_mutation)), encoding='utf-8')
                with self.subTest(bad_mutation=bad_mutation), self.assertRaises(maintenance.MaintenanceError):
                    maintenance.trusted_run_start(api, wf_env, recover=True)

        ordinary_wf = (Path(__file__).resolve().parents[2] / '.github/workflows/ordinary-cache.yml').read_text(encoding='utf-8')
        self.assertIn('workflows: ["Rust dependency cache"]', ordinary_wf)
        self.assertIn("github.event_name != 'workflow_run'", ordinary_wf)

    def test_release_recovery_requires_current_planned_main_and_cannot_claim_workspace_keys(self):
        api = Mock(repository='nil-studio/oasis7')
        env = dict(self.environment(), GITHUB_EVENT_NAME='workflow_dispatch',
                   GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/release-packages.yml@refs/heads/main',
                   CACHE_MAINTENANCE_SOURCE_SHA=f'{3:040x}')
        api.request.return_value = dict(self.run_metadata(), event='workflow_dispatch',
                                        path='.github/workflows/release-packages.yml')
        self.assertEqual(maintenance.trusted_run_start(api, env, recover=True), START)
        for override in ({'GITHUB_REF': 'refs/tags/v1.0.0'}, {'GITHUB_EVENT_NAME': 'push'},
                         {'CACHE_MAINTENANCE_SOURCE_SHA': ''}, {'CACHE_MAINTENANCE_SOURCE_SHA': 'b' * 40},
                         {'GITHUB_WORKFLOW_SHA': 'b' * 40}, {'GITHUB_REPOSITORY': 'other/repo'}):
            api.reset_mock()
            with self.subTest(override=override), self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, dict(env, **override), recover=True)
            api.request.assert_not_called()
        for name in ('ordinary', 'formal', 'ecs'):
            with self.subTest(name=name), self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, env, WorkspaceRetentionTests.entry(3, name)['key'], recover=True)
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, env, bootstrap=True)

    def test_bootstrap_requires_the_same_trusted_main_run_without_a_source_key(self):
        api = Mock(repository='nil-studio/oasis7')
        api.request.return_value = self.run_metadata()
        self.assertEqual(maintenance.trusted_run_start(api, self.environment(), bootstrap=True), START)
        api.request.assert_called_once_with('GET', '/actions/runs/42')
        for override in ({'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_REF': 'refs/tags/v1.0.0'},
                         {'GITHUB_ACTIONS': 'false'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                         {'GITHUB_WORKFLOW_SHA': f'{4:040x}'}, {'GITHUB_REPOSITORY': 'other/repo'},
                         {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust.yml@feature'}):
            with self.subTest(override=override):
                api.reset_mock()
                with self.assertRaises(maintenance.MaintenanceError):
                    maintenance.trusted_run_start(api, dict(self.environment(), **override), bootstrap=True)
                api.request.assert_not_called()
        api.request.return_value = dict(self.run_metadata(), head_branch='feature')
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, self.environment(), bootstrap=True)
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, self.environment(), cache(3)['key'], bootstrap=True)

    def test_recovery_without_keys_revalidates_rust_and_ecs_identity_and_scopes_explicit_keys(self):
        api = Mock(repository='nil-studio/oasis7')
        api.request.return_value = self.run_metadata()
        self.assertEqual(maintenance.trusted_run_start(api, self.environment(), recover=True), START)
        for override in ({'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                         {'GITHUB_WORKFLOW_SHA': 'b' * 40}, {'GITHUB_REPOSITORY': 'other/repo'},
                         {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust.yml@feature'}):
            api.reset_mock()
            with self.subTest(override=override), self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, dict(self.environment(), **override), recover=True)
            api.request.assert_not_called()
        env = dict(self.environment(), GITHUB_EVENT_NAME='workflow_dispatch',
                   GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/ecs-packages.yml@refs/heads/main')
        api.request.return_value = dict(self.run_metadata(), event='workflow_dispatch', path='.github/workflows/ecs-packages.yml')
        self.assertEqual(maintenance.trusted_run_start(api, env, recover=True), START)
        for name in ('ordinary', 'formal'):
            api.reset_mock()
            with self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, env, WorkspaceRetentionTests.entry(3, name)['key'], recover=True)
            api.request.assert_not_called()
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, env, bootstrap=True, recover=True)

    def test_trusted_run_start_accepts_rust_full_workflow_and_rejects_mismatched_path(self):
        api = Mock(repository='nil-studio/oasis7')
        full_ref = f'nil-studio/oasis7/{maintenance.FULL_WORKFLOW_PATH}@refs/heads/main'
        env = dict(self.environment(), GITHUB_WORKFLOW_REF=full_ref, GITHUB_EVENT_NAME='schedule')
        api.request.return_value = dict(self.run_metadata(), event='schedule', path=maintenance.FULL_WORKFLOW_PATH)
        self.assertEqual(maintenance.trusted_run_start(api, env, cache(3)['key']), START)
        self.assertEqual(maintenance.trusted_run_start(api, env, bootstrap=True), START)
        self.assertEqual(maintenance.trusted_run_start(api, env, recover=True), START)
        with tempfile.TemporaryDirectory() as tmp:
            event_path = Path(tmp) / 'event.json'
            event_path.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
            dispatch_env = dict(env, GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_EVENT_PATH=str(event_path))
            api.request.return_value = dict(
                self.run_metadata(), event='workflow_dispatch', path=maintenance.FULL_WORKFLOW_PATH,
            )
            self.assertEqual(maintenance.trusted_run_start(api, dispatch_env, cache(3)['key']), START)
            event_path.write_text(json.dumps({'inputs': {'run_mode': 'pr-fast'}}))
            with self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, dispatch_env, cache(3)['key'])
        api.request.return_value = dict(self.run_metadata(), event='schedule', path=maintenance.WORKFLOW_PATH)
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, env, cache(3)['key'])

    def test_recovery_cli_without_saved_key_needs_token_and_verified_budget(self):
        entries = [WorkspaceRetentionTests.entry(i, 'formal') for i in (1, 2, 3)]
        api = api_with(entries, entries, entries[1:])
        api.repository = 'nil-studio/oasis7'
        api.request.side_effect = lambda method, path: self.run_metadata() if path == '/actions/runs/42' else {'max_cache_size_gb': 10}
        env = dict(self.environment(), CACHE_MAINTENANCE_TOKEN='scoped-token',
                   CI_CACHE_REPOSITORY_BUDGET_BYTES='10000000000')
        with patch.dict(os.environ, env, clear=True), patch.object(maintenance, 'GitHubApi', return_value=api), \
                patch('sys.stdout', new_callable=io.StringIO) as output:
            self.assertEqual(maintenance.main(['--recover', '--apply']), 0)
        report = json.loads(output.getvalue())
        self.assertTrue(report['recover'])
        self.assertEqual(report['deleted_ids'], [1])
        self.assertEqual(report['capacity_revalidation']['configured_repository_budget_bytes'], 10_000_000_000)
        api.delete_cache.assert_called_once_with(1)
        for flags in (['--recover', '--apply'], ['--recover', '--bootstrap', '--apply']):
            with patch.dict(os.environ, self.environment(), clear=True), \
                    patch.object(maintenance, 'GitHubApi') as api_class, patch('sys.stdout', new_callable=io.StringIO):
                self.assertEqual(maintenance.main(flags), 0)
                api_class.assert_not_called()

    def test_bootstrap_manual_execution_must_still_be_full(self):
        with tempfile.TemporaryDirectory() as temporary:
            event = Path(temporary) / 'event.json'
            env = dict(self.environment(), GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_EVENT_PATH=str(event))
            api = Mock(repository='nil-studio/oasis7')
            api.request.return_value = dict(self.run_metadata(), event='workflow_dispatch')
            for mode in ('', 'other', 'full'):
                event.write_text(json.dumps({'inputs': {'run_mode': mode}}))
                if mode == 'full':
                    self.assertEqual(maintenance.trusted_run_start(api, env, bootstrap=True), START)
                else:
                    with self.assertRaises(maintenance.MaintenanceError):
                        maintenance.trusted_run_start(api, env, bootstrap=True)

    def test_bootstrap_rejects_ecs_dispatch_before_any_api_call(self):
        api = Mock(repository='nil-studio/oasis7')
        env = dict(self.environment(), GITHUB_EVENT_NAME='workflow_dispatch',
                   GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/ecs-packages.yml@refs/heads/main')
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, env, bootstrap=True)
        api.request.assert_not_called()

    def test_bootstrap_cli_without_a_saved_key_revalidates_and_requires_scoped_token(self):
        entries = [cache(1), cache(2)]
        api = api_with(entries, entries, entries[1:])
        api.repository = 'nil-studio/oasis7'
        api.request.return_value = self.run_metadata()
        env = dict(self.environment(), CACHE_MAINTENANCE_TOKEN='scoped-token')
        with patch.dict(os.environ, env, clear=True), \
                patch.object(maintenance, 'GitHubApi', return_value=api), \
                patch('sys.stdout', new_callable=io.StringIO) as output:
            self.assertEqual(maintenance.main(['--bootstrap', '--apply']), 0)
        report = json.loads(output.getvalue())
        self.assertEqual(report['deleted_ids'], [1])
        self.assertTrue(report['bootstrap'])
        api.request.assert_called_once_with('GET', '/actions/runs/42')
        api.delete_cache.assert_called_once_with(1)
        for flags in (['--bootstrap', '--apply'],
                      ['--bootstrap', '--apply', '--current-key', entries[-1]['key']]):
            with self.subTest(flags=flags), patch.dict(os.environ, self.environment(), clear=True), \
                    patch.object(maintenance, 'GitHubApi') as api_class, \
                    patch('sys.stdout', new_callable=io.StringIO) as output:
                self.assertEqual(maintenance.main(flags), 0)
                self.assertIn('::warning::', output.getvalue())
                api_class.assert_not_called()

    def test_real_run_identity_is_required_and_old_run_timestamp_is_used(self):
        api = Mock(repository='nil-studio/oasis7')
        api.request.return_value = self.run_metadata()
        self.assertEqual(maintenance.trusted_run_start(api, self.environment(), cache(3)['key']), START)
        api.request.assert_called_once_with('GET', '/actions/runs/42')
        for override in ({'head_branch': 'feature'}, {'head_sha': f'{4:040x}'},
                         {'id': 43}, {'path': '.github/workflows/other.yml'}, {'event': 'pull_request'}):
            with self.subTest(override=override), self.assertRaises(maintenance.MaintenanceError):
                api.request.return_value = dict(self.run_metadata(), **override)
                maintenance.trusted_run_start(api, self.environment(), cache(3)['key'])

    def test_pr_tag_local_and_wrong_sha_are_rejected_before_any_api_call(self):
        for override in ({'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_REF': 'refs/tags/v1.0.0'},
                         {'GITHUB_ACTIONS': 'false'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                         {'GITHUB_SHA': f'{4:040x}'}, {'GITHUB_WORKFLOW_SHA': ''},
                         {'GITHUB_WORKFLOW_SHA': f'{4:040x}'}, {'GITHUB_WORKFLOW_REF': 'other/repo/f.yml@main'}):
            with self.subTest(override=override):
                api = Mock(repository='nil-studio/oasis7')
                with self.assertRaises(maintenance.MaintenanceError):
                    maintenance.trusted_run_start(api, dict(self.environment(), **override), cache(3)['key'])
                api.request.assert_not_called()

    def test_manual_event_payload_must_request_full(self):
        with tempfile.TemporaryDirectory() as temporary:
            event = Path(temporary) / 'event.json'
            env = dict(self.environment(), GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_EVENT_PATH=str(event))
            api = Mock(repository='nil-studio/oasis7')
            api.request.return_value = dict(self.run_metadata(), event='workflow_dispatch')
            for mode in ('', 'other', 'full'):
                event.write_text(json.dumps({'inputs': {'run_mode': mode}}))
                if mode == 'full':
                    self.assertEqual(maintenance.trusted_run_start(api, env, cache(3)['key']), START)
                else:
                    with self.assertRaises(maintenance.MaintenanceError):
                        maintenance.trusted_run_start(api, env, cache(3)['key'])

    def test_rust_accepts_explicit_formal_and_ordinary_but_not_ecs(self):
        api = Mock(repository='nil-studio/oasis7')
        keys = [WorkspaceRetentionTests.entry(3, name)['key'] for name in ('formal', 'ordinary')]
        for event in ('push', 'schedule'):
            api.request.return_value = dict(self.run_metadata(), event=event)
            env = dict(self.environment(), GITHUB_EVENT_NAME=event)
            self.assertEqual(maintenance.trusted_run_start(api, env, keys), START)
        for invalid in ([*keys, WorkspaceRetentionTests.entry(3)['key']],
                        [keys[0], WorkspaceRetentionTests.entry(4, 'ordinary')['key']]):
            api.reset_mock()
            with self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, self.environment(), invalid)
            api.request.assert_not_called()

    def test_ecs_dispatch_is_scoped_to_ecs_family_and_rest_workflow_identity(self):
        api = Mock(repository='nil-studio/oasis7')
        env = dict(self.environment(), GITHUB_EVENT_NAME='workflow_dispatch',
                   GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/ecs-packages.yml@refs/heads/main')
        api.request.return_value = dict(self.run_metadata(), event='workflow_dispatch',
                                        path='.github/workflows/ecs-packages.yml')
        key = WorkspaceRetentionTests.entry(3)['key']
        self.assertEqual(maintenance.trusted_run_start(api, env, key), START)
        for keys, overrides in (([cache(3)['key']], {}), ([key], {'GITHUB_EVENT_NAME': 'push'}),
                                ([key], {'GITHUB_EVENT_NAME': 'schedule'})):
            api.reset_mock()
            with self.assertRaises(maintenance.MaintenanceError):
                maintenance.trusted_run_start(api, dict(env, **overrides), keys)
            api.request.assert_not_called()
        api.request.return_value = dict(self.run_metadata(), event='workflow_dispatch')
        with self.assertRaises(maintenance.MaintenanceError):
            maintenance.trusted_run_start(api, env, key)

    def test_cli_passes_repeated_anchors_without_choosing_a_latest_key(self):
        entries = [WorkspaceRetentionTests.entry(3, name) for name in ('formal', 'ordinary')]
        entries[1]['id'] = 4
        api = api_with(entries)
        api.repository = 'nil-studio/oasis7'
        api.request.return_value = self.run_metadata()
        with patch.dict(os.environ, self.environment(), clear=True), \
                patch.object(maintenance, 'GitHubApi', return_value=api), \
                patch('sys.stdout', new_callable=io.StringIO) as output:
            self.assertEqual(maintenance.main(['--current-key', entries[0]['key'],
                                                '--current-key', entries[1]['key']]), 0)
        result = json.loads(output.getvalue())
        self.assertEqual(set(result['plan']['families']), {'formal', 'ordinary'})
        self.assertEqual(result['plan']['unanchored_families'], ['ecs', 'formal-debug', 'formal-endpoint'])
        api.delete_cache.assert_not_called()

    def test_api_failure_is_advisory_and_writes_a_summary(self):
        with tempfile.TemporaryDirectory() as temporary:
            summary = Path(temporary) / 'summary.md'
            with patch.dict(os.environ, self.environment(), clear=True), \
                    patch.object(maintenance.GitHubApi, 'list_caches', side_effect=maintenance.MaintenanceError('HTTP 403')), \
                    patch('sys.stdout', new_callable=io.StringIO) as output:
                result = maintenance.main(['--summary', str(summary)])
            self.assertEqual(result, 0)
            self.assertIn('HTTP 403', summary.read_text())
            self.assertIn('::warning::', output.getvalue())


class DormantDependencyEnvironmentRecoveryTests(unittest.TestCase):
    NAMESPACE = 'ci-formal-debug-deps-trusted-v1'
    RUN_START = '2026-11-22T12:00:00Z'

    @classmethod
    def dep(cls, identifier, *, env_hex='11111111', lock_hex=None, created, accessed=None,
            size=600 * 1024 * 1024, version='v1', platform='Linux-x64', namespace=None):
        ns = namespace or cls.NAMESPACE
        lock = lock_hex or f'{identifier:08x}'
        return cache(identifier,
                     key=f'v0-rust-{ns}-{platform}-{env_hex}-{lock}',
                     created=created, accessed=accessed or created,
                     size=size, version=version)

    def test_retires_dormant_superseded_environments_oldest_first_only_under_pressure(self):
        old_a = self.dep(1, env_hex='aaaaaaaa', created='2026-11-18T00:00:00Z', accessed='2026-11-18T01:00:00Z')
        old_b = self.dep(2, env_hex='bbbbbbbb', created='2026-11-19T00:00:00Z', accessed='2026-11-19T01:00:00Z')
        newest = self.dep(3, env_hex='cccccccc', created='2026-11-22T09:00:00Z', accessed='2026-11-22T11:00:00Z')
        entries = [old_a, old_b, newest]

        # With ample headroom, all environments keep their recovery anchor.
        ample = maintenance.plan_recovery(entries, self.RUN_START, repository_limit_bytes=20 * 1024**3)
        self.assertEqual(ample['delete'], [])
        self.assertEqual(ample['dependencies']['recovery_ids'], [1, 2, 3])
        self.assertEqual(ample['dependencies']['environment_lineage'], [])

        # Under headroom pressure where deleting only the oldest restores target.
        limit = maintenance.policy.DEPENDENCY_ROTATION_HEADROOM_BYTES + old_b['size_in_bytes'] + newest['size_in_bytes']
        partial = maintenance.plan_recovery(entries, self.RUN_START, repository_limit_bytes=limit)
        self.assertEqual([entry['id'] for entry in partial['delete']], [1])
        self.assertEqual(partial['delete'][0]['recovery_id'], 3)
        self.assertEqual(partial['delete'][0]['reason'], 'dormant superseded dependency environment')
        self.assertEqual(partial['dependencies']['recovery_ids'], [2, 3])
        self.assertEqual(partial['dependencies']['protected_ids'], [2, 3])
        self.assertEqual(partial['rotation']['projected_headroom_deficit_bytes'], 0)

        # Under tight pressure, both dormant environments retire while newest survives.
        tight = maintenance.plan_recovery(entries, self.RUN_START, repository_limit_bytes=1)
        self.assertEqual([entry['id'] for entry in tight['delete']], [1, 2])
        self.assertEqual(tight['dependencies']['recovery_ids'], [3])
        self.assertEqual(tight['dependencies']['protected_ids'], [3])

    def test_preserves_recently_accessed_active_different_version_and_ambiguous_environments(self):
        self.assertEqual(maintenance.DORMANT_DEPENDENCY_ENV_GRACE_SECONDS, 2 * 3600)
        newest = self.dep(10, env_hex='cccccccc', created='2026-11-22T09:00:00Z', accessed='2026-11-22T11:00:00Z')
        # Accessed 1.5 hours before successor was created (< 2h grace window).
        recent_read = self.dep(1, env_hex='11111111', created='2026-11-18T00:00:00Z', accessed='2026-11-22T07:30:00Z')
        # Accessed at/after run start cutoff (active protection).
        active_read = self.dep(2, env_hex='22222222', created='2026-11-18T00:00:00Z', accessed=self.RUN_START)
        # Different cache version cannot be superseded by newest.
        other_version = self.dep(3, env_hex='33333333', created='2026-11-18T00:00:00Z', version='v2')
        # Different namespace cannot be superseded by newest.
        other_ns = self.dep(4, env_hex='44444444', created='2026-11-18T00:00:00Z',
                            namespace='ci-formal-endpoint-deps-trusted-v1')
        plan = maintenance.plan_recovery([recent_read, active_read, other_version, other_ns, newest],
                                         self.RUN_START, repository_limit_bytes=1)
        self.assertEqual(plan['delete'], [])
        self.assertEqual(plan['dependencies']['recovery_ids'], [1, 2, 3, 4, 10])

        # Dormant >= 2h (2.5h before successor creation) IS eligible under tight pressure.
        dormant_2h = self.dep(5, env_hex='55555555', created='2026-11-18T00:00:00Z', accessed='2026-11-22T06:30:00Z')
        plan_2h = maintenance.plan_recovery([dormant_2h, newest], self.RUN_START, repository_limit_bytes=1)
        self.assertEqual([e['id'] for e in plan_2h['delete']], [5])

    def test_maintain_revalidates_and_deletes_dormant_superseded_dependency_environment(self):
        old = self.dep(1, env_hex='aaaaaaaa', created='2026-11-18T00:00:00Z', accessed='2026-11-18T01:00:00Z')
        newest = self.dep(2, env_hex='bbbbbbbb', created='2026-11-22T09:00:00Z', accessed='2026-11-22T11:00:00Z')
        entries = [old, newest]
        limit = maintenance.policy.DEPENDENCY_ROTATION_HEADROOM_BYTES + newest['size_in_bytes']
        api = api_with(entries, entries, [newest])
        api.request.return_value = {'max_cache_size_gb': 4}
        report = maintenance.maintain(api, run_started_at=self.RUN_START, recover=True, apply=True,
                                      repository_budget_bytes=limit)
        self.assertEqual(report['status'], 'completed')
        self.assertEqual(report['deleted_ids'], [1])
        self.assertEqual(report['deleted_dependency_ids'], [1])
        self.assertEqual(report['stable_dependency_recovery_ids'], [2])
        self.assertEqual(report['rotation_after']['headroom_deficit_bytes'], 0)
        api.delete_cache.assert_called_once_with(1)


class RetiredImageHighWatermarkPreEvictionTests(unittest.TestCase):
    RUN_START = '2026-12-05T12:00:00Z'
    OLD_ORDINARY = 'ci-ordinary-image-714b3f428097659c56639b37083269f04a67f1dcbde56cdcef501a7b18d3c7a8'
    OLD_NATIVE = 'ci-rust-build-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd'
    OLD_WASM = 'ci-rust-wasm-build-57c5784d5c038fbd43037bdf2b6c1bdaed3a5e4433354b21a5eee39797da3aa6'
    ACTIVE_PACKAGE = 'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa'

    def test_pre_evicts_oldest_retired_image_caches_only_above_high_watermark(self):
        retired_oldest = rust_cache(
            1, self.OLD_NATIVE, size=3_000_000_000,
            created='2026-12-01T00:00:00Z', accessed='2026-12-02T00:00:00Z',
        )
        retired_middle = rust_cache(
            2, self.OLD_ORDINARY, size=3_000_000_000,
            created='2026-12-02T00:00:00Z', accessed='2026-12-03T00:00:00Z',
        )
        retired_newest = rust_cache(
            3, self.OLD_WASM, size=1_500_000_000,
            created='2026-12-03T00:00:00Z', accessed='2026-12-04T00:00:00Z',
        )
        active_dep = rust_cache(
            4, self.ACTIVE_PACKAGE, size=8_500_000_000,
            created='2026-12-05T08:00:00Z', accessed='2026-12-05T11:00:00Z',
        )
        entries = [retired_newest, retired_oldest, retired_middle, active_dep]  # 16.0 GB total, no replacements yet.

        # Below high watermark (e.g. 22 GB limit -> 16 GB target): zero pre-evictions without replacement.
        ample = maintenance.plan_recovery(entries, self.RUN_START, repository_limit_bytes=22_000_000_000)
        self.assertEqual(ample['delete'], [])
        self.assertEqual(ample['retired_namespaces']['pre_evicted_ids'], [])

        # At 20 GB limit (target = 14 GB, observed = 16 GB): evicts ONLY oldest-accessed retired image (ID 1, 3 GB -> 13 GB <= 14 GB).
        bounded = maintenance.plan_recovery(entries, self.RUN_START, repository_limit_bytes=20_000_000_000)
        self.assertEqual([item['id'] for item in bounded['delete']], [1])
        self.assertEqual(bounded['delete'][0]['reason'], 'high-watermark retired image pre-eviction')
        self.assertEqual(bounded['delete'][0]['superseded_by_family'], maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE)
        self.assertNotIn('replacement_family', bounded['delete'][0])
        self.assertEqual(bounded['retired_namespaces']['pre_evicted_ids'], [1])
        self.assertEqual(bounded['rotation']['projected_repository_bytes'], 13_000_000_000)

        # Under tighter 18 GB limit (target = 12 GB): evicts IDs 1 and 2 (16 - 6 = 10 GB <= 12 GB), keeping ID 3 and active ID 4.
        tighter = maintenance.plan_recovery(entries, self.RUN_START, repository_limit_bytes=18_000_000_000)
        self.assertEqual([item['id'] for item in tighter['delete']], [1, 2])
        self.assertEqual(tighter['retired_namespaces']['pre_evicted_ids'], [1, 2])

    def test_never_pre_evicts_legacy_host_active_other_refs_zero_byte_or_active_read_entries(self):
        legacy_host = rust_cache(1, 'ci-shared-native-trusted-v3', size=4_000_000_000,
                                 created='2026-12-01T00:00:00Z', accessed='2026-12-01T01:00:00Z')
        legacy_web = rust_cache(2, 'release-packages-web-wasm-trusted-v2', size=4_000_000_000,
                                created='2026-12-01T00:00:00Z', accessed='2026-12-01T01:00:00Z')
        other_ref = rust_cache(3, self.OLD_ORDINARY, ref='refs/tags/v1.0.0', size=4_000_000_000,
                               created='2026-12-01T00:00:00Z', accessed='2026-12-01T01:00:00Z')
        zero_bytes = rust_cache(4, self.OLD_ORDINARY, size=0,
                                created='2026-12-01T00:00:00Z', accessed='2026-12-01T01:00:00Z')
        active_read = rust_cache(5, self.OLD_NATIVE, size=4_000_000_000,
                                 created='2026-12-01T00:00:00Z', accessed=self.RUN_START)
        active_ns = rust_cache(6, 'ci-formal-debug-deps-trusted-v1', size=4_000_000_000,
                               created='2026-12-01T00:00:00Z', accessed='2026-12-01T01:00:00Z')
        plan = maintenance.plan_recovery(
            [legacy_host, legacy_web, other_ref, zero_bytes, active_read, active_ns],
            self.RUN_START, repository_limit_bytes=20_000_000_000,
        )
        self.assertEqual(plan['delete'], [])
        self.assertEqual(plan['retired_namespaces']['pre_evicted_ids'], [])

    def test_maintain_applies_pre_eviction_and_cancels_on_revalidation_activity(self):
        retired = rust_cache(
            1, self.OLD_ORDINARY, size=3_500_000_000,
            created='2026-12-01T00:00:00Z', accessed='2026-12-02T00:00:00Z',
        )
        active_dep = rust_cache(
            2, 'ci-shared-native-trusted-v4', size=14_000_000_000,
            created='2026-12-04T00:00:00Z', accessed='2026-12-05T10:00:00Z',
        )
        first = [retired, active_dep]  # 17.5 GB > 14.0 GB target

        # Revalidation sees recent access -> cancels deletion.
        accessed_second = [dict(retired, last_accessed_at=self.RUN_START), active_dep]
        api_cancel = api_with(first, accessed_second, accessed_second)
        api_cancel.request.return_value = {'max_cache_size_gb': 20}
        cancelled = maintenance.maintain(
            api_cancel, run_started_at=self.RUN_START, recover=True, apply=True,
            repository_budget_bytes=20_000_000_000,
        )
        self.assertEqual(cancelled['deleted_ids'], [])
        api_cancel.delete_cache.assert_not_called()

        # Stable two-inventory revalidation -> deletes ID 1 without needing replacement present, unlocking cold admission.
        api_ok = api_with(first, first, [active_dep])
        api_ok.request.return_value = {'max_cache_size_gb': 20}
        completed = maintenance.maintain(
            api_ok, run_started_at=self.RUN_START, recover=True, apply=True,
            repository_budget_bytes=20_000_000_000,
        )
        self.assertEqual(completed['status'], 'completed')
        self.assertEqual(completed['deleted_ids'], [1])
        self.assertEqual(completed['deleted_namespace_ids'], [1])
        api_ok.delete_cache.assert_called_once_with(1)


if __name__ == '__main__':
    unittest.main()
