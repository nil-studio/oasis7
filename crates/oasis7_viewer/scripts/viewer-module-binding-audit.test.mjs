import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import {
  auditViewerModuleGraphAndBindings,
  auditViewerSoftLineRatchet,
} from "./viewer-module-binding-audit.mjs";

const viewerRoot = resolve(new URL("..", import.meta.url).pathname);
const repoRoot = resolve(viewerRoot, "..", "..");
const sourceDir = resolve(viewerRoot, "software_safe_src");

test("viewer software_safe_src passes full ES module graph and all-identifier binding dry-run audit", async () => {
  const violations = await auditViewerModuleGraphAndBindings(sourceDir, repoRoot);
  assert.deepEqual(violations, []);
});

test("catches unresolved relative imports, missing named/default exports, and unbound split-module symbols", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-binding-audit-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(
    join(src, "helpers.js"),
    [
      "export const TILE_SCALE = 2;",
      "export function formatLabel(raw) {",
      "  return String(raw || '').trim();",
      "}",
      "",
    ].join("\n"),
    "utf8",
  );

  // Split child module missing imports for `createSignal`, `forgottenHelper`, `<MissingBadge />`,
  // plus importing nonexistent named/default symbols and an unresolved relative path.
  await writeFile(
    join(src, "split_child.jsx"),
    [
      'import DefaultThing, { TILE_SCALE, nonExistentExport } from "./helpers.js";',
      'import { ghost } from "./does_not_exist.js";',
      "export { undeclaredLocalExport };",
      "",
      "export function SplitChild(props) {",
      "  const [count, setCount] = createSignal(0);",
      "  const scaled = count() * TILE_SCALE + forgottenHelper(props.seed) + Number(Boolean(DefaultThing || nonExistentExport || ghost));",
      "  return <div data-count={scaled}><MissingBadge label={props.label} /></div>;",
      "}",
      "",
    ].join("\n"),
    "utf8",
  );

  const violations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  const joined = violations.join("\n");
  assert.match(joined, /\[missing-default-export\].*DefaultThing/);
  assert.match(joined, /\[missing-named-export\].*nonExistentExport/);
  assert.match(joined, /\[unresolved-module\].*does_not_exist\.js/);
  assert.match(joined, /\[missing-local-export-binding\].*undeclaredLocalExport/);
  assert.match(joined, /\[unbound-jsx-component\].*<MissingBadge>/);
  assert.match(joined, /\[unbound-module-symbol\].*"createSignal"/);
  assert.match(joined, /\[unbound-module-symbol\].*"forgottenHelper"/);
});

test("enforces 950-line soft ratchet on new crossings and legacy >950-line files while allowing shrinks and pure renames", async (t) => {
  const tempRepo = await mkdtemp(join(tmpdir(), "oasis7-viewer-ratchet-"));
  t.after(async () => {
    await rm(tempRepo, { recursive: true, force: true });
  });
  const src = join(tempRepo, "crates", "oasis7_viewer", "software_safe_src");
  await mkdir(src, { recursive: true });

  const smallFile = join(src, "small.js");
  const legacyFile = join(src, "legacy_large.js");
  const linesOf = (n) => Array.from({ length: n }, (_, idx) => `export const v${idx} = ${idx};`).join("\n") + "\n";

  await writeFile(smallFile, linesOf(20), "utf8");
  await writeFile(legacyFile, linesOf(1020), "utf8");

  execFileSync("git", ["-C", tempRepo, "init", "-q", "-b", "main"]);
  execFileSync("git", ["-C", tempRepo, "config", "user.email", "test@oasis7.local"]);
  execFileSync("git", ["-C", tempRepo, "config", "user.name", "Test"]);
  execFileSync("git", ["-C", tempRepo, "add", "."]);
  execFileSync("git", ["-C", tempRepo, "commit", "-q", "-m", "base"]);
  const baseSha = execFileSync("git", ["-C", tempRepo, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();

  // 1. Growing small.js to 950 and shrinking legacy_large.js to 1010 passes.
  await writeFile(smallFile, linesOf(950), "utf8");
  await writeFile(legacyFile, linesOf(1010), "utf8");
  let violations = await auditViewerSoftLineRatchet({
    repoRoot: tempRepo,
    auditedFiles: [smallFile, legacyFile],
    baseRef: baseSha,
    headRef: "HEAD",
  });
  assert.deepEqual(violations, []);

  // 2. Crossing 950 on small.js (20 -> 951) and growing legacy_large.js (1020 -> 1021) both fail.
  await writeFile(smallFile, linesOf(951), "utf8");
  await writeFile(legacyFile, linesOf(1021), "utf8");
  violations = await auditViewerSoftLineRatchet({
    repoRoot: tempRepo,
    auditedFiles: [smallFile, legacyFile],
    baseRef: baseSha,
    headRef: "HEAD",
  });
  assert.equal(violations.length, 2);
  assert.match(violations.join("\n"), /small\.js \[soft-limit-crossed\].*20 -> 951/);
  assert.match(violations.join("\n"), /legacy_large\.js \[soft-ratchet-growth\].*1020 -> 1021/);
});

test("accepts barrel export * / export * as ns and comma-separated export const declarators while still auditing initializers", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-barrel-audit-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(
    join(src, "leaf.js"),
    "export const first = 1, second = first + 1;\n",
    "utf8",
  );
  await writeFile(
    join(src, "barrel.js"),
    [
      'export * from "./leaf.js";',
      'export * as leafNs from "./leaf.js";',
      'export * from "solid-js";',
      "",
    ].join("\n"),
    "utf8",
  );
  await writeFile(
    join(src, "consumer.js"),
    [
      'import { createSignal, first, second, leafNs } from "./barrel.js";',
      "export const sum = first + second + leafNs.second + Number(Boolean(createSignal));",
      "",
    ].join("\n"),
    "utf8",
  );

  let violations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.deepEqual(violations, []);

  // Unbound identifier inside second declarator initializer must still be caught!
  await writeFile(
    join(src, "leaf.js"),
    "export const first = 1, second = undeclaredInSecondInitializer(first);\n",
    "utf8",
  );
  violations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.equal(violations.length, 1);
  assert.match(violations[0], /\[unbound-module-symbol\].*"undeclaredInSecondInitializer"/);
});

test("handles JSX text apostrophes and circular export * re-exports without false positives", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-jsx-cycle-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(
    join(src, "a.jsx"),
    [
      'export * from "./b.js";',
      "export function App() { return <div>Don't swallow subsequent exports</div>; }",
      "export const afterApostrophe = 42;",
      "",
    ].join("\n"),
    "utf8",
  );
  await writeFile(
    join(src, "b.js"),
    [
      'export * from "./a.jsx";',
      "export const fromB = 7;",
      "",
    ].join("\n"),
    "utf8",
  );
  await writeFile(
    join(src, "entry.js"),
    [
      'import { App, afterApostrophe, fromB } from "./b.js";',
      "export const check = [App, afterApostrophe, fromB];",
      "",
    ].join("\n"),
    "utf8",
  );

  const violations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.deepEqual(violations, []);
});

test("enforces true lexical scope bindings, control-flow regex literals, and ambiguous star re-exports", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-ast-scope-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(
    join(src, "left.js"),
    "export const conflict = 1; export const shared = 10;\n",
    "utf8",
  );
  await writeFile(
    join(src, "right.js"),
    'import { shared } from "./left.js"; export { shared }; export const conflict = 2;\n',
    "utf8",
  );
  await writeFile(
    join(src, "barrel.js"),
    'export * from "./left.js"; export * from "./right.js";\n',
    "utf8",
  );
  await writeFile(
    join(src, "consumer.js"),
    [
      'import { conflict, shared } from "./barrel.js";',
      "export function other(scopedHelper) {",
      "  if (scopedHelper) /hello/.test(String(scopedHelper));",
      "  return scopedHelper + shared + conflict;",
      "}",
      "export const leaked = scopedHelper();",
      "",
    ].join("\n"),
    "utf8",
  );

  const violations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  const joined = violations.join("\n");
  assert.equal(violations.length, 2, joined);
  assert.match(joined, /\[ambiguous-star-export\].*"conflict"/);
  assert.match(joined, /\[unbound-module-symbol\].*"scopedHelper"/);
});

test("unifies named default declaration binding origin and rejects conflicting star-exported namespace bindings", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-def-ns-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(
    join(src, "origin.js"),
    "export default function sameFn() { return 1; }\nexport { sameFn };\nexport const valExpr = 9;\n",
    "utf8",
  );
  await writeFile(
    join(src, "b1.js"),
    'export { default as sameFn } from "./origin.js";\nimport * as ns from "./origin.js"; export { ns };\n',
    "utf8",
  );
  await writeFile(
    join(src, "b2.js"),
    'export { sameFn };\nimport { sameFn } from "./origin.js";\nimport * as ns from "./origin.js"; export { ns };\n',
    "utf8",
  );
  await writeFile(
    join(src, "top.js"),
    'export * from "./b1.js";\nexport * from "./b2.js";\n',
    "utf8",
  );
  await writeFile(
    join(src, "use_top.js"),
    'import { sameFn, ns } from "./top.js";\nexport const v = sameFn() + Number(Boolean(ns));\n',
    "utf8",
  );

  const violations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.equal(violations.length, 1, violations.join("\n"));
  assert.match(violations[0], /\[ambiguous-star-export\].*"ns"/);
});

test("treats export default <identifier_expr> as a distinct *default* binding per ECMAScript Table 55", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-def-expr-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(join(src, "m.js"), "const helper = 1; export default helper; export { helper };\n", "utf8");
  await writeFile(join(src, "d1.js"), 'export { default as helper } from "./m.js";\n', "utf8");
  await writeFile(join(src, "d2.js"), 'export { helper } from "./m.js";\n', "utf8");
  await writeFile(join(src, "comb.js"), 'export * from "./d1.js";\nexport * from "./d2.js";\n', "utf8");
  await writeFile(join(src, "use.js"), 'import { helper } from "./comb.js";\nexport const out = helper;\n', "utf8");

  const violations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.equal(violations.length, 1, violations.join("\n"));
  assert.match(violations[0], /\[ambiguous-star-export\].*"helper"/);
});
test("propagates unknown external star exports through named and imported-local re-exports while rejecting default forwarding", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-ext-star-named-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(join(src, "ext_barrel.js"), 'export * from "solid-js";\n', "utf8");
  await writeFile(join(src, "named_re.js"), 'export { createSignal, createMemo } from "./ext_barrel.js";\n', "utf8");
  await writeFile(
    join(src, "local_re.js"),
    'import { createSignal, createEffect } from "./ext_barrel.js";\nexport { createSignal, createEffect };\n',
    "utf8",
  );
  await writeFile(
    join(src, "diamond.js"),
    'export * from "./named_re.js";\nexport * from "./local_re.js";\n',
    "utf8",
  );
  await writeFile(
    join(src, "consumer.js"),
    'import { createSignal, createMemo, createEffect } from "./diamond.js";\nexport const all = [createSignal, createMemo, createEffect];\n',
    "utf8",
  );

  const cleanViolations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.deepEqual(cleanViolations, []);

  // `export *` never forwards `default`, so named `default` re-exports/imports from an external-star barrel must fail
  await writeFile(
    join(src, "bad_default.js"),
    'import { default as badImp } from "./ext_barrel.js";\nexport { default as badRe } from "./ext_barrel.js";\nexport const used = badImp;\n',
    "utf8",
  );
  const defViolations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.equal(defViolations.length, 2, defViolations.join("\n"));
  assert.ok(defViolations.every((v) => v.includes("[missing-named-export]") && v.includes('"default"')));
});
test("unifies direct external named forwarding with single- and multi-package external star barrels while flagging disjoint conflicts", async (t) => {
  const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-ext-unify-"));
  t.after(async () => {
    await rm(tempRoot, { recursive: true, force: true });
  });
  const src = join(tempRoot, "software_safe_src");
  await mkdir(src, { recursive: true });

  await writeFile(join(src, "single_barrel.js"), 'export * from "node:path";\n', "utf8");
  await writeFile(join(src, "multi_barrel.js"), 'export * from "node:path";\nexport * from "node:fs";\n', "utf8");
  await writeFile(join(src, "direct_path.js"), 'export { join as joinPath, sep } from "node:path";\n', "utf8");
  await writeFile(join(src, "via_single.js"), 'export { join as joinPath } from "./single_barrel.js";\n', "utf8");
  await writeFile(join(src, "via_multi.js"), 'export { sep } from "./multi_barrel.js";\n', "utf8");
  await writeFile(
    join(src, "combined.js"),
    'export * from "./direct_path.js";\nexport * from "./via_single.js";\nexport * from "./via_multi.js";\n',
    "utf8",
  );
  await writeFile(
    join(src, "ok_consumer.js"),
    'import { joinPath, sep } from "./combined.js";\nexport const check = [joinPath, sep];\n',
    "utf8",
  );

  const okViolations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.deepEqual(okViolations, []);

  // Disjoint external packages vs local binding must still report [ambiguous-star-export]
  await writeFile(join(src, "local_sep.js"), 'export const sep = "/";\n', "utf8");
  await writeFile(join(src, "bad_comb.js"), 'export * from "./via_multi.js";\nexport * from "./local_sep.js";\n', "utf8");
  await writeFile(join(src, "bad_use.js"), 'import { sep } from "./bad_comb.js";\nexport const x = sep;\n', "utf8");

  const badViolations = await auditViewerModuleGraphAndBindings(src, tempRoot);
  assert.equal(badViolations.length, 1, badViolations.join("\n"));
  assert.match(badViolations[0], /\[ambiguous-star-export\].*"sep"/);
});
