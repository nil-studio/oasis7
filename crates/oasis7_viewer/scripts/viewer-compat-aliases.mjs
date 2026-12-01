import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const softwareSafeBundleAlias = [
  "// Generated compat alias; canonical bundle truth lives in ./viewer.js.",
  'import "./viewer.js";',
  "",
].join("\n");

const claimEvidenceReplacements = [
  ["<title>viewer first agent claim evidence</title>", "<title>software_safe compatibility first agent claim evidence</title>"],
  ['id="viewer-frame"', 'id="software-safe-frame"'],
  ['./viewer.html?test_api=1&connect=0', './software_safe.html?test_api=1&connect=0'],
  ['title="viewer first agent claim evidence"', 'title="software_safe compatibility first agent claim evidence"'],
  ['document.getElementById("viewer-frame")', 'document.getElementById("software-safe-frame")'],
];

function replaceOne(source, before, after) {
  const first = source.indexOf(before);
  if (first === -1 || source.indexOf(before, first + before.length) !== -1) {
    throw new Error(`canonical first-agent claim page must contain exactly one ${JSON.stringify(before)}`);
  }
  return `${source.slice(0, first)}${after}${source.slice(first + before.length)}`;
}

export function createSoftwareSafeBundleAlias() {
  return softwareSafeBundleAlias;
}

export function createSoftwareSafeClaimEvidenceAlias(canonicalHtml) {
  return claimEvidenceReplacements.reduce(
    (html, [before, after]) => replaceOne(html, before, after),
    canonicalHtml,
  );
}

// Keep the full build's output mode explicit until the release/Preview
// consumers have been migrated. Invalid or repeated flags fail closed.
export function parseViewerFinalizationArgs(args) {
  const canonicalFlags = args.filter((arg) => arg === "--canonical-only");
  const profiles = args.filter((arg) => arg !== "--canonical-only");
  if (canonicalFlags.length > 1 || profiles.length > 1
      || (profiles.length && !["release", "visual-test"].includes(profiles[0]))) {
    throw new Error("usage: finalize-software-safe-build.mjs [release|visual-test] [--canonical-only]");
  }
  return { profile: profiles[0] || "release", canonicalOnly: canonicalFlags.length === 1 };
}

export async function writeViewerCompatAliases(viewerRoot, distDir, { canonicalOnly = false } = {}) {
  const canonicalHtmlPath = resolve(viewerRoot, "viewer.html");
  const canonicalClaimEvidencePath = resolve(viewerRoot, "viewer_first_agent_claim_evidence.html");
  const outputDir = resolve(distDir);
  await mkdir(outputDir, { recursive: true });
  const aliasPaths = [
    resolve(outputDir, "software_safe.html"),
    resolve(outputDir, "software_safe.js"),
    resolve(outputDir, "software_safe_first_agent_claim_evidence.html"),
  ];
  if (canonicalOnly) {
    // A stale generated dist must not republish raw or precompressed retired routes.
    // Keep this opt-in until the distribution consumers move to canonical-only.
    await Promise.all(aliasPaths.flatMap((path) => [path, `${path}.gz`, `${path}.br`])
      .map((path) => rm(path, { force: true })));
    return;
  }

  const [canonicalHtml, canonicalClaimEvidence] = await Promise.all([
    readFile(canonicalHtmlPath, "utf8"),
    readFile(canonicalClaimEvidencePath, "utf8"),
  ]);

  await Promise.all([
    writeFile(aliasPaths[0], canonicalHtml, "utf8"),
    writeFile(aliasPaths[1], createSoftwareSafeBundleAlias(), "utf8"),
    writeFile(
      aliasPaths[2],
      createSoftwareSafeClaimEvidenceAlias(canonicalClaimEvidence),
      "utf8",
    ),
  ]);
}

async function runCli() {
  const [, , viewerRoot, distDir, mode, ...rest] = process.argv;
  if (!viewerRoot || !distDir || rest.length || (mode && mode !== "--canonical-only")) {
    throw new Error("usage: node viewer-compat-aliases.mjs <viewer-root> <dist-dir> [--canonical-only]");
  }
  await writeViewerCompatAliases(viewerRoot, distDir, { canonicalOnly: mode === "--canonical-only" });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await runCli();
}
