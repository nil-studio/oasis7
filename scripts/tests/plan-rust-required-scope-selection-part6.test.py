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
        consumer = directory + '/src/host/native_environment_capture.rs'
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


class DarkV2PreparationTests(unittest.TestCase):
    crate = 'crates/alpha_core'
    controls = {
        'version': 2, 'mode': 'shadow', 'max_owner_packages': 3,
        'allow_d2_public_additive': True,
        'excluded_capabilities': ['required_host_docker_wasm_fixtures'],
    }

    def _inputs(self, contents, manifest=None, **extra):
        return {
            'directories': {'alpha_core': self.crate},
            'manifests': {'alpha_core': manifest or {'package': {'edition': '2024'}}},
            'sources': {self.crate + '/' + path: text.encode() for path, text in contents.items()},
            **extra,
        }

    def _prepare(self, before, after, paths, *, caps=None, plan=None, additional=None):
        cfg = {
            'dark_slice_contract': self.controls,
            'rules': [{'match': ['doc/example.md'], 'groups': ['doc_checker_contracts']}],
            'resources': {'baseline': [], 'rust_baseline': ['rust'], 'doc_checker_contracts': ['docs']},
        }
        tested_plan = {
            'scope': 'targeted', 'execution_profile': 'pr-fast',
            'groups': ['baseline', 'oasis7_required', 'rust_baseline'],
            **(plan or {}),
        }
        refs = {'old': before, 'new': after}
        pairs = [('old', 'new')]
        diffs = {('old', 'new'): list(paths)}
        if additional:
            paths2, old2, new2 = additional
            refs.update(target=old2, merge=new2)
            pairs.append(('target', 'merge'))
            diffs[('target', 'merge')] = paths2
        with patch.object(selector, 'resolve_commit', side_effect=lambda ref: ref), \
             patch.object(selector, 'changed_paths', side_effect=lambda a, b: diffs[(a, b)]), \
             patch.object(selector, '_effective_caps', return_value={'alpha_core': caps or {}}):
            result = selector.prepare_dark_v2(cfg, tested_plan, paths, pairs, refs,
                                              selector._load_sibling_ci_engine())
            if not additional:
                shadow = dict(tested_plan)
                selector.apply_dark_slice_contract(cfg, shadow, 'old', 'new', 'new', paths,
                                                   pairs, refs, pr_slice_type='Dark')
                self.assertEqual(shadow['groups'], tested_plan['groups'])
                self.assertNotIn('_dark_slice_targets', shadow)
                self.assertEqual(shadow['dark_slice_plan']['tier'], 'D1' if result else 'fallback')
        return cfg, tested_plan, result

    def test_private_sequential_edit_reads_both_complete_trees(self):
        before = self._inputs({'src/lib.rs': 'mod dark;', 'src/dark.rs': 'struct Cell;'})
        after = self._inputs({'src/lib.rs': 'mod dark;', 'src/dark.rs':
                              'struct Cell; impl Cell { fn probe() {} }'})
        path = self.crate + '/src/dark.rs'
        cfg, plan, result = self._prepare(before, after, [path])
        self.assertEqual(result['lib_test_filters'], {'alpha_core': ['dark::']})
        # Positive field and group projection in one step, not an ever-growing
        # blacklist. Observable ordinary payload remains intact until cutover.
        plan.update(ordinary_new_job_switch=True, ordinary_partitions=['stale'],
                    architecture={'source': 's', 'tested': 't', 'base': 'b',
                                  'future_consumer': 'must not leak'})
        projected = selector.project_dark_v2(cfg, plan, result)
        self.assertEqual(projected['groups'], ['baseline', 'rust_baseline'])
        self.assertEqual(set(projected['architecture']), {'source', 'tested', 'base'})
        self.assertNotIn('ordinary_new_job_switch', projected)
        self.assertNotIn('ordinary_partitions', projected)
        self.assertIsNone(selector.project_dark_v2(cfg, dict(plan, groups=['future']), result))
        self.assertTrue(plan['ordinary_new_job_switch'])

    def test_actual_target_names_directory_root_and_default_feature_fallback(self):
        files = {
            'src/lib.rs': 'fn ordinary() {}',
            'tests/common/mod.rs': 'fn shared() {}',
            'tests/ordinary.rs': 'mod common;',
            'tests/group/main.rs': '#[path = "support.rs"] mod probe;',
            'tests/group/support.rs': 'fn probe() {}',
            'tests/explicit.rs': '#[path = "common/mod.rs"] mod shared;',
        }
        modified = dict(files, **{'tests/common/mod.rs': 'fn shared() { let _ = 1; }'})
        d = {'name': 'declared-name', 'path': 'tests/explicit.rs'}
        manifest = {'package': {'edition': '2024'}, 'test': [d]}
        path = self.crate + '/tests/common/mod.rs'
        _, _, result = self._prepare(self._inputs(files, manifest), self._inputs(modified, manifest), [path])
        self.assertEqual(result['integration_test_targets'], {'alpha_core': ['declared-name', 'ordinary']})
        # A custom root outside the conventional test dir could load the
        # same helper. In this version it requires the unchanged ordinary path.
        outside = {'name': 'feature-probe', 'path': 'qa/extra.rs', 'required-features': ['probe']}
        manifest = dict(manifest, test=[d, outside])
        extra = {'qa/extra.rs': '#[path = "../tests/common/mod.rs"] mod shared;'}
        _, _, result = self._prepare(self._inputs(dict(files, **extra), manifest),
                                     self._inputs(dict(modified, **extra), manifest), [path])
        self.assertIsNone(result)
        gated = dict(manifest, test=[dict(d, **{'required-features': ['probe']})])
        _, _, result = self._prepare(self._inputs(files, gated), self._inputs(modified, gated), [path])
        self.assertIsNone(result)
        disabled = {'package': {'edition': '2024', 'autotests': False}, 'test': [d]}
        _, _, result = self._prepare(self._inputs(files, disabled), self._inputs(modified, disabled), [path])
        self.assertEqual(result['integration_test_targets'], {'alpha_core': ['declared-name']})

    def test_independent_target_or_live_tested_merge_cannot_be_projected(self):
        path = self.crate + '/src/dark.rs'
        before = {'src/lib.rs': 'mod dark;', 'src/dark.rs': 'struct Cell;'}
        after = dict(before, **{'src/dark.rs': 'struct Changed;'})
        live = dict(after, **{'src/lib.rs': 'mod dark; fn active() { dark::run(); }',
                              'src/dark.rs': 'pub fn run() {}'})
        _, _, result = self._prepare(self._inputs(before), self._inputs(after), [path],
                                     additional=([path], self._inputs(live), self._inputs(live)))
        self.assertIsNone(result)
        extra = {'src/bin/live.rs': '#[path = "../dark.rs"] mod shared; fn main() {}'}
        _, _, result = self._prepare(self._inputs(dict(before, **extra)),
                                     self._inputs(dict(after, **extra)), [path])
        self.assertIsNone(result)

    def test_docs_stay_selected_and_wasm_is_an_explicit_obligation(self):
        before = self._inputs({'src/lib.rs': 'mod dark;', 'src/dark.rs': 'struct Cell;'})
        after = self._inputs({'src/lib.rs': 'mod dark;', 'src/dark.rs': 'struct Changed;'})
        cfg, plan, result = self._prepare(
            before, after, [self.crate + '/src/dark.rs', 'doc/example.md'],
            caps={'required_wasm_build': True},
            plan={'groups': ['baseline', 'doc_checker_contracts', 'oasis7_required', 'rust_baseline'],
                  'oasis7_required_wasm_packages': ['alpha_core']})
        self.assertEqual(result['wasm_check_packages'], ['alpha_core'])
        self.assertEqual(selector.project_dark_v2(cfg, plan, result)['groups'],
                         ['baseline', 'doc_checker_contracts', 'rust_baseline'])
        _, _, unknown = self._prepare(before, after, [self.crate + '/src/dark.rs', 'doc/unknown.md'])
        self.assertIsNone(unknown)


    def test_actual_git_cross_package_ancestor_mount_is_not_isolated(self):
        path = self.crate + '/src/dark/child.rs'
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            files = {
                'Cargo.toml': '[workspace]\nmembers=["crates/*"]\n',
                self.crate + '/Cargo.toml': '[package]\nname="alpha_core"\nversion="0.1.0"\nedition="2024"\n',
                self.crate + '/src/lib.rs': 'mod dark;',
                self.crate + '/src/dark/mod.rs': 'pub mod child;',
                path: 'pub fn value() -> u32 { 1 }',
                'crates/beta/Cargo.toml': '[package]\nname="beta"\nversion="0.1.0"\nedition="2024"\n',
                'crates/beta/src/lib.rs': '#[path = "../../alpha_core/src/dark/mod.rs"]\n'
                                        'mod live; pub fn value() -> u32 { live::child::value() }',
            }

            def git(*args):
                return subprocess.check_output(['git', '-C', str(root), *args], text=True).strip()

            def snapshot(message):
                git('add', '-A')
                git('-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid', 'commit', '-qm', message)
                return git('rev-parse', 'HEAD')

            git('init', '-q')
            for rel, contents in files.items():
                file = root / rel
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(contents)
            old = snapshot('base')
            (root / path).write_text('pub fn value() -> u32 { 2 }')
            new = snapshot('change')
            previous = Path.cwd()
            try:
                os.chdir(root)
                refs = {}
                for ref in (old, new):
                    graph = selector.cargo_graph(ref)
                    directories = {pkg: data[0] for pkg, data in graph[0].items()}
                    manifests = {pkg: data[1] for pkg, data in graph[0].items()}
                    refs[ref] = {
                        'directories': directories, 'manifests': manifests,
                        'sources': graph[2]['__rust_sources__'],
                        'library_readers': graph[2]['__library_readers__'],
                        'data_readers': graph[2]['__rust_data_readers__'],
                    }
                    self.assertIn('beta', refs[ref]['library_readers'][self.crate + '/src/dark'])
                    self.assertNotIn('crates/beta/src/lib.rs', refs[ref]['data_readers'].get(path, ()))
                with patch.object(selector, '_effective_caps', return_value={'alpha_core': {}}):
                    self.assertIsNone(selector.prepare_dark_v2(
                        {'dark_slice_contract': self.controls},
                        {'groups': ['baseline', 'rust_baseline', 'oasis7_required']},
                        [path], [(old, new)], refs, selector._load_sibling_ci_engine()))
            finally:
                os.chdir(previous)


if __name__ == '__main__':
    unittest.main()
