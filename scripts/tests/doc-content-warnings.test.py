#!/usr/bin/env python3
"""Regression tests separating advisory findings from operational/integrity errors."""
import contextlib
import importlib.util
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parents[1]
# Direct/local runs must resolve the same sibling Python modules as CI authority.
sys.path.insert(0, str(ROOT / 'scripts'))

def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('.', '_').replace('-', '_'), HERE / name)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module

fixture = load('tests/product-doc-content-check.test.py')
overlay = load('product-doc-governance-check.py')
from doc_content_warnings import report_classified_findings, report_findings

class WarningTests(unittest.TestCase):
    def setUp(self):
        self.root, self.base, self.head = fixture.make_repo()
    def tearDown(self):
        shutil.rmtree(self.root)
    def invoke(self, name, *args):
        return subprocess.run([sys.executable,str(HERE/name),'--repo-root',str(self.root),*args],capture_output=True,text=True)
    def test_product_writing_findings_warn_in_both_full_modes(self):
        p = self.invoke('product-doc-content-check.py','--full-corpus','--warn-only')
        self.assertEqual(p.returncode,0,p.stdout+p.stderr)
        self.assertIn('::warning::product-doc-content:',p.stdout)
        default = self.invoke('product-doc-content-check.py','--full-corpus')
        self.assertEqual(default.returncode,0,default.stdout+default.stderr)
        self.assertIn('::warning::',default.stdout)
    def test_core_structure_is_advisory_in_full_and_changed_scope(self):
        p = self.invoke('doc-core-content-check.py','--full-corpus','--warn-only')
        self.assertEqual(p.returncode,0,p.stdout+p.stderr)
        self.assertIn('missing-status-field',p.stdout)
        self.assertIn('including legacy REQ blocks',p.stdout)
        default = self.invoke('doc-core-content-check.py', '--full-corpus')
        self.assertEqual(default.returncode, 0, default.stdout + default.stderr)
        self.assertIn('::warning::', default.stdout)
        self.assertIn('missing-status-field', default.stdout)
        # A missing writing template is advice in both inventory and changed scope.
        path = self.root / fixture.TOPIC
        path.write_text(path.read_text() + '\nNew product obligation.\n')
        strict = self.scoped('doc-core-content-check.py')
        self.assertEqual(strict.returncode, 0, strict.stdout + strict.stderr)
        self.assertIn('missing-status-field', strict.stdout)
        advisory = self.invoke('doc-core-content-check.py', '--base', self.base,
                               '--head', self.head, '--worktree', '--warn-only')
        self.assertEqual(advisory.returncode, 0, advisory.stdout + advisory.stderr)
    def test_system_findings_warn(self):
        file = self.root/'doc/system/broken.design.md'
        file.parent.mkdir()
        file.write_text('# Missing required trace tables\n')
        # trace-mapping-format and trace-validation-format are blocking unless --full-corpus --warn-only is passed
        p = self.invoke('system-design-traceability-check.py','--base',self.base,'--head',self.head,'--worktree','--warn-only')
        self.assertEqual(p.returncode,1,p.stdout+p.stderr)
        self.assertIn('trace-mapping-format',p.stdout)
        default = self.invoke('system-design-traceability-check.py', '--full-corpus')
        self.assertEqual(default.returncode, 1, default.stdout + default.stderr)
        warn_inv = self.invoke('system-design-traceability-check.py', '--full-corpus', '--warn-only')
        self.assertEqual(warn_inv.returncode, 0, warn_inv.stdout + warn_inv.stderr)
        self.assertIn('::warning::system-design-traceability:', warn_inv.stdout)
        self.assertEqual(self.scoped('system-design-traceability-check.py').returncode, 1)
        # Remaining column-count/N/A template codes in ADVISORY_CODES continue to warn without blocking
        (self.root / 'doc/engineering').mkdir(parents=True, exist_ok=True)
        (self.root / 'doc/engineering/rule.prd.md').write_text('# Rule\n<a id="req-rule"></a>\n### REQ-RULE-001\n', encoding='utf-8')
        file.write_text(
            '# Design with advisory N/A format\n\n'
            '### 2.1 需求承接与分配表\n\n'
            '| 上游条款（path#fragment） | 本设计条款（#anchor） | 具体 obligation | 验证方法与证据 | 未覆盖范围 |\n'
            '| --- | --- | --- | --- | --- |\n'
            '| [REQ-RULE-001](../engineering/rule.prd.md#req-rule) | [条款](#des-one) | 约束说明 | N/A: reason=manual check only | 产品适用性：N/A；reason=工程测试；scope=scripts |\n\n'
            '<a id="des-one"></a>\n### 4.1 设计条款\n正文\n',
            encoding='utf-8',
        )
        adv_scoped = self.scoped('system-design-traceability-check.py')
        self.assertEqual(adv_scoped.returncode, 0, adv_scoped.stdout + adv_scoped.stderr)
        self.assertIn('::warning::system-design-traceability: trace-na-format:', adv_scoped.stdout)
    def test_invalid_range_is_error(self):
        for name in ('product-doc-content-check.py','system-design-traceability-check.py','doc-core-content-check.py'):
            self.assertNotEqual(self.invoke(name,'--base','not-a-sha','--head',self.head,'--warn-only').returncode,0)
            for flags in (('--base', self.base), ('--head', self.head), ('--worktree',)):
                with self.subTest(checker=name, flags=flags):
                    self.assertNotEqual(self.invoke(name, '--full-corpus', '--warn-only', *flags).returncode, 0)
    def test_unreadable_utf8_is_error(self):
        (self.root/fixture.TOPIC).write_bytes(b'\xff')
        professional = self.root / 'doc/system/unreadable.design.md'
        professional.parent.mkdir()
        professional.write_bytes(b'\xff')
        for name in ('product-doc-content-check.py', 'doc-core-content-check.py', 'system-design-traceability-check.py'):
            for flags in ((), ('--warn-only',)):
                with self.subTest(checker=name, flags=flags):
                    self.assertNotEqual(self.invoke(name, '--full-corpus', *flags).returncode, 0)
    def test_symlink_corpus_still_fails(self):
        link = self.root/'doc/product/world-rules-core-gameplay/link.prd.md'
        link.symlink_to(self.root/fixture.TOPIC)
        for name in ('product-doc-content-check.py','doc-core-content-check.py'):
            p = self.invoke(name,'--full-corpus','--warn-only')
            self.assertNotEqual(p.returncode,0)
            self.assertIn('symlink-not-allowed',p.stdout)
    def test_annotation_escape_and_security(self):
        output=io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(report_findings(['file\n::error::injected%'],True),0)
            self.assertEqual(report_findings(['link escapes repository'],True),1)
            self.assertEqual(report_findings(['reference escapes the repository'],True),1)
        self.assertIn('%0A::error::injected%25',output.getvalue())
    def test_explicit_advisory_allowlist_defaults_unknown_findings_to_error(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(report_classified_findings(['checker: missing-heading: doc/a.md'], frozenset({'missing-heading'})), 0)
            self.assertEqual(report_classified_findings(['checker: future-code: doc/a.md'], frozenset({'missing-heading'})), 1)
            self.assertEqual(report_classified_findings(['unclassified error'], frozenset({'missing-heading'})), 1)
            self.assertEqual(report_classified_findings(['checker: missing-heading: reference escapes the repository'], frozenset({'missing-heading'})), 1)
    def test_overlay_content_and_integrity_partition(self):
        for code, expected in [('section-contract',0),('traceability-contract',0),('metadata-content',0),('traceability-authority-format',0),('entry-contract',1),('metadata-contract',1),('topic-index-contract',1),('traceability-authority',1),('invalid-fragment',1),('traceability-prd-resolution',1),('future-integrity-code',1)]:
            with patch.object(overlay,'check',return_value=[f'product-doc-governance: {code}: fixture']),patch.object(sys,'argv',['checker','--warn-only']),contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(overlay.main(),expected,code)
    def test_overlay_exception_not_suppressed(self):
        with patch.object(overlay,'check',side_effect=OSError('read failed')),patch.object(sys,'argv',['checker','--warn-only']):
            with self.assertRaises(OSError): overlay.main()
    def scoped(self, name):
        return self.invoke(name, '--base', self.base, '--head', self.head, '--worktree')
    def test_new_and_materially_changed_writing_findings_are_advisory(self):
        path = self.root / fixture.TOPIC
        path.write_text(path.read_text() + "\nNew product obligation.\n")
        self.assertEqual(self.scoped('doc-core-content-check.py').returncode, 0)
        path = self.root / 'doc/product/world-rules-core-gameplay/new.prd.md'
        path.write_text('# Missing required structure\n')
        self.assertEqual(self.scoped('product-doc-content-check.py').returncode, 0)
    def test_warn_only_cannot_hide_new_positive_claim_or_declared_broken_link(self):
        path = self.root / fixture.TOPIC
        path.write_text(path.read_text() + '\n### REQ-CLAIM-001\n- 实现状态：已验证\n')
        p = self.invoke('doc-core-content-check.py', '--base', self.base, '--head', self.head, '--worktree', '--warn-only')
        self.assertNotEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertIn('missing-status-evidence', p.stdout)
        path.write_text(fixture.TOPIC_TEXT.replace('../../game/prd.md#authority', '../../game/prd.md#missing', 1))
        p = self.invoke('product-doc-content-check.py', '--base', self.base, '--head', self.head, '--worktree', '--warn-only')
        self.assertNotEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertIn('invalid-fragment', p.stdout)
        professional = self.root / 'doc/system/compact.design.md'
        professional.parent.mkdir()
        professional.write_text('# Compact design\n[upstream](../product/missing.prd.md)\n')
        p = self.invoke('system-design-traceability-check.py', '--base', self.base, '--head', self.head, '--worktree', '--warn-only')
        self.assertNotEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertIn('trace-declared-link-invalid', p.stdout)
    def test_untouched_legacy_is_not_scoped_blocker(self):
        for name in ('product-doc-content-check.py', 'doc-core-content-check.py'):
            self.assertEqual(self.scoped(name).returncode, 0)
    def test_confirmed_formatting_only_skipped(self):
        path = self.root / fixture.TOPIC
        path.write_text('\n' + '\n'.join(line+'  ' for line in path.read_text().splitlines()) + '\n<!-- review note -->\n')
        for name in ('product-doc-content-check.py', 'doc-core-content-check.py'):
            p = self.scoped(name)
            self.assertEqual(p.returncode, 0, p.stdout+p.stderr)
    def test_tailoring_template_is_advisory(self):
        path = self.root/'doc/system/tailored.design.md'
        path.parent.mkdir()
        text = '# 小型接口设计\n- 结构裁剪：理由：只改展示；范围：只读接口；风险：不改变持久化；映射：[问题目标](#接口说明)、[上游约束](#接口说明)、[边界结构](#接口说明)、[验证](#接口说明)、[决策风险](#接口说明)\n## 接口说明\n输入输出及验证仍由既有合同覆盖。\n'
        path.write_text(text)
        p = self.scoped('doc-core-content-check.py')
        self.assertEqual(p.returncode,0,p.stdout+p.stderr)
        self.assertIn('::notice::',p.stdout)
        path.write_text(text.replace('映射：[问题目标](#接口说明)、[上游约束](#接口说明)、[边界结构](#接口说明)、[验证](#接口说明)、[决策风险](#接口说明)', '映射：[验证](#接口说明)'))
        bad_map = self.scoped('doc-core-content-check.py')
        self.assertEqual(bad_map.returncode,1,bad_map.stdout+bad_map.stderr)
        self.assertIn('invalid-structure-tailoring',bad_map.stdout)
        path.write_text(text.replace('风险：不改变持久化；',''))
        bad_risk = self.scoped('doc-core-content-check.py')
        self.assertEqual(bad_risk.returncode,1,bad_risk.stdout+bad_risk.stderr)
        self.assertIn('invalid-structure-tailoring',bad_risk.stdout)
        warn_only_full = self.invoke('doc-core-content-check.py', '--full-corpus', '--warn-only')
        self.assertEqual(warn_only_full.returncode,0,warn_only_full.stdout+warn_only_full.stderr)
    def test_retired_topic_skips_active_status_rules(self):
        path = self.root/fixture.TOPIC
        path.write_text(path.read_text().replace('- 生命周期：`active`', '- 生命周期：`retired`'))
        p = self.scoped('doc-core-content-check.py')
        self.assertEqual(p.returncode,0,p.stdout+p.stderr)
        self.assertIn('skipped active core/status rules',p.stdout)
    def test_root_prd_status_is_scoped(self):
        path = self.root/'doc/product/world-rules-core-gameplay/prd.md'
        path.write_text(path.read_text() + '\n### 功能：新增能力\n缺少状态摘要。\n')
        p = self.scoped('doc-core-content-check.py')
        self.assertEqual(p.returncode, 0)
        self.assertIn('missing-status-field', p.stdout)
    def test_overlay_enforces_changed_source_and_reverse_target(self):
        path = self.root/fixture.TOPIC
        path.write_text(path.read_text()+'\nNew scope.\n')
        argv = ['checker', '--repo-root', str(self.root), '--enforce-changed', '--base', self.base, '--head', self.head, '--worktree']
        for source, target, result in [(fixture.TOPIC,fixture.TOPIC,1),('doc/product/world-rules-core-gameplay/legacy.prd.md',fixture.TOPIC,1),('doc/product/world-rules-core-gameplay/legacy.prd.md','doc/old.md',0)]:
            error = f'product-doc-governance: invalid-fragment: {source}: linked {target}'
            with patch.object(overlay,'check',return_value=[error]), patch.object(sys,'argv',argv), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(overlay.main(), result)

    def test_overlay_empty_new_file_warns_but_unknown_code_fails_closed(self):
        path = 'doc/product/world-rules-core-gameplay/empty.prd.md'
        (self.root/path).write_text('<!-- only comment -->\n')
        argv = ['checker','--repo-root',str(self.root),'--enforce-changed','--base',self.base,'--head',self.head,'--worktree']
        for detail in (f'{path}: missing section', 'unclassifiable source'):
            with patch.object(overlay,'check',return_value=[f'product-doc-governance: section-contract: {detail}']),patch.object(sys,'argv',argv),contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(overlay.main(),0)
            with patch.object(overlay,'check',return_value=[f'product-doc-governance: future-integrity-code: {detail}']),patch.object(sys,'argv',argv),contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(overlay.main(),1)

    def test_ci_callers_forward_flags(self):
        text=(HERE/'doc-governance-check.sh').read_text()
        self.assertIn('scripts/product-doc-governance-check.py --enforce-changed',text)
        self.assertIn('scripts/system-design-traceability-check.py',text)
        # The shared historical loop covers each checker once without range
        # arguments, only after both scoped strict gates have recorded failures.
        scoped_product = text.index('scripts/product-doc-content-check.py --repo-root "$repo_root" --base "$base_oid" --head "$head_oid" --worktree')
        scoped_system = text.index('scripts/system-design-traceability-check.py --repo-root "$repo_root" --base "$base_oid" --head "$head_oid" --worktree')
        full_loop = text.index('for checker in product-doc-content-check doc-core-content-check system-design-traceability-check; do')
        verdict = text.index('if ((failures > 0)); then')
        self.assertLess(scoped_product, full_loop)
        self.assertLess(scoped_system, full_loop)
        self.assertLess(full_loop, verdict)
        historical = text[full_loop:verdict]
        self.assertNotIn('--warn-only', historical)
        self.assertIn('"scripts/${checker}.py" --repo-root "$repo_root" --full-corpus', historical)
        self.assertIn('scripts/check-doc-cargo-test-commands.py', historical)
        self.assertIn('scripts/check-governance-hygiene-three-tier-report.py', historical)
        for flag in ('--base', '--head', '--worktree'):
            self.assertNotIn(flag, historical)
        self.assertIn('${checker} full-corpus check failed', historical)
        self.assertNotIn('failures=0', historical)
        self.assertNotIn('|| true', historical)
        self.assertIn('scripts/product-doc-content-check.py', text)
        self.assertIn('scripts/doc-core-content-check.py', text)
        self.assertNotIn('document-corpus-inventory-check.py', text)
        self.assertNotIn('continue-on-error',text)

    def test_full_corpus_blocks_hard_factual_errors_unless_warn_only(self):
        eng_prd = self.root / 'doc/engineering/strict.prd.md'
        eng_prd.parent.mkdir(parents=True)
        eng_prd.write_text('# Engineering PRD\n\n### REQ-ENG-001\n- 实现状态：已验证\n', encoding='utf-8')
        strict_core = self.invoke('doc-core-content-check.py', '--full-corpus')
        self.assertEqual(strict_core.returncode, 1, strict_core.stdout + strict_core.stderr)
        self.assertIn('missing-status-evidence', strict_core.stdout)
        warn_core = self.invoke('doc-core-content-check.py', '--full-corpus', '--warn-only')
        self.assertEqual(warn_core.returncode, 0, warn_core.stdout + warn_core.stderr)
        eng_prd.unlink()

        broken_design = self.root / 'doc/system/broken-link.design.md'
        broken_design.parent.mkdir(parents=True, exist_ok=True)
        broken_design.write_text('# Compact design\n[upstream](../product/missing.prd.md)\n', encoding='utf-8')
        strict_sys = self.invoke('system-design-traceability-check.py', '--full-corpus')
        self.assertEqual(strict_sys.returncode, 1, strict_sys.stdout + strict_sys.stderr)
        self.assertIn('trace-declared-link-invalid', strict_sys.stdout)
        warn_sys = self.invoke('system-design-traceability-check.py', '--full-corpus', '--warn-only')
        self.assertEqual(warn_sys.returncode, 0, warn_sys.stdout + warn_sys.stderr)

    def test_doc_governance_performance_and_parallelism_guardrails(self):
        import product_doc_markdown as pdm

        # Cache ceiling must stay comfortably above the tracked Markdown corpus (~900+ docs)
        # so full-corpus scans never thrash the CommonMark parse cache.
        for fn in (pdm._parse_markdown, pdm.parse_markdown_links, pdm.markdown_anchor_ids):
            self.assertGreaterEqual(fn.cache_info().maxsize, 2048, fn.__name__)

        # markdown_anchor_ids must reuse the _parse_markdown snapshot with 0 extra MarkdownIt.parse calls.
        sample = '# Guardrail Heading\n\nSee [anchor](#guardrail-heading) and <a id="explicit-id"></a>.\n'
        pdm._parse_markdown.cache_clear()
        pdm.parse_markdown_links.cache_clear()
        pdm.markdown_anchor_ids.cache_clear()
        orig_parse = pdm._MARKDOWN.parse
        parse_calls = 0

        def counting_parse(*args, **kwargs):
            nonlocal parse_calls
            parse_calls += 1
            return orig_parse(*args, **kwargs)

        with patch.object(pdm._MARKDOWN, 'parse', side_effect=counting_parse):
            links = pdm.parse_markdown_links(sample)
            anchors = pdm.markdown_anchor_ids(sample)
        self.assertEqual(parse_calls, 1, 'markdown_anchor_ids must not trigger a second CommonMark parse')
        self.assertEqual([l.target for l in links], ['#guardrail-heading'])
        self.assertIn('guardrail-heading', anchors)
        self.assertIn('explicit-id', anchors)

        # Hot checkers must reuse a module-level MarkdownIt instance rather than instantiating per call.
        for script_name in ('system-design-traceability-check.py', 'doc-core-content-check.py'):
            src = (HERE / script_name).read_text(encoding='utf-8')
            self.assertIn('_MARKDOWN = MarkdownIt(', src, script_name)
            self.assertEqual(src.count("MarkdownIt("), 1, f'{script_name} must instantiate MarkdownIt only once')

        # doc-governance-check.sh must retain two-phase bounded ThreadPoolExecutor + binary passthrough.
        runner = (HERE / 'doc-governance-check.sh').read_text(encoding='utf-8')
        self.assertIn('ThreadPoolExecutor', runner)
        self.assertIn('sys.stdout.buffer.write(out)', runner)
        self.assertIn('sys.stderr.buffer.write(err)', runner)
        self.assertIn('min(os.cpu_count() or 1, 4)', runner)


if __name__=='__main__': unittest.main()
