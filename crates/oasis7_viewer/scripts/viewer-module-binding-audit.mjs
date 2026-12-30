import { execFileSync } from "node:child_process";
import { access, readFile, readdir } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, extname, join, relative, resolve } from "node:path";

export const VIEWER_SOFT_LINE_LIMIT = 950;

const requireFromHere = createRequire(import.meta.url);

function loadNodePackage(pkgName) {
  try {
    return requireFromHere(pkgName);
  } catch (primaryErr) {
    const fallbackPaths = ["/usr/share/nodejs", "/usr/lib/nodejs"];
    for (const base of fallbackPaths) {
      try {
        return requireFromHere(join(base, pkgName));
      } catch {
        // try next fallback path
      }
    }
    throw primaryErr;
  }
}

const babelParser = loadNodePackage("@babel/parser");
const babelTraverseMod = loadNodePackage("@babel/traverse");
const traverseAst = typeof babelTraverseMod === "function"
  ? babelTraverseMod
  : babelTraverseMod.default;

const STANDARD_GLOBALS = new Set([
  "AbortController", "AbortSignal", "AggregateError", "AnalyserNode", "Animation",
  "Array", "ArrayBuffer", "Audio", "AudioBuffer", "AudioContext", "BigInt",
  "BigInt64Array", "BigUint64Array", "Blob", "Boolean", "BroadcastChannel",
  "Buffer", "ByteLengthQueuingStrategy", "CSS", "CSSStyleSheet", "Cache",
  "CacheStorage", "CanvasGradient", "CanvasPattern", "CanvasRenderingContext2D",
  "ClipboardEvent", "ClipboardItem", "CloseEvent", "Comment", "CompressionStream",
  "CountQueuingStrategy", "Crypto", "CryptoKey", "CustomElementRegistry",
  "CustomEvent", "DOMException", "DOMMatrix", "DOMParser", "DOMPoint", "DOMRect",
  "DOMRectReadOnly", "DataTransfer", "DataView", "Date", "DecompressionStream",
  "Document", "DocumentFragment", "DragEvent", "Element", "Error", "ErrorEvent",
  "EvalError", "Event", "EventSource", "EventTarget", "File", "FileList",
  "FileReader", "FinalizationRegistry", "Float32Array", "Float64Array",
  "FocusEvent", "FontFace", "FormData", "Function", "GainNode", "GamepadEvent",
  "HTMLAnchorElement", "HTMLAudioElement", "HTMLButtonElement",
  "HTMLCanvasElement", "HTMLDetailsElement", "HTMLDialogElement", "HTMLDivElement",
  "HTMLElement", "HTMLFieldSetElement", "HTMLFormElement", "HTMLIFrameElement",
  "HTMLImageElement", "HTMLInputElement", "HTMLLabelElement", "HTMLMediaElement",
  "HTMLOptionElement", "HTMLOutputElement", "HTMLProgressElement",
  "HTMLSelectElement", "HTMLSpanElement", "HTMLStyleElement", "HTMLTableCellElement",
  "HTMLTableElement", "HTMLTableRowElement", "HTMLTemplateElement",
  "HTMLTextAreaElement", "HTMLVideoElement", "HashChangeEvent", "Headers",
  "History", "IDBCursor", "IDBDatabase", "IDBFactory", "IDBIndex", "IDBKeyRange",
  "IDBObjectStore", "IDBOpenDBRequest", "IDBRequest", "IDBTransaction", "Image",
  "ImageBitmap", "ImageData", "Infinity", "InputEvent", "Int8Array", "Int16Array",
  "Int32Array", "IntersectionObserver", "Intl", "JSON", "KeyboardEvent",
  "Location", "Map", "Math", "MediaQueryList", "MediaQueryListEvent",
  "MessageChannel", "MessageEvent", "MessagePort", "MouseEvent",
  "MutationObserver", "NaN", "Navigator", "Node", "NodeFilter", "NodeList",
  "Notification", "Number", "Object", "OfflineAudioContext", "OffscreenCanvas",
  "OscillatorNode", "PageTransitionEvent", "Path2D", "Performance",
  "PerformanceObserver", "PointerEvent", "PopStateEvent", "ProgressEvent",
  "Promise", "PromiseRejectionEvent", "Proxy", "Range", "RangeError",
  "ReadableStream", "ReferenceError", "Reflect", "RegExp", "Request",
  "ResizeObserver", "Response", "SVGElement", "SVGPathElement", "SVGSVGElement",
  "Screen", "SecurityPolicyViolationEvent", "Selection", "Set", "ShadowRoot",
  "SharedArrayBuffer", "SharedWorker", "Storage", "StorageEvent", "String",
  "StyleSheet", "SubmitEvent", "SubtleCrypto", "Symbol", "SyntaxError", "Text",
  "TextDecoder", "TextDecoderStream", "TextEncoder", "TextEncoderStream",
  "TextMetrics", "TouchEvent", "TransformStream", "TransitionEvent", "TreeWalker",
  "TypeError", "UIEvent", "URIError", "URL", "URLPattern", "URLSearchParams",
  "Uint8Array", "Uint8ClampedArray", "Uint16Array", "Uint32Array",
  "VisualViewport", "WeakMap", "WeakRef", "WeakSet", "WebAssembly",
  "WebGL2RenderingContext", "WebGLRenderingContext", "WebSocket", "WheelEvent",
  "Window", "Worker", "WritableStream", "XMLHttpRequest", "XMLSerializer",
  "__OASIS7_VISUAL_TEST__", "addEventListener", "alert", "arguments", "atob",
  "blur", "btoa", "caches", "cancelAnimationFrame", "cancelIdleCallback",
  "clearImmediate", "clearInterval", "clearTimeout", "close", "confirm", "console",
  "createImageBitmap", "crossOriginIsolated", "crypto", "customElements",
  "decodeURI", "decodeURIComponent", "devicePixelRatio", "dispatchEvent",
  "document", "encodeURI", "encodeURIComponent", "escape", "eval", "fetch",
  "focus", "frames", "getComputedStyle", "getSelection", "global", "globalThis",
  "history", "indexedDB", "innerHeight", "innerWidth", "isFinite", "isNaN",
  "isSecureContext", "localStorage", "location", "matchMedia", "name",
  "navigator", "onerror", "onload", "open", "opener", "origin", "outerHeight",
  "outerWidth", "pageXOffset", "pageYOffset", "parent", "parseFloat", "parseInt",
  "performance", "postMessage", "print", "process", "prompt", "queueMicrotask",
  "removeEventListener", "reportError", "requestAnimationFrame",
  "requestIdleCallback", "resizeBy", "resizeTo", "screen", "screenLeft",
  "screenTop", "screenX", "screenY", "scroll", "scrollBy", "scrollTo", "scrollX",
  "scrollY", "self", "sessionStorage", "setImmediate", "setInterval",
  "setTimeout", "status", "stop", "structuredClone", "top", "undefined",
  "unescape", "visualViewport", "webkitAudioContext", "window",
]);

const AMBIGUOUS_EXPORT = Symbol("AMBIGUOUS_EXPORT");

function repoRelative(repoRoot, targetPath) {
  return relative(repoRoot, targetPath).replaceAll("\\", "/");
}

export function countLines(text) {
  if (text.length === 0) {
    return 0;
  }
  return text.endsWith("\n") ? text.split("\n").length - 1 : text.split("\n").length;
}

async function fileExists(targetPath) {
  try {
    await access(targetPath);
    return true;
  } catch {
    return false;
  }
}

async function listJsAndJsxFiles(dirPath) {
  if (!await fileExists(dirPath)) {
    return [];
  }
  const entries = await readdir(dirPath, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const entryPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      files.push(...await listJsAndJsxFiles(entryPath));
    } else if (entry.isFile() && /\.(js|jsx)$/.test(entry.name)) {
      files.push(entryPath);
    }
  }
  files.sort();
  return files;
}

function exportedSlotName(node) {
  if (!node) return "";
  return node.type === "StringLiteral" ? node.value : node.name;
}

function collectLValNames(node, out) {
  if (!node) return;
  switch (node.type) {
    case "Identifier":
      out.push(node.name);
      break;
    case "RestElement":
      collectLValNames(node.argument, out);
      break;
    case "AssignmentPattern":
      collectLValNames(node.left, out);
      break;
    case "ArrayPattern":
      for (const elem of node.elements) {
        if (elem) collectLValNames(elem, out);
      }
      break;
    case "ObjectPattern":
      for (const prop of node.properties) {
        if (prop.type === "RestElement") {
          collectLValNames(prop.argument, out);
        } else {
          collectLValNames(prop.value, out);
        }
      }
      break;
    default:
      break;
  }
}

function unwrapJsxRootIdentifier(nameNode) {
  let cur = nameNode;
  while (cur && cur.type === "JSXMemberExpression") {
    cur = cur.object;
  }
  return cur?.type === "JSXIdentifier" ? cur : null;
}

function parseModuleAstSummary(filePath, source) {
  const ast = babelParser.parse(source, {
    sourceType: "module",
    plugins: ["jsx"],
    allowUndeclaredExports: true,
    errorRecovery: false,
  });

  const imports = [];
  const importedBindings = new Map();
  const dynamicImports = [];
  const explicitExports = new Map();
  const reExports = [];
  const exportAllFrom = [];
  const localExportSpecifiers = [];
  const unboundJsxComponents = [];
  const unboundIdentifiers = [];

  // Pass 1: Collect hoisted ImportDeclarations first so `export { x }; import { x } from "./y.js";`
  // resolves `x` through `importedBindings` regardless of statement ordering.
  for (const stmt of ast.program.body) {
    if (stmt.type !== "ImportDeclaration") continue;
    const line = stmt.loc?.start?.line || 1;
    const named = [];
    let defaultLocal = null;
    let namespaceLocal = null;
    for (const spec of stmt.specifiers) {
      const specLine = spec.loc?.start?.line || line;
      if (spec.type === "ImportDefaultSpecifier") {
        defaultLocal = spec.local.name;
      } else if (spec.type === "ImportNamespaceSpecifier") {
        namespaceLocal = spec.local.name;
      } else if (spec.type === "ImportSpecifier") {
        named.push({
          imported: exportedSlotName(spec.imported),
          local: spec.local.name,
          line: specLine,
        });
      }
    }
    const srcVal = stmt.source.value;
    if (defaultLocal) {
      importedBindings.set(defaultLocal, { specifier: srcVal, imported: "default" });
    }
    for (const nm of named) {
      importedBindings.set(nm.local, { specifier: srcVal, imported: nm.imported });
    }
    imports.push({
      specifier: srcVal,
      defaultLocal,
      namespaceLocal,
      named,
      line,
    });
  }

  // Pass 2: Collect Export*Declarations with ECMAScript Table-55 LocalName semantics
  for (const stmt of ast.program.body) {
    const line = stmt.loc?.start?.line || 1;
    if (stmt.type === "ExportDefaultDeclaration") {
      const defDecl = stmt.declaration;
      if ((defDecl?.type === "FunctionDeclaration" || defDecl?.type === "ClassDeclaration") && defDecl.id?.name) {
        explicitExports.set("default", `${filePath}:${defDecl.id.name}`);
      } else {
        explicitExports.set("default", `${filePath}:*default*`);
      }
    } else if (stmt.type === "ExportAllDeclaration") {
      exportAllFrom.push({ specifier: stmt.source.value, line });
    } else if (stmt.type === "ExportNamedDeclaration") {
      if (stmt.declaration) {
        const decl = stmt.declaration;
        if ((decl.type === "FunctionDeclaration" || decl.type === "ClassDeclaration") && decl.id) {
          explicitExports.set(decl.id.name, `${filePath}:${decl.id.name}`);
        } else if (decl.type === "VariableDeclaration") {
          const names = [];
          for (const d of decl.declarations) {
            collectLValNames(d.id, names);
          }
          for (const n of names) {
            explicitExports.set(n, `${filePath}:${n}`);
          }
        }
      }
      if (stmt.source) {
        const specValue = stmt.source.value;
        const items = [];
        for (const spec of stmt.specifiers) {
          const specLine = spec.loc?.start?.line || line;
          if (spec.type === "ExportNamespaceSpecifier") {
            const exportedName = exportedSlotName(spec.exported);
            explicitExports.set(exportedName, `${filePath}:*:${exportedName}`);
          } else if (spec.type === "ExportSpecifier") {
            const importedName = exportedSlotName(spec.local);
            const exportedName = exportedSlotName(spec.exported);
            items.push({ imported: importedName, exported: exportedName, line: specLine });
          }
        }
        reExports.push({ specifier: specValue, items, line });
      } else {
        for (const spec of stmt.specifiers) {
          if (spec.type === "ExportSpecifier") {
            const localName = exportedSlotName(spec.local);
            const exportedName = exportedSlotName(spec.exported);
            if (!importedBindings.has(localName)) {
              explicitExports.set(exportedName, `${filePath}:${localName}`);
            }
            localExportSpecifiers.push({
              local: localName,
              exported: exportedName,
              line: spec.loc?.start?.line || line,
            });
          }
        }
      }
    }
  }

  let programScope = null;
  const seenUnbound = new Set();

  traverseAst(ast, {
    Program(path) {
      programScope = path.scope;
    },
    Import(path) {
      const parent = path.parent;
      if (
        parent?.type === "CallExpression"
        && parent.arguments.length >= 1
        && parent.arguments[0].type === "StringLiteral"
      ) {
        dynamicImports.push({
          specifier: parent.arguments[0].value,
          line: parent.loc?.start?.line || 1,
        });
      }
    },
    JSXOpeningElement(path) {
      const rootIdent = unwrapJsxRootIdentifier(path.node.name);
      if (!rootIdent) return;
      const tagName = rootIdent.name;
      // Intrinsic lowercase HTML/SVG element (`<div>`, `<svg>`) without member access
      if (path.node.name.type === "JSXIdentifier" && /^[a-z]/.test(tagName)) {
        return;
      }
      if (tagName === "this") return;
      if (!path.scope.hasBinding(tagName) && !STANDARD_GLOBALS.has(tagName)) {
        const key = `jsx:${tagName}`;
        if (!seenUnbound.has(key)) {
          seenUnbound.add(key);
          unboundJsxComponents.push({
            name: tagName,
            line: rootIdent.loc?.start?.line || 1,
          });
        }
      }
    },
    ReferencedIdentifier(path) {
      // ExportSpecifier local identifiers (`export { foo }` and `export { foo } from "./x.js"`)
      // are validated separately with dedicated diagnostic codes.
      if (path.parent?.type === "ExportSpecifier") {
        return;
      }
      // JSXOpeningElement / JSXClosingElement tag identifiers are handled by JSXOpeningElement above.
      if (
        path.parent?.type === "JSXOpeningElement"
        || path.parent?.type === "JSXClosingElement"
        || path.parent?.type === "JSXMemberExpression"
      ) {
        return;
      }
      const name = path.node.name;
      if (STANDARD_GLOBALS.has(name) || path.scope.hasBinding(name)) {
        return;
      }
      const key = `id:${name}`;
      if (!seenUnbound.has(key)) {
        seenUnbound.add(key);
        unboundIdentifiers.push({
          name,
          line: path.node.loc?.start?.line || 1,
        });
      }
    },
  });

  const missingLocalExports = [];
  for (const item of localExportSpecifiers) {
    if (!programScope?.hasBinding(item.local)) {
      missingLocalExports.push(item);
    }
  }

  return {
    filePath,
    imports,
    importedBindings,
    localExportSpecifiers,
    dynamicImports,
    explicitExports,
    reExports,
    exportAllFrom,
    missingLocalExports,
    unboundJsxComponents,
    unboundIdentifiers,
  };
}

function resolveRelativeModulePath(fromFile, specifier, knownFilesSet) {
  const candidateBase = resolve(dirname(fromFile), specifier);
  if (knownFilesSet.has(candidateBase)) {
    return candidateBase;
  }
  if (!extname(candidateBase)) {
    for (const ext of [".js", ".jsx", "/index.js", "/index.jsx"]) {
      if (knownFilesSet.has(`${candidateBase}${ext}`)) {
        return `${candidateBase}${ext}`;
      }
    }
  }
  return null;
}

export async function auditViewerModuleGraphAndBindings(sourceDir, repoRoot) {
  const files = await listJsAndJsxFiles(sourceDir);
  const filesSet = new Set(files);
  const summaries = new Map();
  const violations = [];

  for (const filePath of files) {
    const source = await readFile(filePath, "utf8");
    try {
      summaries.set(filePath, parseModuleAstSummary(filePath, source));
    } catch (err) {
      const relFile = repoRelative(repoRoot, filePath);
      const errLine = err?.loc?.line || 1;
      violations.push(`${relFile}:${errLine} [syntax-error] ${err.message}`);
    }
  }

  // ECMAScript 16.2.1.6.3 ResolveExport fixed-point propagation with origin tracking
  // so explicit exports take precedence, diamond star-exports of the same binding pass,
  // and conflicting star-exports from distinct origins are marked AMBIGUOUS_EXPORT.
  const resolvedExports = new Map();
  const explicitExportNames = new Map();
  const externalStarPackages = new Map();
  for (const [fp, sum] of summaries.entries()) {
    const map = new Map(sum.explicitExports);
    const expNames = new Set(sum.explicitExports.keys());
    for (const reExp of sum.reExports) {
      for (const item of reExp.items) {
        expNames.add(item.exported);
      }
    }
    for (const item of sum.localExportSpecifiers) {
      expNames.add(item.exported);
    }
    resolvedExports.set(fp, map);
    explicitExportNames.set(fp, expNames);
    externalStarPackages.set(
      fp,
      new Set(
        sum.exportAllFrom
          .filter((star) => !star.specifier.startsWith("."))
          .map((star) => star.specifier),
      ),
    );
  }

  const EXT_PREFIX = "external:";
  function encodeExternalCandidates(pairs) {
    return `${EXT_PREFIX}${[...pairs].sort().join("\0")}`;
  }

  function decodeExternalCandidates(origin) {
    if (typeof origin !== "string" || !origin.startsWith(EXT_PREFIX)) {
      return null;
    }
    return new Set(origin.slice(EXT_PREFIX.length).split("\0").filter(Boolean));
  }

  function mergeStarExportOrigins(existingOrigin, incomingOrigin) {
    if (existingOrigin === AMBIGUOUS_EXPORT || incomingOrigin === AMBIGUOUS_EXPORT) {
      return AMBIGUOUS_EXPORT;
    }
    if (existingOrigin === incomingOrigin) {
      return existingOrigin;
    }
    const existingExt = decodeExternalCandidates(existingOrigin);
    const incomingExt = decodeExternalCandidates(incomingOrigin);
    if (existingExt && incomingExt) {
      const intersection = [];
      for (const cand of existingExt) {
        if (incomingExt.has(cand)) {
          intersection.push(cand);
        }
      }
      return intersection.length > 0 ? encodeExternalCandidates(intersection) : AMBIGUOUS_EXPORT;
    }
    return AMBIGUOUS_EXPORT;
  }

  function externalStarOriginFor(target, importedName) {
    if (!target || importedName === "default") return null;
    const pkgs = externalStarPackages.get(target);
    if (!pkgs || pkgs.size === 0) return null;
    return encodeExternalCandidates([...pkgs].map((pkg) => `${pkg}:${importedName}`));
  }

  function propagateExportsFixedPoint(allowExternalStarFallback) {
    let changed = true;
    while (changed) {
      changed = false;
      for (const [fp, sum] of summaries.entries()) {
        const dst = resolvedExports.get(fp);
        const ownExplicit = explicitExportNames.get(fp);
        const ownExtStars = externalStarPackages.get(fp);

        // Propagate `import { a } from "./target.js"; export { a as b };` to original binding origin
        for (const item of sum.localExportSpecifiers) {
          const impInfo = sum.importedBindings.get(item.local);
          if (!impInfo) continue;
          if (!impInfo.specifier.startsWith(".")) {
            const extOrigin = `external:${impInfo.specifier}:${impInfo.imported}`;
            if (dst.get(item.exported) !== extOrigin) {
              dst.set(item.exported, extOrigin);
              changed = true;
            }
            continue;
          }
          const target = resolveRelativeModulePath(fp, impInfo.specifier, filesSet);
          const targetMap = target ? resolvedExports.get(target) : null;
          if (!targetMap) continue;
          const origin = targetMap.has(impInfo.imported)
            ? targetMap.get(impInfo.imported)
            : (allowExternalStarFallback ? externalStarOriginFor(target, impInfo.imported) : null);
          if (!origin) continue;
          if (dst.get(item.exported) !== origin) {
            dst.set(item.exported, origin);
            changed = true;
          }
        }

        // Propagate named re-exports (`export { a as b } from "./target.js"`) with explicit precedence
        for (const reExp of sum.reExports) {
          if (!reExp.specifier.startsWith(".")) {
            for (const item of reExp.items) {
              const extOrigin = `external:${reExp.specifier}:${item.imported}`;
              if (dst.get(item.exported) !== extOrigin) {
                dst.set(item.exported, extOrigin);
                changed = true;
              }
            }
            continue;
          }
          const target = resolveRelativeModulePath(fp, reExp.specifier, filesSet);
          const targetMap = target ? resolvedExports.get(target) : null;
          if (!targetMap) continue;
          for (const item of reExp.items) {
            const origin = targetMap.has(item.imported)
              ? targetMap.get(item.imported)
              : (allowExternalStarFallback ? externalStarOriginFor(target, item.imported) : null);
            if (!origin) continue;
            if (dst.get(item.exported) !== origin) {
              dst.set(item.exported, origin);
              changed = true;
            }
          }
        }

        // Propagate `export * from "./target.js"` (non-default, subordinate to explicit exports)
        for (const star of sum.exportAllFrom) {
          if (!star.specifier.startsWith(".")) continue;
          const target = resolveRelativeModulePath(fp, star.specifier, filesSet);
          const targetExtStars = target ? externalStarPackages.get(target) : null;
          if (targetExtStars && ownExtStars) {
            for (const pkg of targetExtStars) {
              if (!ownExtStars.has(pkg)) {
                ownExtStars.add(pkg);
                changed = true;
              }
            }
          }
          const targetMap = target ? resolvedExports.get(target) : null;
          if (!targetMap) continue;
          for (const [expName, incomingOrigin] of targetMap.entries()) {
            if (expName === "default" || ownExplicit.has(expName)) {
              continue;
            }
            if (!dst.has(expName)) {
              dst.set(expName, incomingOrigin);
              changed = true;
            } else {
              const existingOrigin = dst.get(expName);
              const mergedOrigin = mergeStarExportOrigins(existingOrigin, incomingOrigin);
              if (mergedOrigin !== existingOrigin) {
                dst.set(expName, mergedOrigin);
                changed = true;
              }
            }
          }
        }
      }
    }
  }

  // Pass 1 converges all concrete exports and transitive external-star package sets first;
  // Pass 2 then propagates unknown external-star bindings through named/local re-export edges.
  propagateExportsFixedPoint(false);
  propagateExportsFixedPoint(true);

  for (const [filePath, summary] of summaries.entries()) {
    const relFile = repoRelative(repoRoot, filePath);

    for (const imp of summary.imports) {
      if (!imp.specifier.startsWith(".")) continue;
      const target = resolveRelativeModulePath(filePath, imp.specifier, filesSet);
      if (!target) {
        if (!await fileExists(resolve(dirname(filePath), imp.specifier))) {
          violations.push(
            `${relFile}:${imp.line} [unresolved-module] relative import "${imp.specifier}" does not resolve to an existing file`,
          );
        }
        continue;
      }
      const targetExports = resolvedExports.get(target) || new Map();
      const relTarget = repoRelative(repoRoot, target);
      if (imp.defaultLocal && !targetExports.has("default")) {
        violations.push(
          `${relFile}:${imp.line} [missing-default-export] "${imp.specifier}" (${relTarget}) has no default export for "${imp.defaultLocal}"`,
        );
      }
      const targetHasExtStar = (externalStarPackages.get(target)?.size || 0) > 0;
      for (const named of imp.named) {
        if (!targetExports.has(named.imported)) {
          if (!(targetHasExtStar && named.imported !== "default")) {
            violations.push(
              `${relFile}:${named.line} [missing-named-export] "${named.imported}" is not exported by "${imp.specifier}" (${relTarget})`,
            );
          }
        } else if (targetExports.get(named.imported) === AMBIGUOUS_EXPORT) {
          violations.push(
            `${relFile}:${named.line} [ambiguous-star-export] "${named.imported}" is ambiguously star-exported by "${imp.specifier}" (${relTarget})`,
          );
        }
      }
    }

    for (const dyn of summary.dynamicImports) {
      if (!dyn.specifier.startsWith(".")) continue;
      const target = resolveRelativeModulePath(filePath, dyn.specifier, filesSet);
      if (!target && !await fileExists(resolve(dirname(filePath), dyn.specifier))) {
        violations.push(
          `${relFile}:${dyn.line} [unresolved-module] dynamic import("${dyn.specifier}") does not resolve to an existing file`,
        );
      }
    }

    for (const reExp of summary.reExports) {
      if (!reExp.specifier.startsWith(".")) continue;
      const target = resolveRelativeModulePath(filePath, reExp.specifier, filesSet);
      if (!target) {
        if (!await fileExists(resolve(dirname(filePath), reExp.specifier))) {
          violations.push(
            `${relFile}:${reExp.line} [unresolved-module] export from "${reExp.specifier}" does not resolve to an existing file`,
          );
        }
        continue;
      }
      const targetExports = resolvedExports.get(target) || new Map();
      const relTarget = repoRelative(repoRoot, target);
      const reTargetHasExtStar = (externalStarPackages.get(target)?.size || 0) > 0;
      for (const item of reExp.items) {
        if (!targetExports.has(item.imported)) {
          if (!(reTargetHasExtStar && item.imported !== "default")) {
            violations.push(
              `${relFile}:${item.line} [missing-named-export] re-exported "${item.imported}" is not exported by "${reExp.specifier}" (${relTarget})`,
            );
          }
        } else if (targetExports.get(item.imported) === AMBIGUOUS_EXPORT) {
          violations.push(
            `${relFile}:${item.line} [ambiguous-star-export] re-exported "${item.imported}" is ambiguously star-exported by "${reExp.specifier}" (${relTarget})`,
          );
        }
      }
    }

    for (const star of summary.exportAllFrom) {
      if (!star.specifier.startsWith(".")) continue;
      const target = resolveRelativeModulePath(filePath, star.specifier, filesSet);
      if (!target && !await fileExists(resolve(dirname(filePath), star.specifier))) {
        violations.push(
          `${relFile}:${star.line} [unresolved-module] export * from "${star.specifier}" does not resolve to an existing file`,
        );
      }
    }

    for (const item of summary.missingLocalExports) {
      violations.push(
        `${relFile}:${item.line} [missing-local-export-binding] exported symbol "${item.local}" is not declared or imported in ${relFile}`,
      );
    }

    for (const comp of summary.unboundJsxComponents) {
      violations.push(
        `${relFile}:${comp.line} [unbound-jsx-component] JSX component <${comp.name}> is used without being imported or declared in ${relFile}`,
      );
    }

    for (const ref of summary.unboundIdentifiers) {
      violations.push(
        `${relFile}:${ref.line} [unbound-module-symbol] identifier "${ref.name}" is referenced without being imported or declared in its lexical scope in ${relFile}`,
      );
    }
  }

  return violations;
}

export async function auditViewerSoftLineRatchet({
  repoRoot,
  auditedFiles,
  softLimit = VIEWER_SOFT_LINE_LIMIT,
  baseRef = process.env.OASIS7_PRODUCT_DOC_BASE || "",
  headRef = process.env.OASIS7_PRODUCT_DOC_HEAD || "",
}) {
  if (!baseRef || !headRef) {
    return [];
  }
  let mergeBase = "";
  try {
    mergeBase = execFileSync("git", ["-C", repoRoot, "merge-base", baseRef, headRef], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  } catch {
    return [];
  }
  if (!mergeBase) {
    return [];
  }

  const auditedByRel = new Map();
  for (const fullPath of auditedFiles) {
    auditedByRel.set(repoRelative(repoRoot, fullPath), fullPath);
  }

  let rawStatus;
  try {
    rawStatus = execFileSync(
      "git",
      ["-C", repoRoot, "-c", "core.quotePath=false", "diff", "--name-status", "-M", "-z", mergeBase],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
  } catch {
    return [];
  }

  const fields = rawStatus.toString("utf8").split("\0").filter(Boolean);
  const violations = [];
  let idx = 0;
  while (idx < fields.length) {
    const status = fields[idx];
    idx += 1;
    let oldRel;
    let newRel;
    if (status.startsWith("R") || status.startsWith("C")) {
      oldRel = fields[idx];
      newRel = fields[idx + 1];
      idx += 2;
    } else {
      oldRel = fields[idx];
      newRel = oldRel;
      idx += 1;
    }
    if (!newRel || status.startsWith("D") || !auditedByRel.has(newRel)) {
      continue;
    }
    const fullPath = auditedByRel.get(newRel);
    if (!await fileExists(fullPath)) {
      continue;
    }
    const currLines = countLines(await readFile(fullPath, "utf8"));
    let baseLines = 0;
    if (!status.startsWith("A") && oldRel) {
      try {
        const baseText = execFileSync("git", ["-C", repoRoot, "cat-file", "-p", `${mergeBase}:${oldRel}`], {
          encoding: "utf8",
          stdio: ["ignore", "pipe", "ignore"],
        });
        baseLines = countLines(baseText);
      } catch {
        baseLines = 0;
      }
    }

    if (baseLines <= softLimit && currLines > softLimit) {
      violations.push(
        `${newRel} [soft-limit-crossed] crossed ${softLimit}-line soft ceiling (${baseLines} -> ${currLines} lines); split into cohesive <= ${softLimit}-line modules`,
      );
    } else if (baseLines > softLimit && currLines > baseLines) {
      violations.push(
        `${newRel} [soft-ratchet-growth] grew above legacy >${softLimit}-line ratchet (${baseLines} -> ${currLines} lines); split or trim before adding lines`,
      );
    }
  }

  return violations;
}
