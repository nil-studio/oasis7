import { access, readFile, readdir } from "node:fs/promises";
import { basename, join, relative, resolve } from "node:path";

function evalSimpleIntegerExpr(rawExpr) {
  const cleaned = String(rawExpr || "").replaceAll("_", "").trim();
  if (!/^\d+(?:\s*\*\s*\d+)*$/.test(cleaned)) {
    return null;
  }
  return cleaned
    .split("*")
    .map((part) => Number(part.trim()))
    .reduce((acc, num) => acc * num, 1);
}

function parseRustMethodArms(rustSource, methodName) {
  const methodRe = new RegExp(
    `fn\\s+${methodName}\\s*\\(\\s*self\\s*\\)\\s*->\\s*usize\\s*\\{[\\s\\S]*?match\\s+self\\s*\\{([\\s\\S]*?)\\}\\s*\\}`,
  );
  const match = rustSource.match(methodRe);
  if (!match) return null;
  const body = match[1];
  const legacyMatch = body.match(/Self::Legacy\s*=>\s*([^,\n]+),/);
  const worldViewMatch = body.match(/Self::WorldView\s*=>\s*([^,\n]+),/);
  if (!legacyMatch || !worldViewMatch) return null;
  const legacyVal = evalSimpleIntegerExpr(legacyMatch[1]);
  const worldViewVal = evalSimpleIntegerExpr(worldViewMatch[1]);
  if (legacyVal === null || worldViewVal === null) return null;
  return { legacy: legacyVal, worldView: worldViewVal };
}

export function parseRustDisplayProfiles(rustSource) {
  const legacyName = rustSource.match(/#\[serde\(rename\s*=\s*"([^"]+)"\)\]\s*Legacy\b/)?.[1] || null;
  const worldViewName = rustSource.match(/#\[serde\(rename\s*=\s*"([^"]+)"\)\]\s*WorldView\b/)?.[1] || null;
  const bytes = parseRustMethodArms(rustSource, "bytes");
  const markers = parseRustMethodArms(rustSource, "markers");
  const labels = parseRustMethodArms(rustSource, "labels");
  const nodes = parseRustMethodArms(rustSource, "nodes");
  if (!legacyName || !worldViewName || !bytes || !markers || !labels || !nodes) {
    return null;
  }
  return {
    legacy: {
      name: legacyName,
      markers: markers.legacy,
      labels: labels.legacy,
      bytes: bytes.legacy,
      nodes: nodes.legacy,
    },
    worldView: {
      name: worldViewName,
      markers: markers.worldView,
      labels: labels.worldView,
      bytes: bytes.worldView,
      nodes: nodes.worldView,
    },
  };
}

function parseJsProfileConst(jsSource, constName) {
  const re = new RegExp(`const\\s+${constName}\\s*=\\s*Object\\.freeze\\(\\s*\\{([^}]+)\\}\\s*\\)`);
  const body = jsSource.match(re)?.[1];
  if (!body) return null;
  const name = body.match(/\bname\s*:\s*["']([^"']+)["']/)?.[1] || null;
  const markers = evalSimpleIntegerExpr(body.match(/\bmarkers\s*:\s*([^,}]+)/)?.[1]);
  const labels = evalSimpleIntegerExpr(body.match(/\blabels\s*:\s*([^,}]+)/)?.[1]);
  const bytes = evalSimpleIntegerExpr(body.match(/\bbytes\s*:\s*([^,}]+)/)?.[1]);
  const nodes = evalSimpleIntegerExpr(body.match(/\bnodes\s*:\s*([^,}]+)/)?.[1]);
  if (!name || markers === null || labels === null || bytes === null || nodes === null) {
    return null;
  }
  return { name, markers, labels, bytes, nodes };
}

export function parseJsDisplayProfiles(jsSource) {
  const legacy = parseJsProfileConst(jsSource, "LEGACY_DISPLAY_PROFILE");
  const worldView = parseJsProfileConst(jsSource, "WORLD_VIEW_DISPLAY_PROFILE");
  const capacityGuard = evalSimpleIntegerExpr(jsSource.match(/\bitems\s*>\s*(\d+)/)?.[1]);
  if (!legacy || !worldView || capacityGuard === null) return null;
  return { legacy, worldView, capacityGuard };
}

export function verifyCrossLanguageSourceParity({
  rustDisplayProfileSource,
  jsDisplayProfileSource,
  rustPixelWorldLibSource,
  jsPixelWorldWasmSource,
  rustBrowserGameClientLibSource,
  jsBrowserGameProtocolSource,
}) {
  const failures = [];
  const rustProfiles = parseRustDisplayProfiles(rustDisplayProfileSource);
  const jsProfiles = parseJsDisplayProfiles(jsDisplayProfileSource);
  if (!rustProfiles) {
    failures.push("crates/pixel_world_bridge/src/display_profile.rs could not parse DisplayProfile budget methods");
  }
  if (!jsProfiles) {
    failures.push("crates/oasis7_viewer/software_safe_src/pixel_world_display_profile.js could not parse frozen display profiles");
  }
  if (rustProfiles && jsProfiles) {
    for (const tier of ["legacy", "worldView"]) {
      for (const field of ["name", "markers", "labels", "bytes", "nodes"]) {
        if (rustProfiles[tier][field] !== jsProfiles[tier][field]) {
          failures.push(
            `[cross-lang-display-profile] ${tier}.${field} drifted between Rust display_profile.rs (${rustProfiles[tier][field]}) and JS pixel_world_display_profile.js (${jsProfiles[tier][field]})`,
          );
        }
      }
    }
    if (jsProfiles.capacityGuard !== rustProfiles.worldView.markers) {
      failures.push(
        `[cross-lang-display-profile] pixel_world_display_profile.js world-view item cap (${jsProfiles.capacityGuard}) drifted from Rust WorldView.markers() (${rustProfiles.worldView.markers})`,
      );
    }
  }

  for (const contractConst of ["HOTSPOT_TEST_READBACK_CONTRACT", "LOCATION_TEST_READBACK_CONTRACT"]) {
    const rustVal = rustPixelWorldLibSource.match(
      new RegExp(`const\\s+${contractConst}\\s*:\\s*&str\\s*=\\s*"([^"]+)"`),
    )?.[1];
    const jsVal = jsPixelWorldWasmSource.match(
      new RegExp(`const\\s+${contractConst}\\s*=\\s*["']([^"']+)["']`),
    )?.[1];
    if (!rustVal || !jsVal || rustVal !== jsVal) {
      failures.push(
        `[cross-lang-readback-contract] ${contractConst} drifted between crates/pixel_world_bridge/src/lib.rs (${rustVal ?? "<missing>"}) and pixel_world_runtime_module_wasm.js (${jsVal ?? "<missing>"})`,
      );
    }
  }

  const rustMaxJson = evalSimpleIntegerExpr(
    rustBrowserGameClientLibSource.match(/const\s+MAX_JSON_BYTES\s*:\s*usize\s*=\s*([^;]+);/)?.[1],
  );
  const jsMaxJson = evalSimpleIntegerExpr(
    jsBrowserGameProtocolSource.match(
      /export\s+const\s+BROWSER_GAME_PROTOCOL_MAX_JSON_BYTES\s*=\s*([^;]+);/,
    )?.[1],
  );
  if (rustMaxJson === null || jsMaxJson === null || rustMaxJson !== jsMaxJson) {
    failures.push(
      `[cross-lang-max-json-bytes] MAX_JSON_BYTES drifted between crates/oasis7_browser_game_client/src/lib.rs (${rustMaxJson ?? "<missing>"}) and browser_game_protocol.js (${jsMaxJson ?? "<missing>"})`,
    );
  }

  return failures;
}

async function fileExists(targetPath) {
  try {
    await access(targetPath);
    return true;
  } catch {
    return false;
  }
}

export async function auditCoreLayerTypeCheckContracts({ repoRoot }) {
  const failures = [];
  const tsconfigPath = resolve(repoRoot, "crates", "oasis7_viewer", "tsconfig.json");
  if (!await fileExists(tsconfigPath)) {
    failures.push("crates/oasis7_viewer/tsconfig.json must exist to enforce checkJs across L0-L2 core layers");
  } else {
    try {
      const parsed = JSON.parse(await readFile(tsconfigPath, "utf8"));
      if (parsed?.compilerOptions?.allowJs !== true || parsed?.compilerOptions?.checkJs !== true) {
        failures.push("crates/oasis7_viewer/tsconfig.json must enable compilerOptions.allowJs and compilerOptions.checkJs");
      }
    } catch (error) {
      failures.push(`crates/oasis7_viewer/tsconfig.json is invalid JSON: ${String(error)}`);
    }
  }

  const coreLayerDirs = ["runtime_primitives", "transport_session", "domain_models"];
  for (const dirName of coreLayerDirs) {
    const absDir = resolve(repoRoot, "crates", "oasis7_viewer", "software_safe_src", dirName);
    if (!await fileExists(absDir)) continue;
    const entries = await readdir(absDir, { withFileTypes: true });
    for (const entry of entries) {
      if (!entry.isFile() || !entry.name.endsWith(".js") || /\.test\.js$/.test(entry.name)) {
        continue;
      }
      const fullPath = join(absDir, entry.name);
      const relPath = relative(repoRoot, fullPath).replaceAll("\\", "/");
      const head = (await readFile(fullPath, "utf8")).slice(0, 256);
      if (!/^\s*\/\/\s*@ts-check\b/m.test(head)) {
        failures.push(`${relPath} [core-layer-ts-check] L0-L2 core module must include a leading '// @ts-check' directive`);
      }
    }
  }

  return failures;
}

export async function auditViewerCrossLanguageContracts({ repoRoot }) {
  const [
    rustDisplayProfileSource,
    jsDisplayProfileSource,
    rustPixelWorldLibSource,
    jsPixelWorldWasmSource,
    rustBrowserGameClientLibSource,
    jsBrowserGameProtocolSource,
    typeCheckFailures,
  ] = await Promise.all([
    readFile(resolve(repoRoot, "crates/pixel_world_bridge/src/display_profile.rs"), "utf8"),
    readFile(resolve(repoRoot, "crates/oasis7_viewer/software_safe_src/pixel_world_display_profile.js"), "utf8"),
    readFile(resolve(repoRoot, "crates/pixel_world_bridge/src/lib.rs"), "utf8"),
    readFile(resolve(repoRoot, "crates/oasis7_viewer/software_safe_src/pixel_world_runtime_module_wasm.js"), "utf8"),
    readFile(resolve(repoRoot, "crates/oasis7_browser_game_client/src/lib.rs"), "utf8"),
    readFile(resolve(repoRoot, "crates/oasis7_viewer/software_safe_src/browser_game_protocol.js"), "utf8"),
    auditCoreLayerTypeCheckContracts({ repoRoot }),
  ]);

  return [
    ...verifyCrossLanguageSourceParity({
      rustDisplayProfileSource,
      jsDisplayProfileSource,
      rustPixelWorldLibSource,
      jsPixelWorldWasmSource,
      rustBrowserGameClientLibSource,
      jsBrowserGameProtocolSource,
    }),
    ...typeCheckFailures,
  ];
}
