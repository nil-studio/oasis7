import assert from "node:assert/strict";
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { parseViewerFinalizationArgs, writeViewerCompatAliases } from "./viewer-compat-aliases.mjs";

const tempRoot = await mkdtemp(join(tmpdir(), "oasis7-viewer-compat-aliases-"));
const viewerRoot = join(tempRoot, "viewer");
const distDir = join(viewerRoot, "dist");
const canonicalHtml = '<!doctype html><script type="module" src="./viewer.js"></script>\n';
const canonicalClaimEvidence = `<!doctype html>
<html>
  <head>
    <title>viewer first agent claim evidence</title>
  </head>
  <body>
    <iframe id="viewer-frame" src="./viewer.html?test_api=1&connect=0" title="viewer first agent claim evidence"></iframe>
    <script>
      const snapshot = { eligible_balance_after: 0, upkeep_runway_epochs: 0 };
      const frame = document.getElementById("viewer-frame");
    </script>
  </body>
</html>
`;

try {
  assert.deepEqual(parseViewerFinalizationArgs([]), { profile: "release", canonicalOnly: true });
  assert.deepEqual(parseViewerFinalizationArgs(["release"]), { profile: "release", canonicalOnly: true });
  assert.deepEqual(parseViewerFinalizationArgs(["visual-test"]), { profile: "visual-test", canonicalOnly: true });
  assert.deepEqual(parseViewerFinalizationArgs(["release", "--canonical-only"]), {
    profile: "release", canonicalOnly: true,
  });
  assert.deepEqual(parseViewerFinalizationArgs(["--canonical-only", "visual-test"]), {
    profile: "visual-test", canonicalOnly: true,
  });
  assert.deepEqual(parseViewerFinalizationArgs(["visual-test", "--canonical-only"]), {
    profile: "visual-test", canonicalOnly: true,
  });
  assert.deepEqual(parseViewerFinalizationArgs(["--canonical-only"]), {
    profile: "release", canonicalOnly: true,
  });
  for (const invalid of [
    ["unknown"], ["release", "visual-test"], ["--canonical-only", "--canonical-only"],
    ["release", "--unknown"], ["--unknown", "--canonical-only"],
  ]) {
    assert.throws(() => parseViewerFinalizationArgs(invalid), /usage: finalize-software-safe-build/);
  }
  const packageJson = JSON.parse(await readFile(new URL("../package.json", import.meta.url), "utf8"));
  assert.match(
    packageJson.scripts["build:viewer:canonical-only"],
    /finalize-software-safe-build\.mjs release --canonical-only$/,
  );
  assert.match(
    packageJson.scripts["build:viewer"],
    /finalize-software-safe-build\.mjs$/,
  );
  assert.match(packageJson.scripts["build:viewer:visual-test"],
    /^vite build --mode visual-test --config vite\.software-safe\.config\.mjs && node \.\/scripts\/finalize-software-safe-build\.mjs visual-test$/);
  assert.equal(
    packageJson.scripts["build:viewer:visual-test:canonical-only"],
    packageJson.scripts["build:viewer:visual-test"] + " --canonical-only",
    "visual-test canonical-only must preserve the same Vite test profile and only change emitted aliases",
  );
  await mkdir(distDir, { recursive: true });
  await writeFile(join(viewerRoot, "viewer.html"), canonicalHtml, "utf8");
  await writeFile(join(viewerRoot, "viewer_first_agent_claim_evidence.html"), canonicalClaimEvidence, "utf8");
  await writeFile(join(distDir, "viewer.js"), 'console.log("canonical");\n', "utf8");
  await writeFile(join(distDir, "viewer_first_agent_claim_evidence.html"), canonicalClaimEvidence, "utf8");
  for (const name of ["software_safe.html", "software_safe.js", "software_safe_first_agent_claim_evidence.html"]) {
    for (const suffix of ["", ".gz", ".br"]) {
      await writeFile(join(distDir, name + suffix), "stale retired alias", "utf8");
    }
  }
  await writeViewerCompatAliases(viewerRoot, distDir);
  for (const name of ["software_safe.html", "software_safe.js", "software_safe_first_agent_claim_evidence.html"]) {
    for (const suffix of ["", ".gz", ".br"]) {
      await assert.rejects(access(join(distDir, name + suffix)), { code: "ENOENT" });
    }
  }
  assert.equal(await readFile(join(distDir, "viewer.js"), "utf8"), 'console.log("canonical");\n');
  assert.equal(await readFile(join(distDir, "viewer_first_agent_claim_evidence.html"), "utf8"), canonicalClaimEvidence);
  assert.equal(await readFile(join(viewerRoot, "viewer.html"), "utf8"), canonicalHtml);

  const visualTestDist = join(viewerRoot, ".viewer-test-dist");
  await mkdir(visualTestDist, { recursive: true });
  await writeFile(join(visualTestDist, "viewer.js"), "visual-test canonical JS\n", "utf8");
  await writeFile(join(visualTestDist, "viewer_first_agent_claim_evidence.html"), canonicalClaimEvidence);
  for (const name of ["software_safe.html", "software_safe.js", "software_safe_first_agent_claim_evidence.html"]) {
    for (const suffix of ["", ".gz", ".br"]) {
      await writeFile(join(visualTestDist, name + suffix), "stale visual-test alias");
    }
  }
  await writeViewerCompatAliases(viewerRoot, visualTestDist);
  for (const name of ["software_safe.html", "software_safe.js", "software_safe_first_agent_claim_evidence.html"]) {
    for (const suffix of ["", ".gz", ".br"]) {
      await assert.rejects(access(join(visualTestDist, name + suffix)), { code: "ENOENT" });
    }
  }
  assert.equal(await readFile(join(visualTestDist, "viewer.js"), "utf8"), "visual-test canonical JS\n");
  assert.equal(await readFile(join(visualTestDist, "viewer_first_agent_claim_evidence.html"), "utf8"), canonicalClaimEvidence);
  await writeViewerCompatAliases(viewerRoot, distDir);

  await assert.rejects(access(join(viewerRoot, "software_safe.js")));
  await assert.rejects(access(join(viewerRoot, "software_safe.html")));
  await assert.rejects(access(join(viewerRoot, "software_safe_first_agent_claim_evidence.html")));
} finally {
  await rm(tempRoot, { recursive: true, force: true });
}

console.log("viewer-compat-aliases.test: OK");
