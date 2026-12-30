import assert from "node:assert/strict";
import { resolve } from "node:path";
import test from "node:test";
import {
  auditSharedGameplayI18nCatalogText,
  auditViewerCssText,
  auditViewerI18nDirectory,
  auditViewerI18nSourceText,
} from "./viewer-i18n-audit.mjs";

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
    'const leakedProof = tr(locale(), "只从 canonical player_gameplay 派生证据。", "Derives evidence from canonical player_gameplay.");',
    'const leakedLeverage = tr(locale(), "反刷 leverage", "Anti-Grind Leverage");',
    '// i18n-audit-allow: intentional test fixture',
    'const allowed = tr(locale(), "等待服务器 hello。", "Waiting for server hello.");',
  ].join("\n");
  const violations = auditViewerI18nSourceText("sample.js", sample);
  assert.equal(violations.length, 3);
  assert.match(violations[0], /\[zh-banned-jargon:committed-jargon\]/);
  assert.match(violations[1], /\[zh-banned-jargon:canonical-player-gameplay-jargon\]/);
  assert.match(violations[2], /\[zh-banned-jargon:mixed-leverage-jargon\]/);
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

test("audits t(zh, en) and props.t(zh, en), bare .toLocaleString(), and CSS content natural-language literals", () => {
  const jsSample = [
    'const ok = otherMap.t("标题", "Title 标题");',
    'const okDate = new Date(ts).toLocaleString(dateLocale);',
    '// new Date(ts).toLocaleString()',
    'const badT = t("标题", "Title 标题");',
    'const badPropsT = props.t("等待服务器 hello", "Waiting for 1 item(s)");',
    'const badDate = `time: ${new Date(ts).toLocaleString()}`;',
  ].join("\n");
  const jsViolations = auditViewerI18nSourceText("recovery.jsx", jsSample);
  assert.equal(jsViolations.length, 4);
  assert.match(jsViolations[0], /^recovery\.jsx:6 \[unlocalized-tolocalestring\]/);
  assert.match(jsViolations[1], /^recovery\.jsx:4 \[en-cjk-leak\]/);
  assert.match(jsViolations[2], /^recovery\.jsx:5 \[pseudo-plural-s\]/);
  assert.match(jsViolations[3], /^recovery\.jsx:5 \[zh-banned-jargon:server-hello-jargon\]/);

  const cssSample = [
    '.icon::before { content: "▸ "; }',
    '.attr::before { content: attr(data-availability-prefix); }',
    '/* .commented::before { content: "published · "; } */',
    '.leaked-en::before { content: "published · "; }',
    '.leaked-zh::before { content: "★ 代号"; }',
  ].join("\n");
  const cssViolations = auditViewerCssText("viewer_base.css", cssSample);
  assert.equal(cssViolations.length, 2);
  assert.match(cssViolations[0], /^viewer_base\.css:4 \[css-hardcoded-text\]/);
  assert.match(cssViolations[1], /^viewer_base\.css:5 \[css-hardcoded-text\]/);
});

test("validates shared_gameplay_i18n_catalog.js strict JSON format, alias references, and bilingual purity", () => {
  const trailingComma = 'export const SHARED_GAMEPLAY_I18N_CATALOG = { "schemaVersion": 1, };';
  assert.match(auditSharedGameplayI18nCatalogText("catalog.js", trailingComma)[0], /\[shared-catalog-json\]/);

  const brokenPayload = {
    schemaVersion: 1,
    goalsById: {
      "goal.one": {
        title: ["目标一", "Goal 1 汉字"],
        objective: ["推进一步。", "Advance 1 step."],
      },
    },
    goalKindAliases: {
      missingkind: "goal.nonexistent",
    },
    bridgeSubGoalIds: ["goal.one"],
    bridgeGoalsByKind: {
      missingkind: {
        title: ["目标一", "Goal 1"],
        objective: ["推进一步。", "Advance 1 step."],
      },
    },
    bridgeDefaultGoal: {
      title: ["默认目标", "Default goal"],
      objective: ["默认说明。", "Default objective."],
    },
    blockerLabels: { material_shortage: ["物料不足", "Missing Material"] },
    causalityLabels: { world_constraint: ["世界约束", "World Constraint"] },
    actionLabelsById: { advance_step: ["推进 1 步", "Advance 1 step(s)"] },
    bridgeActionOverridesByToken: { advancestep: ["推进世界一步", "Advance 1 step"] },
  };
  const violations = auditSharedGameplayI18nCatalogText(
    "catalog.js",
    `export const SHARED_GAMEPLAY_I18N_CATALOG = ${JSON.stringify(brokenPayload, null, 2)};`,
  );
  assert.equal(violations.length, 3);
  assert.ok(violations.some((item) => item.includes("[en-cjk-leak]")));
  assert.ok(violations.some((item) => item.includes("[shared-catalog-ref]")));
  assert.ok(violations.some((item) => item.includes("[pseudo-plural-s]")));
});
