import { mkdir, rm } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

// Parse canonical Viewer finalization profiles; retired flags fail closed.
export function parseViewerFinalizationArgs(args) {
  if (args.length > 1 || (args.length === 1 && !["release", "visual-test"].includes(args[0]))) {
    throw new Error("usage: finalize-software-safe-build.mjs [release|visual-test]");
  }
  return { profile: args[0] || "release" };
}

export async function writeViewerCompatAliases(_viewerRoot, distDir) {
  const outputDir = resolve(distDir);
  await mkdir(outputDir, { recursive: true });
  const retiredAliasPaths = [
    resolve(outputDir, "software_safe.html"),
    resolve(outputDir, "software_safe.js"),
    resolve(outputDir, "software_safe_first_agent_claim_evidence.html"),
  ];
  // Scrub any stale raw or precompressed retired routes from reused dist directories.
  await Promise.all(retiredAliasPaths.flatMap((path) => [path, `${path}.gz`, `${path}.br`])
    .map((path) => rm(path, { force: true })));
}

async function runCli() {
  const [, , viewerRoot, distDir, ...rest] = process.argv;
  if (!viewerRoot || !distDir || rest.length) {
    throw new Error("usage: node viewer-compat-aliases.mjs <viewer-root> <dist-dir>");
  }
  await writeViewerCompatAliases(viewerRoot, distDir);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await runCli();
}
