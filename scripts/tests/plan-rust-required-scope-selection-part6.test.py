#!/usr/bin/env python3
import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('selector', HERE / 'plan-rust-required-scope.py')
selector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(selector)


class SelectionPart6(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.previous = Path.cwd()
        os.chdir(self.temp.name)
        self.git('init', '-q')
        self.git('config', 'user.email', 'ci@example.invalid')
        self.git('config', 'user.name', 'CI fixture')
        self.write('Cargo.toml', '[workspace]\nmembers=["crates/*"]\n[workspace.dependencies]\ncore={path="crates/core"}\n')
        for package in ['core', 'consumer', 'other']:
            manifest = f'[package]\nname="{package}"\nversion="0.1.0"\n'
            if package == 'consumer':
                manifest += '[target.\'cfg(unix)\'.dev-dependencies]\ncore={workspace=true,optional=true}\n'
            manifest += '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n'
            self.write(f'crates/{package}/Cargo.toml', manifest)
            self.write(f'crates/{package}/src/lib.rs', '')
        self.write('doc/readme.md', 'ordinary doc')
        # Plans that grant an optional execution protocol also inspect its
        # declaration in this immutable tested source, independently of policy.
        self.write('scripts/ci-required-scope.json', (HERE / 'ci-required-scope.json').read_text())
        self.base = self.commit()
        groups = ['baseline', 'rust_baseline', 'core', 'consumer', 'other', *selector.PLATFORM_GROUPS]
        self.config = {'groups': groups, 'resources': {g: [] for g in groups},
                       'package_groups': {p: [p] for p in ['core', 'consumer', 'other']},
                       'rules': [{'match': ['doc/**'], 'groups': [], 'reason': 'doc'}]}

    def tearDown(self):
        os.chdir(self.previous)
        self.temp.cleanup()

    def git(self, *args):
        return subprocess.check_output(['git', *args], stderr=subprocess.DEVNULL).decode().strip()

    def write(self, path, content):
        Path(path).parent.mkdir(parents=True, exist_ok=True)
        Path(path).write_text(content)

    def commit(self):
        self.git('add', '-A')
        self.git('commit', '-qm', 'fixture')
        return self.git('rev-parse', 'HEAD')

    def plan(self, head=None):
        return selector.select(self.config, self.base, head or self.commit())

    def native_generated_fixture(self, register=True):
        # Retain the real producer and its three OUT_DIR consumers. A workspace
        # without these sources failed to reproduce the docs-only over-selection.
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        package = 'oasis7_chain_runtime'
        directory = 'crates/' + package
        producer = directory + '/build.rs'
        consumer = directory + '/src/host/native_environment_capture_worker.rs'
        self.write(directory + '/Cargo.toml', f'[package]\nname="{package}"\nversion="0.1.0"\n')
        self.write(directory + '/src/lib.rs', '')
        for path in (producer, consumer):
            self.write(path, (HERE.parent / path).read_text())
        self.write('Cargo.lock', '# existing workspace lock\n')
        self.base = self.commit()
        declaration = {
            'package': package,
            'producer': producer,
            'producer_sha256': hashlib.sha256(selector.git('show', f'{self.base}:{producer}')).hexdigest(),
            'outputs': ['native-build-metadata.txt', 'native-toolchain.txt', 'native-Cargo.lock'],
        }
        if register:
            self.config['generated_inputs'] = [declaration]
        return producer, consumer, declaration

    def assert_unresolved_document(self, label):
        self.write('doc/readme.md', label)
        plan = self.plan()
        self.assertEqual(plan['scope'], 'full')
        self.assertEqual(set(plan['groups']), set(self.config['groups']))
        self.assertIn('unresolved embedded consumer input: doc/readme.md', plan['reasons'])
        self.base = self.git('rev-parse', 'HEAD')

    def test_unknown_input_cli_fails_without_success_outputs(self):
        self.write('unknown.file', 'unregistered input')
        head = self.commit()
        config = Path('config.json')
        config.write_text(json.dumps(self.config))
        process = subprocess.run([sys.executable, str(HERE / 'plan-rust-required-scope.py'),
                                  '--config', str(config), '--base-ref', self.base,
                                  '--head-ref', head, '--github-output', 'github-output',
                                  '--output', 'plan.json'], text=True, capture_output=True)
        self.assertEqual(process.returncode, 2, process.stderr)
        self.assertIn('unknown.file', process.stderr)
        self.assertIn('trusted baseline', process.stderr)
        self.assertEqual(process.stdout, '')
        self.assertFalse(Path('github-output').exists())
        self.assertFalse(Path('plan.json').exists())

    def test_workflow_uses_trusted_rules_and_emits_no_success_on_unknown(self):
        for name in ('plan-rust-required-scope.py', 'ci-required-result.py', 'ci-formal-plan.py',
                     'ci-formal-process-suites.json'):
            self.write('scripts/' + name, (HERE / name).read_text())
        if (HERE / 'run-ci-authority-python.py').is_file():
            self.write('scripts/run-ci-authority-python.py', (HERE / 'run-ci-authority-python.py').read_text())
        if (HERE / 'ci_engine').is_dir():
            for ef in sorted((HERE / 'ci_engine').rglob('*.py')):
                self.write('scripts/' + ef.relative_to(HERE).as_posix(), ef.read_text())
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        self.base = self.commit()
        self.write('unknown.file', 'unregistered input')
        candidate = dict(self.config, rules=[*self.config['rules'],
                         {'match': ['unknown.file'], 'groups': [], 'reason': 'self exemption'}])
        self.write('scripts/ci-required-scope.json', json.dumps(candidate))
        head = self.commit()
        workflow = (HERE.parent / '.github/workflows/rust.yml').read_text()
        step = workflow.split('        name: Select using trusted baseline Git data', 1)[1]
        step = step.split('\n      - ', 1)[0]
        script = textwrap.dedent(step.split('        run: |\n', 1)[1])
        with tempfile.TemporaryDirectory() as temporary:
            runner = Path(temporary)
            (runner / 'bin').mkdir()
            (runner / 'bin/python3').symlink_to(sys.executable)
            env = dict(os.environ, BASE_SHA=self.base, SOURCE_SHA=head, EVENT_NAME='pull_request',
                       RUNNER_TEMP=str(runner), GITHUB_OUTPUT=str(runner / 'outputs'),
                       GITHUB_STEP_SUMMARY=str(runner / 'summary'),
                       PATH=str(runner / 'bin') + os.pathsep + os.environ['PATH'])
            process = subprocess.run(['bash', '-c', script], env=env, text=True, capture_output=True)
            self.assertNotEqual(process.returncode, 0)
            self.assertIn('unknown.file', process.stderr)
            self.assertFalse((runner / 'outputs').exists())
            self.assertFalse((runner / 'selection.json').exists())

    def test_docs_baseline_only(self):
        self.write('doc/readme.md', 'changed')
        self.assertEqual(self.plan()['groups'], ['baseline'])

    def test_real_wasm_fixture_sources_do_not_expand_unrelated_documents(self):
        # These production test strings caused the docs-only full fallback in #5177.
        for name in ('source_inputs_tests.rs', 'producer_recipe.rs', 'producer_recipe_guard.rs'):
            source = HERE.parent / 'crates/oasis7_wasm_build/src' / name
            self.write('crates/core/src/' + name, source.read_text())
        self.base = self.commit()
        self.write('doc/readme.md', 'unrelated document with real fixture sources present')
        plan = self.plan()
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(plan['groups'], ['baseline'])

    def test_rust_quoted_examples_and_comments_are_not_embedded_inputs(self):
        cases = {
            'ordinary': r'const S: &str = "include_str!(\"missing.txt\"); include_bytes!(env!(\"NO\"));";',
            'byte_and_c': r'const B: &[u8] = b"include_bytes!(\"missing.txt\")"; const C: &core::ffi::CStr = c"include_str!(\"missing.txt\")";',
            'raw_delimiters': r'''const A: &str = r###"include_str!(env!("NO")); "# include_bytes!(env!("NO")); "##"###;
                const B: &[u8] = br##"include_bytes!(env!("NO"))"#"##;
                const C: &core::ffi::CStr = cr#"include_str!(env!("NO"))"#;''',
            'nested_comments': '''/* outer include_str!(env!("NO"))
                /* nested include_bytes!(env!("NO")) */ still outer */
                // include_bytes!(env!("NO"))
                /// include_str!(env!("NO"))
                pub fn documented() {}''',
            'characters_and_lifetimes': r'''fn example<'a>(value: &'a str) -> &'a str {
                let _ = '"'; let _ = b'\''; let _ = '\u{22}';
                let _ = "include_str!(\"missing.txt\")"; value
            }''',
            'identifier_boundary': 'not_include_str!(env!("NOT_AN_INCLUDE"));',
            'unicode_identifier_boundary': 'e\u0301include_str!(env!("NOT_AN_INCLUDE"));',
            'quoted_real_path': r'''const EXAMPLE: &str = r##"include_str!("../../../doc/readme.md")"##;''',
            'literal_suffixes': r'''discard!("example"include_str!(env!("NO")));
                discard!(r#"example"#include_bytes!(env!("NO")));
                discard!(b'x'include_str!(env!("NO")));
                discard!(1include_str!(env!("NO")));
                discard!(1.0include_bytes!(env!("NO")));''',
        }
        for label, source in cases.items():
            with self.subTest(case=label):
                self.write('crates/core/src/lib.rs', source)
                self.base = self.commit()
                self.write('doc/readme.md', 'unrelated document: ' + label)
                plan = self.plan()
                self.assertEqual(plan['scope'], 'targeted')
                self.assertEqual(plan['groups'], ['baseline'])

    def test_real_include_after_quoted_examples_keeps_document_consumers(self):
        source = r'''fn sample<'a>(value: &'a str) -> &'a str {
            let _ = '"'; let _ = b'\''; let _ = r##"include_str!(env!("NO"))"##;
            value
        }
        const DOCUMENT: &str = include_str!("../../../doc/readme.md");'''
        self.write('crates/core/src/lib.rs', source)
        self.base = self.commit()
        self.write('doc/readme.md', 'real embedded document still changes consumers')
        plan = self.plan()
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']), {'baseline', 'rust_baseline', 'core', 'consumer'})

    def test_real_byte_and_raw_path_literals_keep_fixture_consumers(self):
        for literal in ('b"doc/readme.md"', 'br#"doc/readme.md"#',
                        'c"doc/readme.md"', 'cr#"doc/readme.md"#'):
            with self.subTest(literal=literal):
                self.write('crates/core/src/lib.rs', f'const PATH = {literal};')
                self.base = self.commit()
                self.write('doc/readme.md', 'fixture path: ' + literal)
                self.assertEqual(set(self.plan()['groups']),
                                 {'baseline', 'rust_baseline', 'core', 'consumer'})

    def test_include_after_field_colon_is_not_a_foreign_macro(self):
        for source in ('const S = Holder { text: include_str!("data.txt") };',
                       'json!({"value": include_str!("data.txt")});'):
            with self.subTest(source=source):
                self.write('crates/core/src/lib.rs', source)
                self.write('crates/core/src/data.txt', 'actual embedded input')
                self.base = self.commit()
                self.write('doc/readme.md', 'unrelated document: ' + source)
                self.assertEqual(self.plan()['groups'], ['baseline'])
                self.base = self.git('rev-parse', 'HEAD')
                self.write('crates/core/src/data.txt', source)
                self.assertEqual(set(self.plan()['groups']),
                                 {'baseline', 'rust_baseline', 'core', 'consumer'})

    def test_unknown_embed_diagnostics_identify_source_and_owner(self):
        self.write('crates/core/src/lib.rs', '\nconst D: &str = include_str!(env!("UNKNOWN"));')
        self.base = self.commit()
        self.write('doc/readme.md', 'unrelated document')
        plan = self.plan()
        self.assertEqual(plan['scope'], 'full')
        self.assertIn('unresolved Rust embed: crates/core/src/lib.rs:2 (core): '
                      'include_str!(env!("UNKNOWN"))', plan['reasons'])

    def test_standard_library_include_paths_keep_precise_consumers(self):
        for namespace in ('std::', 'core::', '::std::', '::core::'):
            with self.subTest(namespace=namespace):
                self.write('doc/embedded.md', 'actual embedded document')
                self.write('crates/core/src/lib.rs',
                           f'const D: &str = {namespace}include_str!("../../../doc/embedded.md");')
                self.base = self.commit()
                self.write('doc/readme.md', 'unrelated document: ' + namespace)
                self.assertEqual(self.plan()['groups'], ['baseline'])
                self.base = self.git('rev-parse', 'HEAD')
                self.write('doc/embedded.md', 'changed: ' + namespace)
                self.assertEqual(set(self.plan()['groups']),
                                 {'baseline', 'rust_baseline', 'core', 'consumer'})
        self.write('crates/core/src/lib.rs',
                   'const D: &str = foreign::std::include_str!("../../../doc/embedded.md");')
        self.base = self.commit()
        self.assert_unresolved_document('foreign macro is not a registered builtin')

    def test_real_include_token_variants_never_skip_document_consumers(self):
        sources = (
            'const D: &str = include_str /* separator */ ! ("../../../doc/readme.md");',
            'const D: &str = include_str!["../../../doc/readme.md"];',
            'const D: &str = include_str!{"../../../doc/readme.md"};',
            'const D: &str = std::include_str!(r"../../../doc/readme.md");',
            'macro_rules! document { () => { include_str!("../../../doc/readme.md") }; }',
        )
        for index, source in enumerate(sources):
            with self.subTest(source=source):
                self.write('crates/core/src/lib.rs', source)
                self.base = self.commit()
                self.write('doc/readme.md', f'actual include variant {index}')
                # Unsupported expression forms may stay conservative, but cannot skip readers.
                self.assertTrue({'core', 'consumer'}.issubset(self.plan()['groups']))

    def test_real_dynamic_include_survives_literal_and_comment_scanning(self):
        sources = (
            r'const EXAMPLE: &str = "include_str!(\"fixture\")"; const D: &str = include_str!(env!("UNKNOWN"));',
            r'''fn f<'a>(value: &'a str) -> &'static str {
                let _ = '"'; let _ = b'\''; let _ = value; include_str!(env!("UNKNOWN"))
            }''',
            'opaque!(include_bytes!(env!("UNKNOWN")));',
            'macro_rules! dynamic { () => { include_str!(env!("UNKNOWN")) }; }',
            'const D: &str = include_str /* separator */ ! [env!("UNKNOWN")];',
        )
        for index, source in enumerate(sources):
            with self.subTest(source=source):
                self.write('crates/core/src/lib.rs', source)
                self.base = self.commit()
                self.write('doc/readme.md', f'unrelated document with dynamic include {index}')
                self.assertEqual(self.plan()['scope'], 'full')

    def test_registered_generated_inputs_ignore_fixture_strings_without_hiding_dynamic_calls(self):
        _, consumer, _ = self.native_generated_fixture()
        original = Path(consumer).read_text()
        example = r'const EXAMPLE: &str = "include_str!(concat!(env!(\"OUT_DIR\"), \"/not-registered\"))";'
        self.write(consumer, original + '\n' + example + '\n')
        self.base = self.commit()
        self.write('doc/readme.md', 'registered real outputs plus a fixture string')
        self.assertEqual(self.plan()['groups'], ['baseline'])
        self.write(consumer, original + '\n' + example + '\nconst UNKNOWN: &str = include_str!(env!("OTHER_INPUT"));\n')
        self.base = self.commit()
        self.assert_unresolved_document('real dynamic call cannot be cancelled by registered outputs')

    def test_macro_namespace_parameter_cannot_claim_registered_generated_output(self):
        _, consumer, _ = self.native_generated_fixture()
        original = Path(consumer).read_text()
        for namespace in ('std', 'core'):
            with self.subTest(namespace=namespace):
                dynamic = ('macro_rules! input { ($' + namespace + ':ident) => { $' + namespace
                           + '::include_str!(concat!(env!("OUT_DIR"), "/native-toolchain.txt")) }; }')
                self.write(consumer, original + '\n' + dynamic + '\n')
                self.base = self.commit()
                self.assert_unresolved_document('namespace parameter: ' + namespace)

    def test_scoped_github_controls_select_only_governance(self):
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        paths = (
            '.github/ISSUE_TEMPLATE/code-development.yml',
            '.github/ISSUE_TEMPLATE/config.yml',
            '.github/ISSUE_TEMPLATE/decision.yml',
            '.github/ISSUE_TEMPLATE/defect.yml',
            '.github/ISSUE_TEMPLATE/document.yml',
            '.github/ISSUE_TEMPLATE/test.yml',
            '.github/instructions/pr-review.instructions.md',
            '.github/pull_request_template.md',
            '.github/workflows/codeql.yml',
        )
        for path in paths:
            self.write(path, '# original control\n')
        self.base = self.commit()
        for path in paths:
            with self.subTest(path=path):
                self.write(path, '# changed control\n')
                plan = self.plan()
                self.assertEqual(plan['scope'], 'targeted')
                self.assertEqual(set(plan['groups']), {'baseline', 'workflow_governance'})
                self.base = self.git('rev-parse', 'HEAD')

    def test_codeql_workflow_scope_keeps_rust_consumers_shared_controls_and_rename_endpoints(self):
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.config['package_groups'].update(core=['oasis7_required'], consumer=['node'])
        workflow = '.github/workflows/codeql.yml'
        self.write(workflow, '# diagnostic\n')
        self.base = self.commit()
        self.write(workflow, '# diagnostic and product change\n')
        self.write('crates/core/src/lib.rs', '// actual product change\n')
        expected = {'baseline', 'workflow_governance', 'rust_baseline', 'oasis7_required', 'node'}
        plan = self.plan()
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']), expected)

        self.write('crates/core/src/lib.rs',
                   'const INPUT: &str = include_str!("../../../' + workflow + '");\n')
        self.base = self.commit()
        self.write(workflow, '# changed real embedded input\n')
        self.assertEqual(set(self.plan()['groups']), expected)

        self.base = self.git('rev-parse', 'HEAD')
        self.write('Cargo.lock', '# shared build input\n')
        self.write(workflow, '# diagnostic plus shared control\n')
        plan = self.plan()
        self.assertEqual(plan['scope'], 'full')
        self.assertIn('shared build or CI control changed: Cargo.lock', plan['reasons'])

        self.base = self.git('rev-parse', 'HEAD')
        renamed = '.github/workflows/codeql-copy.yml'
        self.git('mv', workflow, renamed)
        plan = self.plan()
        self.assertEqual(plan['scope'], 'full')
        self.assertIn('shared build or CI control changed: ' + renamed, plan['reasons'])

    def test_scoped_github_controls_do_not_exempt_unknown_or_shared_controls(self):
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        for path in (
                '.github/ISSUE_TEMPLATE/future.yml', '.github/workflows/codeql-new.yml',
                '.github/workflows/rust.yml', '.github/actions/shared/action.yml',
                'scripts/ci-tests.sh', 'Cargo.lock'):
            with self.subTest(path=path):
                self.write(path, '# independent or shared control\n')
                self.assertEqual(self.plan()['scope'], 'full')
                self.base = self.git('rev-parse', 'HEAD')
        self.config.pop('scoped_control_paths', None)
        self.config.pop('python_control_contract_version', None)
        self.config.pop('python_control_contracts', None)
        self.write('.github/pull_request_template.md', 'old trusted baseline remains conservative')
        self.assertEqual(self.plan()['scope'], 'full')

    def test_scoped_github_controls_keep_mixed_changes_and_embedded_consumers(self):
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.config['package_groups'].update(core=['oasis7_required'], consumer=['node'])
        path = '.github/pull_request_template.md'
        self.write(path, 'ordinary template')
        self.write('crates/core/src/lib.rs', '// independent library change')
        plan = self.plan()
        expected = {'baseline', 'workflow_governance', 'rust_baseline', 'oasis7_required', 'node'}
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']), expected)

        self.write('crates/core/src/lib.rs', 'const TEMPLATE: &str = include_str!("../../../' + path + '");')
        self.base = self.commit()
        self.write(path, 'real embedded template changed')
        plan = self.plan()
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']), expected)

        self.base = self.git('rev-parse', 'HEAD')
        self.write(path, 'template plus a shared control')
        self.write('Cargo.lock', '# changed lock')
        self.assertEqual(self.plan()['scope'], 'full')

    def test_scoped_github_controls_keep_deletions_and_both_rename_endpoints(self):
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        first = '.github/ISSUE_TEMPLATE/document.yml'
        second = '.github/ISSUE_TEMPLATE/test.yml'
        self.write(first, 'unique existing metadata')
        self.base = self.commit()
        self.git('mv', first, second)
        plan = self.plan()
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']), {'baseline', 'workflow_governance'})
        self.base = self.git('rev-parse', 'HEAD')
        Path(second).unlink()
        plan = self.plan()
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']), {'baseline', 'workflow_governance'})

        self.write(first, 'unique metadata renamed outside the approved paths')
        self.base = self.commit()
        self.git('mv', first, '.github/ISSUE_TEMPLATE/future.yml')
        self.assertEqual(self.plan()['scope'], 'full')

    def test_scoped_github_metadata_rename_does_not_lose_previous_source_owner(self):
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.config['package_groups'].update(core=['oasis7_required'], consumer=['node'])
        self.write('crates/core/src/lib.rs', '// source renamed into a metadata path')
        self.base = self.commit()
        Path('.github').mkdir()
        self.git('mv', 'crates/core/src/lib.rs', '.github/pull_request_template.md')
        plan = self.plan()
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']),
                         {'baseline', 'workflow_governance', 'rust_baseline', 'oasis7_required', 'node'})

    def test_scoped_control_configuration_rejects_ambiguous_or_unowned_paths(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        malformed = (
            [],
            {'.github/workflows/*.yml': ['workflow_governance']},
            {'.github/../Cargo.toml': ['workflow_governance']},
            {'.github//pull_request_template.md': ['workflow_governance']},
            {'.github\\pull_request_template.md': ['workflow_governance']},
            {'/.github/pull_request_template.md': ['workflow_governance']},
            {'scripts/ci-tests.sh': ['workflow_governance']},
            {'.github/pull_request_template.md': ['nonexistent_group']},
            {'.github/pull_request_template.md': ['workflow_governance', 'workflow_governance']},
            {'.github/pull_request_template.md': 'workflow_governance'},
        )
        for mapping in malformed:
            with self.subTest(mapping=mapping):
                candidate = dict(config, scoped_control_paths=mapping)
                with self.assertRaises(ValueError):
                    selector.select(candidate, self.base, self.base)

    def test_optional_target_dev_reverse_consumer(self):
        self.write('crates/core/src/lib.rs', '// changed')
        self.assertEqual(set(self.plan()['groups']), {'baseline', 'rust_baseline', 'core', 'consumer'})

    def test_deleted_dependency_uses_old_graph(self):
        self.write('crates/consumer/Cargo.toml', '[package]\nname="consumer"\nversion="0.1.0"\n')
        self.write('crates/core/src/lib.rs', '// changed')
        head = self.commit()
        affected = selector.reverse_consumers({'core'}, selector.cargo_graph(self.base)[1])
        self.assertIn('consumer', affected)
        self.assertEqual(self.plan(head)['scope'], 'full')  # manifest changes always conservative

    def test_new_reverse_consumer_and_renamed_dependency(self):
        self.write('crates/other/Cargo.toml', '[package]\nname="other"\nversion="0.1.0"\n[dependencies]\nalias={package="core",path="../core"}\n')
        head = self.commit()
        self.assertIn('other', selector.reverse_consumers({'core'}, selector.cargo_graph(head)[1]))

    def test_move_covers_both_packages(self):
        self.write('crates/core/src/moved.rs', 'unique move contents')
        self.base = self.commit()
        self.git('mv', 'crates/core/src/moved.rs', 'crates/other/src/moved.rs')
        self.assertTrue({'core', 'consumer', 'other'}.issubset(self.plan()['groups']))

    def test_deleted_source_old_owner(self):
        Path('crates/core/src/lib.rs').unlink()
        self.assertIn('consumer', self.plan()['groups'])

    def test_unusual_path_nul_diff_json_safe(self):
        path = 'crates/core/src/space;line\nname.rs'
        self.write(path, 'contents')
        head = self.commit()
        self.assertIn(path, selector.changed_paths(self.base, head))
        self.assertIn('consumer', self.plan(head)['groups'])
        self.assertNotIn('\n', json.dumps(self.plan(head)))

    def test_embedded_document_consumed(self):
        self.write('crates/core/src/lib.rs', 'const D:&str=include_str!("../../../doc/readme.md");')
        self.base = self.commit()
        self.write('doc/readme.md', 'changed consumer input')
        self.assertIn('consumer', self.plan()['groups'])

    def test_build_lock_control_and_graph_failure_full(self):
        for path in ['Cargo.lock', 'crates/core/build.rs', '.github/workflows/test.yml']:
            with self.subTest(path=path):
                self.write(path, 'change')
                self.assertEqual(self.plan()['scope'], 'full')
        self.assertEqual(self.plan('absent-object')['scope'], 'full')

    def test_tested_merge_extra_paths(self):
        self.write('doc/readme.md', 'source doc')
        source = self.commit()
        self.write('crates/other/src/lib.rs', '// actual merge')
        tested = self.commit()
        plan = selector.select(self.config, self.base, source, tested)
        self.assertIn('other', plan['groups'])
        self.assertEqual(plan['scope'], 'full')  # unverifiable merge topology

    def test_pristine_ring_requires_exact_native_inputs_and_harness(self):
        directory = selector._PRISTINE_RING
        vendor_source = f'{directory}/src/lib.rs'
        archived = {
            'Cargo.toml': '[package]\nname="ring"\nversion="0.17.14"\n',
            'Cargo.lock': 'version = 4\n',
            'src/lib.rs': '#[cfg(test)] mod tests { #[test] fn original() {} }\n',
            'crypto/native.c': 'unsigned int native(void) { return 1; }\n',
            'pregenerated/native.S': '.text\n',
            'pregenerated/windows.obj': 'archive binary fixture',
        }
        archive = 'a' * 64
        rows = [f'{path}\0{hashlib.sha256(data.encode()).hexdigest()}\n'
                for path, data in sorted(archived.items())]
        raw_pin = json.dumps({
            'crate_archive_sha256': archive,
            'archive_file_count': len(rows),
            'archive_tree_sha256': hashlib.sha256(''.join(rows).encode()).hexdigest(),
        })
        with patch.object(selector, '_PRISTINE_RING_PIN_SHA256', hashlib.sha256(raw_pin.encode()).hexdigest()):
            self.write(selector._PRISTINE_RING_PIN, raw_pin)
            self.write(selector._PRISTINE_RING_NAMESPACE_PIN,
                       (HERE / 'ci-ring-0.17.14-linux-namespace.json').read_text())
            self.write(selector._PRISTINE_RING_FIXTURES, (HERE / 'ci-prepare-linux-gateway-ring-fixtures.py').read_text())
            driver = (HERE / 'ci-tests.sh').read_text()
            self.write('scripts/ci-tests.sh', driver)
            Path('scripts/ci-tests.sh').chmod(0o755)
            registry = 'registry+https://github.com/rust-lang/crates.io-index'
            lock = f'version = 4\n[[package]]\nname="ring"\nversion="0.17.14"\nsource="{registry}"\nchecksum="{archive}"\n'
            self.write('Cargo.lock', lock)
            policy = self.commit()

            root_manifest = f'[workspace]\nmembers=["crates/*"]\nexclude=["{directory}"]\n'
            root_manifest += '[workspace.dependencies]\ncore={path="crates/core"}\n'
            self.write('Cargo.toml', root_manifest)
            for path, data in archived.items():
                self.write(f'{directory}/{path}', data)
            good = self.commit()

            def bootstrap(head):
                return selector.patched_vendor_bootstrap_sources(
                    policy, head, [vendor_source], policy_ref=policy)

            self.assertEqual(bootstrap(good), {vendor_source})
            graph = selector.cargo_graph(good, policy_ref=policy)
            self.assertNotIn('ring', graph[0])
            config = json.loads((HERE / 'ci-required-scope.json').read_text())
            plan = selector.select(config, policy, good, profile='pr-fast')
            self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(plan['groups']))

            for path, changed, expected in (
                (f'{directory}/crypto/native.c', '/* changed */', 'content differs'),
                (f'{directory}/pregenerated/native.S', '.data\n', 'content differs'),
                (f'{directory}/pregenerated/windows.obj', 'edited object', 'content differs'),
                (f'{directory}/.cargo/config.toml', '[build]\n', 'file count differs'),
                ('Cargo.lock', lock.replace(archive, 'b' * 64), 'Registry lock source'),
                ('Cargo.toml', root_manifest + f'[patch.crates-io]\nring={{path="{directory}"}}\n',
                 'cannot override the root registry package'),
                ('.cargo/config.toml', f'paths=["{directory}"]\n', 'Cargo config overrides'),
                ('crates/consumer/Cargo.toml', '[package]\nname="consumer"\nversion="0.1.0"\n'
                 '[target.\'cfg(unix)\'.build-dependencies]\n'
                 f'alias={{package="ring",path="../../{directory}"}}\n', 'path consumer'),
                (selector._PRISTINE_RING_FIXTURES, '# replaced', 'trusted native test and release harness'),
                ('scripts/ci-tests.sh', driver.replace(
                    'cargo test --locked --manifest-path ./vendor/ring', 'echo ignored ./vendor/ring'),
                 'trusted native test and release harness'),
            ):
                with self.subTest(path=path):
                    self.git('checkout', '-q', good)
                    self.write(path, changed)
                    with self.assertRaisesRegex(selector.ScopedVendorTopologyError, expected):
                        bootstrap(self.commit())

            for config_path in ('.cargo/config', '.cargo/config.toml'):
                with self.subTest(config_path=config_path):
                    self.git('checkout', '-q', good)
                    self.write(config_path, '[source.crates-io]\nreplace-with="local"\n'
                               '[source.local]\ndirectory="./registry"\n')
                    drifted = self.commit()
                    with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'Cargo config overrides'):
                        bootstrap(drifted)
                    with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'Cargo config overrides'):
                        selector.cargo_graph(drifted, policy_ref=drifted)

            self.git('checkout', '-q', good)
            self.write('.cargo/config.toml', 'include = "../registry-selection.toml"\n')
            self.write('registry-selection.toml', '[source.crates-io]\nreplace-with="local"\n')
            inherited = self.commit()
            with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'Cargo config overrides'):
                selector.cargo_graph(inherited, policy_ref=inherited)

            self.git('checkout', '-q', good)
            self.write('config-proxy.toml', 'paths=["elsewhere"]\n')
            Path('.cargo').mkdir()
            Path('.cargo/config').symlink_to('../config-proxy.toml')
            with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'regular repository Cargo config files'):
                bootstrap(self.commit())

            self.git('checkout', '-q', good)
            native = Path(directory) / 'crypto/native.c'
            native.unlink()
            native.symlink_to('not-committed.c')
            with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'unqualified pristine Ring tree entry'):
                selector.cargo_graph(self.commit(), policy_ref=policy)


    def test_ring_namespace_requires_an_exact_stock_to_namespace_transition(self):
        directory = selector._PRISTINE_RING
        variant_files = {
            'Cargo.toml': ('[package]\nname="ring"\nversion="0.17.14"\n',
                           '[package]\nname="oasis7_ring_rsa"\nversion="0.17.14"\n'),
            'Cargo.lock': ('name="ring"\n', 'name="oasis7_ring_rsa"\n'),
            'pregenerated/ring_core_generated/prefix_symbols.h': ('stock c', 'namespace c'),
            'pregenerated/ring_core_generated/prefix_symbols_asm.h': ('stock asm', 'namespace asm'),
        }
        original_source = f'{directory}/src/lib.rs'
        probe_input = 'scripts/fixtures/gateway-ring-namespace/probe-main.rs.in'
        probe = 'fn main() {}\n'
        archive = 'a' * 64

        def digest(data):
            return hashlib.sha256(data.encode()).hexdigest()

        def fingerprint(index):
            inputs = {path: variants[index] for path, variants in variant_files.items()}
            inputs['src/lib.rs'] = 'fn exact() {}\n'
            return digest(''.join(f'{path}\0{digest(data)}\n' for path, data in sorted(inputs.items())))

        original = json.dumps({'crate_archive_sha256': archive, 'archive_file_count': 5,
                               'archive_tree_sha256': fingerprint(0)})
        namespace = json.dumps({
            'namespaced_tree_sha256': fingerprint(1),
            'package_overrides': {path: {'stock_sha256': digest(stock), 'namespaced_sha256': digest(namespaced)}
                                  for path, (stock, namespaced) in variant_files.items()},
            'probe_inputs': {probe_input: {'path': 'dual-link/src/main.rs', 'sha256': digest(probe)}},
        })
        with patch.object(selector, '_PRISTINE_RING_PIN_SHA256', digest(original)), patch.object(
                selector, '_PRISTINE_RING_NAMESPACE_PIN_SHA256', digest(namespace)):
            self.write(selector._PRISTINE_RING_PIN, original)
            self.write(selector._PRISTINE_RING_NAMESPACE_PIN, namespace)
            self.write(probe_input, probe)
            self.write('rust-toolchain.toml', '[toolchain]\nchannel="stable"\n')
            self.write(selector._PRISTINE_RING_FIXTURES, (HERE / 'ci-prepare-linux-gateway-ring-fixtures.py').read_text())
            driver = (HERE / 'ci-tests.sh').read_text()
            self.write('scripts/ci-tests.sh', driver)
            Path('scripts/ci-tests.sh').chmod(0o755)
            self.write('Cargo.lock', 'version = 4\n[[package]]\nname="ring"\nversion="0.17.14"\n'
                       'source="registry+https://github.com/rust-lang/crates.io-index"\n'
                       f'checksum="{archive}"\n')
            trust = self.commit()
            self.write('Cargo.toml', Path('Cargo.toml').read_text().replace(
                '[workspace]\n', f'[workspace]\nexclude=["{directory}"]\n'))
            self.write(original_source, 'fn exact() {}\n')
            for path, (stock, _) in variant_files.items():
                self.write(f'{directory}/{path}', stock)
            stock = self.commit()
            for path, (_, namespaced) in variant_files.items():
                self.write(f'{directory}/{path}', namespaced)
            namespaced = self.commit()

            config = json.loads((HERE / 'ci-required-scope.json').read_text())
            plan = selector.select(config, stock, namespaced, profile='pr-fast', policy_ref=trust)
            self.assertIn('rust_baseline', plan['groups'])
            for base, head in ((trust, namespaced), (namespaced, stock), (stock, trust)):
                with self.subTest(base=base, head=head), self.assertRaisesRegex(
                        selector.ScopedVendorTopologyError, 'must import stock'):
                    selector.select(config, base, head, profile='pr-fast', policy_ref=trust)
            with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'must import stock'):
                selector.patched_vendor_bootstrap_sources(trust, namespaced, [original_source], policy_ref=trust)

            preparer_spec = importlib.util.spec_from_file_location(
                'ring_preparer', HERE / 'ci-prepare-linux-gateway-ring-fixtures.py')
            preparer = importlib.util.module_from_spec(preparer_spec)
            preparer_spec.loader.exec_module(preparer)
            root = Path.cwd()
            for ref, namespace_mode in ((stock, False), (namespaced, True)):
                self.git('checkout', '-q', ref)
                with tempfile.TemporaryDirectory() as temporary:
                    stage = Path(temporary)
                    inputs, selected = preparer.stage_archive(root, stage, json.loads(original), json.loads(namespace))
                    self.assertEqual(selected, namespace_mode)
                    self.assertEqual(len(inputs), 6)
                    self.assertFalse((stage / 'dual-link').exists())
                    if selected:
                        # Live checkout changes cannot replace committed staged input bytes.
                        self.write(probe_input, 'dirty local copy')
                        try:
                            staged = preparer.stage_probe(root, stage, json.loads(namespace))
                            self.assertEqual(staged, {Path('dual-link/src/main.rs'): digest(probe)})
                            self.assertEqual((stage / 'dual-link/src/main.rs').read_text(), probe)
                        finally:
                            self.write(probe_input, probe)


            for path, value, expected in (
                (probe_input, 'fn main() { panic!(); }\n', 'probe input differs'),
                ('scripts/ci-tests.sh', driver.replace('nm --defined-only', 'echo bypassed'), 'trusted native test'),
                (original_source, 'fn forged() {}\n', 'archive content differs'),
            ):
                with self.subTest(path=path):
                    self.git('checkout', '-q', namespaced)
                    self.write(path, value)
                    with self.assertRaisesRegex(selector.ScopedVendorTopologyError, expected):
                        selector.select(config, stock, self.commit(), profile='pr-fast', policy_ref=trust)

            # Replay across the pre-namespace stock harness and the separately
            # trusted policy commit. Keep the untrusted end of the range atomic.
            preparer = (HERE / 'ci-prepare-linux-gateway-ring-fixtures.py').read_text()
            before_probe, after_probe = driver.split('      if [[ -f ./dual-link/Cargo.toml ]]; then\n', 1)
            old_driver = before_probe + after_probe.split('      fi\n', 1)[1]
            self.git('checkout', '-q', trust)
            self.write('scripts/ci-tests.sh', old_driver)
            self.write(selector._PRISTINE_RING_FIXTURES, '# historical stock preparer fixture\n')
            old_policy = self.commit()
            self.write('Cargo.toml', self.git('show', f'{stock}:Cargo.toml'))
            self.write(original_source, 'fn exact() {}\n')
            for path, (stock_bytes, _) in variant_files.items():
                self.write(f'{directory}/{path}', stock_bytes)
            historical_stock = self.commit()

            self.write('scripts/ci-tests.sh', driver)
            self.write(selector._PRISTINE_RING_FIXTURES, preparer)
            phase3_trust = self.commit()
            for path, (_, namespaced_bytes) in variant_files.items():
                self.write(f'{directory}/{path}', namespaced_bytes)
            phase3 = self.commit()
            plan = selector.select(config, old_policy, phase3, profile='main-fast', policy_ref=phase3_trust)
            self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(plan['groups']))
            with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'must import stock'):
                selector.select(config, self.base, phase3, profile='main-fast', policy_ref=trust)
            with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'trusted native test'):
                selector.select(config, historical_stock, phase3, profile='pr-fast', policy_ref=old_policy)

            self.write(probe_input, 'fn main() { panic!(); }\n')
            with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'probe input differs'):
                selector.select(config, old_policy, self.commit(), profile='main-fast', policy_ref=phase3)


class PostgresExecution(unittest.TestCase):
    tearDown = SelectionPart6.tearDown
    git = SelectionPart6.git
    write = SelectionPart6.write
    commit = SelectionPart6.commit

    def setUp(self):
        SelectionPart6.setUp(self)
        manifest = Path('crates/consumer/Cargo.toml')
        manifest.write_text(manifest.read_text().replace(',optional=true', ''))
        self.base = self.commit()

    def configuration(self):
        config = copy.deepcopy(self.config)
        for group in ('oasis7_required', 'formal_process', 'command_center', 'distfs'):
            config['groups'].append(group)
            config['resources'][group] = []
        config.update(fast_scope_version=1, oasis7_required_packages=['core', 'consumer', 'other'],
                      oasis7_required_wasm_packages=['core', 'other'], formal_risk_rules=[],
                      command_center_fast_paths=['tools/oasis7-command-center/ui/src/**'])
        config['package_groups'] = {name: ['oasis7_required'] for name in ('core', 'consumer', 'other')}
        config['package_groups']['core'].append('distfs')
        config['postgres_test_contract'] = {
            'version': 1, 'group': 'distfs', 'runner': 'scripts/ci-postgres.py',
            'server_version_num': 170012, 'module': 'crates/core/src/backend.rs',
            'source': 'crates/core/src/backend/tests.rs',
            'target': {'package': 'core', 'target_kind': 'lib', 'target_name': 'core',
                       'default_features': True, 'features': []},
            'case': 'backend::tests::acceptance'}
        return config

    def candidate(self, *, root='mod backend;', parent='#[cfg(test)] mod tests;',
                  body='#[test] #[ignore] fn acceptance() {}'):
        self.write('crates/core/src/lib.rs', root)
        self.write('crates/core/src/backend.rs', parent)
        self.write('crates/core/src/backend/tests.rs', body)
        return self.commit()

    def test_registered_real_target_and_qualified_case_execute_in_cargo(self):
        config = self.configuration()
        head = self.candidate()
        plan = selector.select(config, self.base, head, profile='pr-fast')
        proof = plan['postgres_test_contract']
        self.assertTrue(proof['required'])
        self.assertEqual(set(proof['proof_refs']), {self.base, head})
        self.assertIn('distfs', plan['groups'])
        env = dict(os.environ)
        env.pop('RUSTC_WRAPPER', None)
        result = subprocess.run(['cargo', 'test', '--offline', '-p', 'core', '--lib',
                                 proof['case'], '--', '--exact', '--ignored'],
                                text=True, capture_output=True, env=env, timeout=60)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('1 passed; 0 failed; 0 ignored;', result.stdout)

    def test_candidate_cannot_self_enrol_or_borrow_a_short_name(self):
        config = self.configuration()
        self.write('scripts/ci-required-scope.json', json.dumps(config))
        head = self.candidate()
        untrusted = copy.deepcopy(config)
        del untrusted['postgres_test_contract']
        with self.assertRaisesRegex(selector.TestPolicyError, 'trusted execution mapping'):
            selector.select(untrusted, self.base, head, profile='pr-fast')
        for key, value in [('case', 'elsewhere::acceptance'), ('source', 'crates/core/src/elsewhere.rs')]:
            altered = copy.deepcopy(config)
            altered['postgres_test_contract'][key] = value
            with self.subTest(key=key), self.assertRaisesRegex(selector.TestPolicyError, 'trusted execution mapping'):
                selector.select(altered, self.base, head, profile='pr-fast')
        for target in [
            dict(config['postgres_test_contract']['target'], target_name='missing'),
            dict(config['postgres_test_contract']['target'], package='other', target_name='other'),
        ]:
            altered = copy.deepcopy(config)
            altered['package_groups']['other'].append('distfs')
            altered['postgres_test_contract']['target'] = target
            with self.subTest(target=target), self.assertRaisesRegex(selector.TestPolicyError, 'trusted execution mapping'):
                selector.select(altered, self.base, head, profile='pr-fast')

    def test_conditions_missing_mount_aliases_and_extra_ignore_stay_rejected(self):
        config = self.configuration()
        cases = [
            {'root': ''},
            {'parent': '#[cfg(any())] mod tests;'},
            {'parent': '#[cfg(feature="test_tier_full")] mod tests;'},
            {'root': '#[path="backend.rs"] mod alias;'},
            {'root': 'mod backend; #[path="backend.rs"] mod duplicate;'},
            {'body': '#[test] #[cfg_attr(all(), ignore)] fn acceptance() {}'},
            {'body': '#[cfg(feature="test_tier_full")] #[test] #[ignore] fn acceptance() {}'},
            {'body': '#[test] #[ignore] fn acceptance() {} #[test] #[ignore] fn other() {}'},
            {'body': 'mod nested { #[test] #[ignore] fn acceptance() {} }'},
        ]
        for case in cases:
            with self.subTest(case=case):
                head = self.candidate(**case)
                with self.assertRaisesRegex(selector.TestPolicyError, 'trusted execution mapping|validated test feature'):
                    selector.select(config, self.base, head, profile='pr-fast')

    def test_absence_deletion_and_historical_full_keep_distinct_proofs(self):
        config = self.configuration()
        self.write('doc/readme.md', 'pre-registration')
        empty = self.commit()
        absent = selector.select(config, self.base, empty, profile='pr-fast')
        self.assertFalse(absent['postgres_test_contract']['required'])
        populated = self.candidate()
        self.write('crates/core/src/lib.rs', '')
        Path(config['postgres_test_contract']['module']).unlink()
        Path(config['postgres_test_contract']['source']).unlink()
        deleted = self.commit()
        removal = selector.select(config, populated, deleted, profile='pr-fast')
        self.assertTrue(removal['postgres_test_contract']['required'])
        historical = selector.full_plan(config, 'candidate-full', empty, policy_ref=populated)
        self.assertFalse(historical['postgres_test_contract']['required'])
        new_full = selector.full_plan(config, 'candidate-full', deleted, policy_ref=populated)
        self.assertTrue(new_full['postgres_test_contract']['required'])
        self.git('checkout', '-qb', 'unrelated', self.base)
        self.write('doc/readme.md', 'unrelated branch')
        unrelated = self.commit()
        fork = selector.full_plan(config, 'candidate-full', unrelated, policy_ref=populated)
        self.assertTrue(fork['postgres_test_contract']['required'])

    def test_distfs_clippy_allows_additional_non_ordinary_library_package(self):
        original = json.loads((HERE / 'ci-required-scope.json').read_text())
        expanded = copy.deepcopy(original)
        expanded['package_groups']['oasis7_distfs_extra'] = ['distfs', 'formal_process']
        expanded['package_capabilities']['oasis7_distfs_extra'] = {'ordinary_package': False}
        with self.assertRaisesRegex(ValueError, 'invalid DistFS Clippy command argv'):
            selector.validate_distfs_clippy_commands(expanded)
        expanded['distfs_clippy_commands'][0] = [
            '-p', 'oasis7_cas', '-p', 'oasis7_distfs_extra',
            '-p', 'oasis7_formal_protocol', '-p', 'oasis7_protected_bft', '--lib',
        ]
        selector.validate_distfs_clippy_commands(expanded)


if __name__ == '__main__':
    unittest.main()
