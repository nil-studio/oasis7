import assert from "node:assert/strict";
import { resolve } from "node:path";
import test from "node:test";
import { auditViewerI18nDirectory, auditViewerI18nSourceText } from "./viewer-i18n-audit.mjs";

const viewerRoot = resolve(new URL("..", import.meta.url).pathname);
const repoRoot = resolve(viewerRoot, "..", "..");
const sourceDir = resolve(viewerRoot, "software_safe_src");

test("viewer software_safe_src passes static i18n script purity, badge, and pluralization audit", async () => {
  const violations = await auditViewerI18nDirectory(sourceDir, repoRoot);
  assert.deepEqual(violations, []);
});

test("catches CJK character leaks in English copy slots across tr, localeText, pickCopy, and text", () => {
  const sample = [
    'const a = tr(locale(), "世界概览", "World 概览");',
    'const b = pickCopy("本地工坊", `Workshop ${id || "默认"}`);',
  ].join("\n");
  const violations = auditViewerI18nSourceText("sample.js", sample);
  assert.equal(violations.length, 2);
  assert.match(violations[0], /\[en-cjk-leak\]/);
  assert.match(violations[1], /\[en-cjk-leak\]/);
});

test("catches banned mixed-English developer jargon in Chinese copy slots and honors i18n-audit-allow", () => {
  const sample = [
    'const leaked = tr(locale(), "等待下一轮 committed 快照同步。", "Waiting for the next committed snapshot.");',
    '// i18n-audit-allow: intentional test fixture',
    'const allowed = tr(locale(), "等待服务器 hello。", "Waiting for server hello.");',
  ].join("\n");
  const violations = auditViewerI18nSourceText("sample.js", sample);
  assert.equal(violations.length, 1);
  assert.match(violations[0], /\[zh-banned-jargon:committed-jargon\]/);
});

test("catches non-diagnostic hardcoded English JSX badges and unlocalized key=value chips", () => {
  const sample = [
    'export function Sample(props) {',
    '  return (',
    '    <div>',
    '      <Badge>ready</Badge>',
    '      <Badge>{`claimer=${props.id}`}</Badge>',
    '      <CalloutCard title={tr(props.locale, "标题", "Title")} badge="observe" />',
    '      <Badge class="badge badge--diagnostic">{`ws=${props.ws}`}</Badge>',
    '      <Badge>{tr(props.locale, "就绪", "ready")}</Badge>',
    '    </div>',
    '  );',
    '}',
  ].join("\n");
  const violations = auditViewerI18nSourceText("sample.jsx", sample);
  assert.equal(violations.length, 3);
  assert.ok(violations.every((item) => item.includes("[unlocalized-badge]")));
});

test("catches English (s) pseudo-plurals inside bilingual literal slots", () => {
  const sample = 'const msg = pickCopy("还有 " + n + " 个操作待确认。", n + " action(s) still awaiting confirmation.");';
  const violations = auditViewerI18nSourceText("sample.js", sample);
  assert.equal(violations.length, 1);
  assert.match(violations[0], /\[pseudo-plural-s\]/);
});

test("audits member-access translation helpers (props.tr, props.localeText) and template interpolations", () => {
  const sample = [
    'const ok = response.text();',
    'const cleanNested = tr(locale(), `外层：${props.tr(locale(), "内层", "Inner")}`, `Outer: ${props.tr(locale(), "内层", "Inner")}`);',
    'const viaProps = props.tr(locale(), "标题", "Title 标题");',
    'const viaLocaleText = props.localeText(locale(), "等待服务器 hello", "Waiting for server hello");',
    'const inTemplate = `status: ${tr(locale(), "状态", "Status 状态")} (${props.tr(locale(), "计数", "1 item(s)")})`;',
  ].join("\n");
  const violations = auditViewerI18nSourceText("sample.jsx", sample);
  assert.equal(violations.length, 4);
  assert.match(violations[0], /^sample\.jsx:3 \[en-cjk-leak\]/);
  assert.match(violations[1], /^sample\.jsx:4 \[zh-banned-jargon:server-hello-jargon\]/);
  assert.match(violations[2], /^sample\.jsx:5 \[en-cjk-leak\]/);
  assert.match(violations[3], /^sample\.jsx:5 \[pseudo-plural-s\]/);
});
