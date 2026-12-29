import { readFile, readdir } from "node:fs/promises";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HTML_VOID_TAGS = new Set([
  "area", "base", "br", "col", "embed", "hr", "img",
  "input", "link", "meta", "param", "source", "track", "wbr",
]);

const EXPR_PRECEDING_KEYWORDS = new Set([
  "return", "throw", "case", "else", "yield", "await",
  "void", "typeof", "delete", "in", "of",
]);

export function buildLineStarts(content) {
  const starts = [0];
  for (let idx = 0; idx < content.length; idx += 1) {
    if (content.charCodeAt(idx) === 10) starts.push(idx + 1);
  }
  return starts;
}

export function lineNumberAt(lineStarts, offset) {
  let low = 0;
  let high = lineStarts.length - 1;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (lineStarts[mid] <= offset) low = mid + 1;
    else high = mid - 1;
  }
  return Math.max(1, high + 1);
}

function isIdentStart(ch) {
  return Boolean(ch) && /[A-Za-z_$]/.test(ch);
}

function isIdentChar(ch) {
  return Boolean(ch) && /[A-Za-z0-9_$]/.test(ch);
}

function isJsxTagNameChar(ch) {
  return Boolean(ch) && /[A-Za-z0-9_$.-]/.test(ch);
}

function isJsxAttrNameChar(ch) {
  return Boolean(ch) && /[A-Za-z0-9_$:-]/.test(ch);
}

function scanSingleLineQuotedString(source, startIdx, endLimit = source.length) {
  const quote = source[startIdx];
  let idx = startIdx + 1;
  let value = "";
  while (idx < endLimit) {
    const ch = source[idx];
    if (ch === "\\") {
      value += source.slice(idx, Math.min(endLimit, idx + 2));
      idx = Math.min(endLimit, idx + 2);
      continue;
    }
    if (ch === "\n" || ch === "\r") {
      return { value, contentEnd: idx, nextIdx: idx, closed: false };
    }
    if (ch === quote) {
      return { value, contentEnd: idx, nextIdx: idx + 1, closed: true };
    }
    value += ch;
    idx += 1;
  }
  return { value, contentEnd: endLimit, nextIdx: endLimit, closed: false };
}

function scanJsxQuotedAttrString(source, startIdx, endLimit = source.length) {
  const quote = source[startIdx];
  let idx = startIdx + 1;
  while (idx < endLimit) {
    const ch = source[idx];
    if (ch === "\\") {
      idx = Math.min(endLimit, idx + 2);
      continue;
    }
    if (ch === quote) {
      return { value: source.slice(startIdx + 1, idx), nextIdx: idx + 1 };
    }
    idx += 1;
  }
  return null;
}

function skipWsAndComments(source, startIdx, endLimit = source.length) {
  let idx = startIdx;
  while (idx < endLimit) {
    const ch = source[idx];
    const next = source[idx + 1];
    if (/\s/.test(ch)) {
      idx += 1;
    } else if (ch === "/" && next === "/") {
      idx += 2;
      while (idx < endLimit && source[idx] !== "\n") idx += 1;
    } else if (ch === "/" && next === "*") {
      idx += 2;
      while (idx < endLimit && !(source[idx] === "*" && source[idx + 1] === "/")) idx += 1;
      idx = Math.min(endLimit, idx + 2);
    } else {
      break;
    }
  }
  return idx;
}

function tokenAllowsExpressionStart(prevToken) {
  if (!prevToken) return true;
  if (prevToken.kind === "punct") {
    return prevToken.value !== "++" && prevToken.value !== "--";
  }
  if (prevToken.kind === "ident") {
    return EXPR_PRECEDING_KEYWORDS.has(prevToken.value);
  }
  return false;
}

function tryMatchRegexLiteral(source, slashIdx, endLimit, prevToken) {
  if (!tokenAllowsExpressionStart(prevToken)) return -1;
  if (source[slashIdx + 1] === "/" || source[slashIdx + 1] === "*") return -1;
  let idx = slashIdx + 1;
  let inCharClass = false;
  while (idx < endLimit) {
    const ch = source[idx];
    if (ch === "\n" || ch === "\r") return -1;
    if (ch === "\\") {
      idx += 2;
      continue;
    }
    if (ch === "[") inCharClass = true;
    else if (ch === "]" && inCharClass) inCharClass = false;
    else if (ch === "/" && !inCharClass) {
      const bodyEnd = idx;
      idx += 1;
      while (idx < endLimit && /[A-Za-z]/.test(source[idx])) idx += 1;
      return { bodyEnd, nextIdx: idx };
    }
    idx += 1;
  }
  return -1;
}

function findMatchingJsBrace(source, openBraceIdx, endLimit) {
  let idx = openBraceIdx + 1;
  let depth = 1;
  let prevToken = { kind: "punct", value: "{" };

  function walkBalanced(fromIdx, limitIdx, stopOnBrace) {
    let i = fromIdx;
    let localDepth = 0;
    let tok = prevToken;
    while (i < limitIdx) {
      const ch = source[i];
      const next = source[i + 1];
      if (/\s/.test(ch)) {
        i += 1;
        continue;
      }
      if (ch === "/" && next === "/") {
        i += 2;
        while (i < limitIdx && source[i] !== "\n") i += 1;
        continue;
      }
      if (ch === "/" && next === "*") {
        i += 2;
        while (i < limitIdx && !(source[i] === "*" && source[i + 1] === "/")) i += 1;
        i = Math.min(limitIdx, i + 2);
        continue;
      }
      if (ch === "'" || ch === '"') {
        i = scanSingleLineQuotedString(source, i, limitIdx).nextIdx;
        tok = { kind: "lit", value: '""' };
        continue;
      }
      if (ch === "`") {
        i += 1;
        while (i < limitIdx) {
          if (source[i] === "\\") {
            i += 2;
            continue;
          }
          if (source[i] === "`") {
            i += 1;
            break;
          }
          if (source[i] === "$" && source[i + 1] === "{") {
            const subEnd = walkBalanced(i + 2, limitIdx, true);
            if (subEnd < 0) return -1;
            i = subEnd;
            continue;
          }
          i += 1;
        }
        tok = { kind: "lit", value: "``" };
        continue;
      }
      if (ch === "<" && tokenAllowsExpressionStart(tok)) {
        const jsxEnd = skipBalancedJsxElement(i, limitIdx);
        if (jsxEnd > i) {
          i = jsxEnd;
          tok = { kind: "lit", value: "<jsx>" };
          continue;
        }
      }
      if (ch === "/") {
        const rx = tryMatchRegexLiteral(source, i, limitIdx, tok);
        if (rx !== -1) {
          i = rx.nextIdx;
          tok = { kind: "lit", value: "//" };
          continue;
        }
      }
      if (ch === "{") {
        localDepth += 1;
        tok = { kind: "punct", value: "{" };
        i += 1;
        continue;
      }
      if (ch === "}") {
        if (stopOnBrace && localDepth === 0) return i + 1;
        localDepth = Math.max(0, localDepth - 1);
        tok = { kind: "close", value: "}" };
        i += 1;
        continue;
      }
      if (ch === ")" || ch === "]") {
        tok = { kind: "close", value: ch };
        i += 1;
        continue;
      }
      if (isIdentStart(ch)) {
        const s = i;
        i += 1;
        while (i < limitIdx && isIdentChar(source[i])) i += 1;
        tok = { kind: "ident", value: source.slice(s, i) };
        continue;
      }
      if (/[0-9]/.test(ch)) {
        i += 1;
        while (i < limitIdx && /[0-9A-Za-z_.]/.test(source[i])) i += 1;
        tok = { kind: "lit", value: "0" };
        continue;
      }
      if ((ch === "+" || ch === "-") && source[i + 1] === ch) {
        tok = { kind: "punct", value: ch + ch };
        i += 2;
        continue;
      }
      tok = { kind: "punct", value: ch };
      i += 1;
    }
    return stopOnBrace ? -1 : i;
  }

  function skipBalancedJsxElement(ltIdx, limitIdx) {
    const open = tryParseJsxOpeningTag(source, ltIdx, limitIdx);
    if (!open) return -1;
    if (open.selfClosing) return open.endIdx;
    let i = open.endIdx;
    const stack = [open.tagName];
    while (i < limitIdx && stack.length > 0) {
      const ch = source[i];
      if (ch === "{") {
        const bEnd = walkBalanced(i + 1, limitIdx, true);
        if (bEnd < 0) return -1;
        i = bEnd;
        continue;
      }
      if (ch === "<") {
        const close = tryParseJsxClosingTag(source, i, limitIdx);
        if (close) {
          for (let s = stack.length - 1; s >= 0; s -= 1) {
            if (stack[s] === close.tagName) {
              stack.splice(s);
              break;
            }
          }
          i = close.endIdx;
          continue;
        }
        const childOpen = tryParseJsxOpeningTag(source, i, limitIdx);
        if (childOpen) {
          if (!childOpen.selfClosing) stack.push(childOpen.tagName);
          i = childOpen.endIdx;
          continue;
        }
      }
      i += 1;
    }
    return stack.length === 0 ? i : -1;
  }

  void depth;
  return walkBalanced(idx, endLimit, true);
}

function tryParseJsxOpeningTag(source, ltIdx, endLimit = source.length) {
  if (source[ltIdx] !== "<") return null;
  if (source[ltIdx + 1] === ">") {
    return { tagName: "", selfClosing: false, endIdx: ltIdx + 2, attributes: [] };
  }
  if (!isIdentStart(source[ltIdx + 1])) return null;
  let idx = ltIdx + 1;
  while (idx < endLimit && isJsxTagNameChar(source[idx])) idx += 1;
  const tagName = source.slice(ltIdx + 1, idx);
  const attributes = [];

  while (idx < endLimit) {
    idx = skipWsAndComments(source, idx, endLimit);
    if (idx >= endLimit) return null;
    if (source[idx] === ">") {
      return { tagName, selfClosing: HTML_VOID_TAGS.has(tagName), endIdx: idx + 1, attributes };
    }
    if (source[idx] === "/" && source[idx + 1] === ">") {
      return { tagName, selfClosing: true, endIdx: idx + 2, attributes };
    }
    if (source[idx] === "{") {
      const spreadProbe = skipWsAndComments(source, idx + 1, endLimit);
      if (source.slice(spreadProbe, spreadProbe + 3) !== "...") return null;
      const braceEnd = findMatchingJsBrace(source, idx, endLimit);
      if (braceEnd < 0) return null;
      attributes.push({
        kind: "spread",
        exprSource: source.slice(idx + 1, braceEnd - 1),
        exprOffset: idx + 1,
        exprEnd: braceEnd - 1,
        offset: idx,
      });
      idx = braceEnd;
      continue;
    }
    if (!isIdentStart(source[idx])) return null;
    const nameStart = idx;
    idx += 1;
    while (idx < endLimit && isJsxAttrNameChar(source[idx])) idx += 1;
    const name = source.slice(nameStart, idx);
    const afterName = skipWsAndComments(source, idx, endLimit);
    if (source[afterName] !== "=") {
      attributes.push({ kind: "boolean", name, offset: nameStart });
      idx = afterName;
      continue;
    }
    const valStart = skipWsAndComments(source, afterName + 1, endLimit);
    if (valStart >= endLimit) return null;
    const vch = source[valStart];
    if (vch === '"' || vch === "'") {
      const lit = scanJsxQuotedAttrString(source, valStart, endLimit);
      if (!lit) return null;
      attributes.push({ kind: "string", name, value: lit.value, offset: nameStart });
      idx = lit.nextIdx;
      continue;
    }
    if (vch === "{") {
      const braceEnd = findMatchingJsBrace(source, valStart, endLimit);
      if (braceEnd < 0) return null;
      attributes.push({
        kind: "expression",
        name,
        exprSource: source.slice(valStart + 1, braceEnd - 1),
        exprOffset: valStart + 1,
        exprEnd: braceEnd - 1,
        offset: nameStart,
      });
      idx = braceEnd;
      continue;
    }
    return null;
  }
  return null;
}

function tryParseJsxClosingTag(source, ltIdx, endLimit = source.length) {
  if (source[ltIdx] !== "<" || source[ltIdx + 1] !== "/") return null;
  let idx = ltIdx + 2;
  if (source[idx] === ">") return { tagName: "", endIdx: idx + 1 };
  if (!isIdentStart(source[idx])) return null;
  const nameStart = idx;
  while (idx < endLimit && isJsxTagNameChar(source[idx])) idx += 1;
  const tagName = source.slice(nameStart, idx);
  idx = skipWsAndComments(source, idx, endLimit);
  if (source[idx] !== ">") return null;
  return { tagName, endIdx: idx + 1 };
}

function readStaticModuleLiteral(source, quoteIdx, endLimit) {
  const q = source[quoteIdx];
  if (q !== "'" && q !== '"' && q !== "`") return null;
  if (q === "`") {
    let idx = quoteIdx + 1;
    let raw = "";
    while (idx < endLimit) {
      if (source[idx] === "\\") {
        raw += source.slice(idx, idx + 2);
        idx += 2;
        continue;
      }
      if (source[idx] === "$" && source[idx + 1] === "{") return null;
      if (source[idx] === "`") return { value: raw, nextIdx: idx + 1 };
      raw += source[idx];
      idx += 1;
    }
    return null;
  }
  const parsed = scanSingleLineQuotedString(source, quoteIdx, endLimit);
  return parsed.closed ? { value: parsed.value, nextIdx: parsed.nextIdx } : null;
}

function tryExtractModuleSpecifierAt(source, keywordIdx, keyword, endLimit) {
  let idx = skipWsAndComments(source, keywordIdx + keyword.length, endLimit);
  if (idx >= endLimit) return null;
  if (keyword === "import") {
    if (source[idx] === "(") {
      const argIdx = skipWsAndComments(source, idx + 1, endLimit);
      const lit = readStaticModuleLiteral(source, argIdx, endLimit);
      return lit ? { specifier: lit.value, offset: keywordIdx, kind: "dynamic-import" } : null;
    }
    if (source[idx] === "'" || source[idx] === '"') {
      const lit = readStaticModuleLiteral(source, idx, endLimit);
      return lit ? { specifier: lit.value, offset: keywordIdx, kind: "side-effect-import" } : null;
    }
  } else if (keyword === "export") {
    const nextCh = source[idx];
    if (nextCh !== "{" && nextCh !== "*") return null;
  }

  let braceDepth = 0;
  while (idx < endLimit) {
    idx = skipWsAndComments(source, idx, endLimit);
    if (idx >= endLimit) break;
    const ch = source[idx];
    if (ch === "{") {
      braceDepth += 1;
      idx += 1;
      continue;
    }
    if (ch === "}") {
      braceDepth = Math.max(0, braceDepth - 1);
      idx += 1;
      continue;
    }
    if (braceDepth === 0 && (ch === ";" || ch === "=")) return null;
    if (
      braceDepth === 0
      && source.slice(idx, idx + 4) === "from"
      && !isIdentChar(source[idx - 1])
      && !isIdentChar(source[idx + 4])
    ) {
      const specIdx = skipWsAndComments(source, idx + 4, endLimit);
      const lit = readStaticModuleLiteral(source, specIdx, endLimit);
      return lit ? { specifier: lit.value, offset: keywordIdx, kind: `${keyword}-from` } : null;
    }
    idx += 1;
  }
  return null;
}

/**
 * Single-pass JSX-aware forward scanner shared by layer-boundary and A11y gates.
 * - Blanks comments, regex bodies, string contents, static template text, JSX tag
 *   shells, and raw JSX text children while preserving exact byte offsets & newlines.
 * - Extracts all static/dynamic `import` and `export ... from` module specifiers.
 * - Invokes `onOpenTag(tag, openOffset, ancestorButtons)` for every JSX opening tag.
 */
export function scanJsxAndCode(source, { onOpenTag } = {}) {
  const chars = Array.from(source);
  const lineStarts = buildLineStarts(source);
  const moduleSpecifiers = [];

  function blankRange(start, end) {
    for (let i = start; i < end; i += 1) {
      if (chars[i] !== "\n" && chars[i] !== "\r") chars[i] = " ";
    }
  }

  function processJsxElement(ltIdx, endLimit, inheritedButtons) {
    const openTag = tryParseJsxOpeningTag(source, ltIdx, endLimit);
    if (!openTag || openTag.endIdx > endLimit) return -1;

    if (onOpenTag) onOpenTag(openTag, ltIdx, inheritedButtons, lineStarts);

    const selfButtonEntry = openTag.tagName === "button"
      ? { tagName: "button", isButton: true, line: lineNumberAt(lineStarts, ltIdx) }
      : null;

    let cursor = ltIdx;
    for (const attr of openTag.attributes) {
      if (attr.kind === "expression" || attr.kind === "spread") {
        blankRange(cursor, attr.exprOffset);
        const attrButtons = selfButtonEntry && attr.name === "children"
          ? [...inheritedButtons, selfButtonEntry]
          : inheritedButtons;
        scanJsRegion(attr.exprOffset, attr.exprEnd, false, attrButtons);
        cursor = attr.exprEnd;
      }
    }
    blankRange(cursor, openTag.endIdx);

    if (openTag.selfClosing) return openTag.endIdx;

    const childButtons = selfButtonEntry
      ? [...inheritedButtons, selfButtonEntry]
      : inheritedButtons;
    return scanJsxChildren(openTag.endIdx, endLimit, openTag.tagName, childButtons);
  }

  function scanJsxChildren(startIdx, endLimit, parentTagName, activeButtons) {
    let idx = startIdx;
    while (idx < endLimit) {
      const ch = source[idx];
      if (ch === "{") {
        chars[idx] = " ";
        const afterBrace = scanJsRegion(idx + 1, endLimit, true, activeButtons);
        if (afterBrace > 0 && afterBrace <= endLimit) {
          chars[afterBrace - 1] = " ";
          idx = afterBrace;
          continue;
        }
        return endLimit;
      }
      if (ch === "<") {
        const closeTag = tryParseJsxClosingTag(source, idx, endLimit);
        if (closeTag && closeTag.endIdx <= endLimit) {
          blankRange(idx, closeTag.endIdx);
          if (closeTag.tagName === parentTagName) return closeTag.endIdx;
          idx = closeTag.endIdx;
          continue;
        }
        const afterChild = processJsxElement(idx, endLimit, activeButtons);
        if (afterChild > idx) {
          idx = afterChild;
          continue;
        }
      }
      if (ch !== "\n" && ch !== "\r") chars[idx] = " ";
      idx += 1;
    }
    return endLimit;
  }

  function scanJsRegion(startIdx, endLimit, stopOnClosingBrace, activeButtons) {
    let idx = startIdx;
    let braceDepth = 0;
    let prevToken = { kind: "punct", value: "(" };

    while (idx < endLimit) {
      const ch = source[idx];
      const next = source[idx + 1];

      if (/\s/.test(ch)) {
        idx += 1;
        continue;
      }
      if (ch === "/" && next === "/") {
        const s = idx;
        idx += 2;
        while (idx < endLimit && source[idx] !== "\n") idx += 1;
        blankRange(s, idx);
        continue;
      }
      if (ch === "/" && next === "*") {
        const s = idx;
        idx += 2;
        while (idx < endLimit && !(source[idx] === "*" && source[idx + 1] === "/")) idx += 1;
        idx = Math.min(endLimit, idx + 2);
        blankRange(s, idx);
        continue;
      }
      if (ch === "'" || ch === '"') {
        const str = scanSingleLineQuotedString(source, idx, endLimit);
        blankRange(idx + 1, str.contentEnd);
        idx = str.nextIdx;
        prevToken = { kind: "lit", value: '""' };
        continue;
      }
      if (ch === "`") {
        idx += 1;
        let chunkStart = idx;
        while (idx < endLimit) {
          if (source[idx] === "\\") {
            idx = Math.min(endLimit, idx + 2);
            continue;
          }
          if (source[idx] === "`") {
            blankRange(chunkStart, idx);
            idx += 1;
            break;
          }
          if (source[idx] === "$" && source[idx + 1] === "{") {
            blankRange(chunkStart, idx);
            idx = scanJsRegion(idx + 2, endLimit, true, activeButtons);
            chunkStart = idx;
            continue;
          }
          idx += 1;
        }
        prevToken = { kind: "lit", value: "``" };
        continue;
      }
      if (ch === "<" && tokenAllowsExpressionStart(prevToken)) {
        const afterJsx = processJsxElement(idx, endLimit, activeButtons);
        if (afterJsx > idx) {
          idx = afterJsx;
          prevToken = { kind: "lit", value: "<jsx>" };
          continue;
        }
      }
      if (ch === "/") {
        const rx = tryMatchRegexLiteral(source, idx, endLimit, prevToken);
        if (rx !== -1) {
          blankRange(idx + 1, rx.bodyEnd);
          idx = rx.nextIdx;
          prevToken = { kind: "lit", value: "//" };
          continue;
        }
      }
      if (ch === "{") {
        braceDepth += 1;
        prevToken = { kind: "punct", value: "{" };
        idx += 1;
        continue;
      }
      if (ch === "}") {
        if (stopOnClosingBrace && braceDepth === 0) return idx + 1;
        braceDepth = Math.max(0, braceDepth - 1);
        prevToken = { kind: "close", value: "}" };
        idx += 1;
        continue;
      }
      if (ch === ")" || ch === "]") {
        prevToken = { kind: "close", value: ch };
        idx += 1;
        continue;
      }
      if (isIdentStart(ch)) {
        const wordStart = idx;
        idx += 1;
        while (idx < endLimit && isIdentChar(source[idx])) idx += 1;
        const word = source.slice(wordStart, idx);
        if ((word === "import" || word === "export") && prevToken.value !== ".") {
          const spec = tryExtractModuleSpecifierAt(source, wordStart, word, endLimit);
          if (spec) moduleSpecifiers.push(spec);
        }
        prevToken = { kind: "ident", value: word };
        continue;
      }
      if (/[0-9]/.test(ch)) {
        idx += 1;
        while (idx < endLimit && /[0-9A-Za-z_.]/.test(source[idx])) idx += 1;
        prevToken = { kind: "lit", value: "0" };
        continue;
      }
      if ((ch === "+" || ch === "-") && source[idx + 1] === ch) {
        prevToken = { kind: "punct", value: ch + ch };
        idx += 2;
        continue;
      }
      prevToken = { kind: "punct", value: ch };
      idx += 1;
    }
    return idx;
  }

  scanJsRegion(0, source.length, false, []);
  return { codeOnly: chars.join(""), moduleSpecifiers, lineStarts };
}

function stripOuterParens(expr) {
  let trimmed = expr.trim();
  while (trimmed.startsWith("(") && trimmed.endsWith(")")) {
    let depth = 0;
    let wrapsAll = true;
    for (let i = 0; i < trimmed.length; i += 1) {
      if (trimmed[i] === "(") depth += 1;
      else if (trimmed[i] === ")") {
        depth -= 1;
        if (depth === 0 && i < trimmed.length - 1) {
          wrapsAll = false;
          break;
        }
      }
    }
    if (!wrapsAll) break;
    trimmed = trimmed.slice(1, -1).trim();
  }
  return trimmed;
}

function splitTopLevelTernary(expr) {
  let paren = 0;
  let bracket = 0;
  let brace = 0;
  let qIdx = -1;
  let nested = 0;
  for (let i = 0; i < expr.length; i += 1) {
    const ch = expr[i];
    if (ch === "'" || ch === '"') {
      i = scanSingleLineQuotedString(expr, i).nextIdx - 1;
      continue;
    }
    if (ch === "(") paren += 1;
    else if (ch === ")") paren -= 1;
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket -= 1;
    else if (ch === "{") brace += 1;
    else if (ch === "}") brace -= 1;
    else if (paren === 0 && bracket === 0 && brace === 0) {
      if (ch === "?" && expr[i + 1] !== "." && expr[i + 1] !== "?") {
        if (qIdx === -1) qIdx = i;
        else nested += 1;
      } else if (ch === ":" && qIdx !== -1) {
        if (nested === 0) return [expr.slice(qIdx + 1, i), expr.slice(i + 1)];
        nested -= 1;
      }
    }
  }
  return null;
}

function isGuaranteedNegativeOrNullishTabIndexExpr(rawExpr) {
  const expr = stripOuterParens(rawExpr);
  if (!expr || expr === "undefined" || expr === "null") return true;
  if (/^-\s*[1-9]\d*$/.test(expr) || /^(['"])-\s*[1-9]\d*\1$/.test(expr)) return true;
  const branches = splitTopLevelTernary(expr);
  return branches
    ? isGuaranteedNegativeOrNullishTabIndexExpr(branches[0])
      && isGuaranteedNegativeOrNullishTabIndexExpr(branches[1])
    : false;
}

function attributeProducesInteractiveRole(attr) {
  if (!attr || attr.name.toLowerCase() !== "role") return null;
  if (attr.kind === "string") {
    const tokens = attr.value.trim().toLowerCase().split(/\s+/);
    return tokens.find((token) => token === "button" || token === "link") || null;
  }
  if (attr.kind === "expression") {
    const match = attr.exprSource.match(/(['"`])\s*(button|link)\s*\1/i);
    return match ? match[2].toLowerCase() : null;
  }
  return null;
}

function attributeHasNonNegativeTabIndex(attr) {
  if (!attr || attr.name?.toLowerCase() !== "tabindex") return false;
  if (attr.kind === "boolean") return true;
  if (attr.kind === "string") {
    const trimmed = attr.value.trim();
    if (!trimmed) return false;
    return !/^-\s*[1-9]\d*$/.test(trimmed);
  }
  if (attr.kind === "expression") {
    return !isGuaranteedNegativeOrNullishTabIndexExpr(attr.exprSource);
  }
  return false;
}

function normalizeProgressValueToken(attr) {
  if (!attr) return "";
  if (attr.kind === "string") return attr.value.trim();
  if (attr.kind === "expression") {
    const stripped = stripOuterParens(attr.exprSource).replace(/\s+/g, "");
    const strMatch = stripped.match(/^(['"])(.*)\1$/);
    return strMatch ? strMatch[2].trim() : stripped;
  }
  return "";
}

export function auditViewerA11ySourceText(relPath, source) {
  const violations = [];
  scanJsxAndCode(source, {
    onOpenTag(tag, openOffset, ancestorButtons, lineStarts) {
      const record = (offset, code, message) => {
        violations.push(`${relPath}:${lineNumberAt(lineStarts, offset)} [${code}] ${message}`);
      };
      if (ancestorButtons.length > 0) {
        const outerButton = ancestorButtons[ancestorButtons.length - 1];
        if (tag.tagName === "button") {
          record(
            openOffset,
            "nested-button-control",
            `<button> inside <button> (opened at line ${outerButton.line}) violates HTML5 interactive content & focus tree rules`,
          );
        }
        for (const attr of tag.attributes) {
          const interactiveRole = attributeProducesInteractiveRole(attr);
          if (interactiveRole) {
            record(
              attr.offset,
              "nested-interactive-role",
              `<${tag.tagName || "fragment"}> with role="${interactiveRole}" inside <button> (opened at line ${outerButton.line}) creates nested interactive controls`,
            );
          }
          if (attributeHasNonNegativeTabIndex(attr)) {
            record(
              attr.offset,
              "nested-focusable-tabindex",
              `<${tag.tagName || "fragment"}> with non-negative ${attr.name} inside <button> (opened at line ${outerButton.line}) traps keyboard tab order`,
            );
          }
        }
      }
      if (tag.tagName === "progress") {
        const maxAttr = tag.attributes.find((attr) => attr.name === "max");
        const valueAttr = tag.attributes.find((attr) => attr.name === "value");
        const ariaValueNowAttr = tag.attributes.find((attr) => attr.name === "aria-valuenow");
        if (maxAttr && valueAttr && ariaValueNowAttr) {
          const normValue = normalizeProgressValueToken(valueAttr);
          const normAria = normalizeProgressValueToken(ariaValueNowAttr);
          const ariaMaxAttr = tag.attributes.find((attr) => attr.name === "aria-valuemax");
          const normMax = normalizeProgressValueToken(maxAttr);
          const normAriaMax = ariaMaxAttr ? normalizeProgressValueToken(ariaMaxAttr) : normMax;
          if (normValue !== normAria || normMax !== normAriaMax) {
            record(
              ariaValueNowAttr.offset,
              "conflicting-progress-aria-valuenow",
              `<progress> defines max/value alongside conflicting aria-valuenow (${normAria} vs value ${normValue} under max ${normMax}); rely on native <progress> value/max semantics`,
            );
          }
        }
      }
    },
  });
  return violations;
}

async function listJsxFiles(dirPath) {
  const entries = await readdir(dirPath, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const entryPath = join(dirPath, entry.name);
    if (entry.isDirectory()) files.push(...await listJsxFiles(entryPath));
    else if (entry.isFile() && entry.name.endsWith(".jsx")) files.push(entryPath);
  }
  return files.sort();
}

export async function auditViewerA11yDirectory(sourceDir, repoRoot) {
  const files = await listJsxFiles(sourceDir);
  const violations = [];
  for (const filePath of files) {
    const relPath = relative(repoRoot, filePath).replaceAll("\\", "/");
    violations.push(...auditViewerA11ySourceText(relPath, await readFile(filePath, "utf8")));
  }
  return violations;
}

const isDirectCli = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectCli) {
  const viewerRoot = resolve(new URL("..", import.meta.url).pathname);
  const repoRoot = resolve(viewerRoot, "..", "..");
  const violations = await auditViewerA11yDirectory(resolve(viewerRoot, "software_safe_src"), repoRoot);
  if (violations.length > 0) {
    console.error("viewer a11y contract audit failed:");
    for (const violation of violations) console.error(`- ${violation}`);
    process.exit(1);
  }
  console.log("viewer a11y contract audit passed");
}
