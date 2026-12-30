import { readFile, readdir } from "node:fs/promises";
import { basename, dirname, join, relative } from "node:path";

const CJK_CHAR_RE = /[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/u;
const PSEUDO_PLURAL_RE = /\b[A-Za-z]{2,}\(s\)(?!\w)/;
const NATURAL_LANG_CHAR_RE = /[A-Za-z\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/u;

const BANNED_ZH_JARGON_PATTERNS = [
  { id: "committed-jargon", pattern: /\bcommitted\s*(?:快照|状态|结果|世界|step|world)/i },
  { id: "lane-jargon", pattern: /单独\s*lane\b/i },
  { id: "defer-claim-jargon", pattern: /暂缓\s*claim\b/i },
  { id: "claim-readable-jargon", pattern: /\bclaim\s*条件可读/i },
  { id: "agent-chat-jargon", pattern: /\b(?:LLM|Agent)\s+chat\b/ },
  { id: "blocker-taxonomy-jargon", pattern: /\bblocker\s+taxonomy\b/i },
  { id: "server-hello-jargon", pattern: /等待服务器\s*hello\b/i },
  { id: "player-session-jargon", pattern: /玩家\s*session\b/i },
  { id: "ephemeral-key-jargon", pattern: /临时玩家\s*key\b/i },
  { id: "starter-agent-jargon", pattern: /\bstarter\s+Agent\b/i },
  { id: "starter-claim-jargon", pattern: /\bstarter\s+claim\b/i },
  { id: "claim-choice-jargon", pattern: /\bClaim-Agent\s+Choice\b/i },
  { id: "targets-lock-jargon", pattern: /从\s*Targets\s*锁定/ },
  { id: "prompt-version-jargon", pattern: /当前生效\s*prompt\s*版本/i },
  { id: "claimer-jargon", pattern: /可作为\s*claimer\b/i },
  { id: "canonical-slot1-quote-jargon", pattern: /\bcanonical\s+slot-1\s+quote\b/i },
  { id: "agent-claim-data-jargon", pattern: /\bAgent\s+claim\s*数据/i },
  { id: "retry-renderer-jargon", pattern: /重试\s*Renderer\b/i },
  { id: "renderer-diagnostics-jargon", pattern: /\bRenderer\s*诊断/i },
  { id: "rust-bridge-deriving-jargon", pattern: /\bRust\s+bridge\s*正在/i },
  { id: "canonical-player-gameplay-jargon", pattern: /\bcanonical\s+player_gameplay\b/i },
  { id: "mixed-leverage-jargon", pattern: /(?:反刷|新)\s*leverage\b|\bleverage\s*类型/i },
  { id: "anti-grind-truth-jargon", pattern: /\banti-grind\s+truth\b/i },
  { id: "grind-only-risk-jargon", pattern: /\bgrind_only\s*风险/i },
];

const BILINGUAL_HELPERS = new Set(["tr", "localeText", "pickCopy", "text", "t"]);
const BARE_TO_LOCALE_METHODS = new Set(["toLocaleString", "toLocaleDateString", "toLocaleTimeString"]);

function buildLineStarts(content) {
  const starts = [0];
  for (let idx = 0; idx < content.length; idx += 1) {
    if (content.charCodeAt(idx) === 10) {
      starts.push(idx + 1);
    }
  }
  return starts;
}

function lineNumberAt(lineStarts, offset) {
  let low = 0;
  let high = lineStarts.length - 1;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (lineStarts[mid] <= offset) {
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return Math.max(1, high + 1);
}

function isAllowedAtLine(lines, lineNumber) {
  const current = lines[lineNumber - 1] || "";
  const previous = lineNumber >= 2 ? (lines[lineNumber - 2] || "") : "";
  return current.includes("i18n-audit-allow") || previous.includes("i18n-audit-allow");
}

function isIdentChar(ch) {
  return Boolean(ch) && /[A-Za-z0-9_$]/.test(ch);
}

function trySkipRegexLiteral(source, slashIdx) {
  if (slashIdx > 0 && source[slashIdx - 1] === "<") {
    return -1;
  }
  let prevIdx = slashIdx - 1;
  while (prevIdx >= 0 && /\s/.test(source[prevIdx])) {
    prevIdx -= 1;
  }
  if (prevIdx >= 0) {
    const prevCh = source[prevIdx];
    if (/[A-Za-z0-9_$)\]"'`]/.test(prevCh)) {
      let wordStart = prevIdx;
      while (wordStart > 0 && isIdentChar(source[wordStart - 1])) {
        wordStart -= 1;
      }
      const prevWord = source.slice(wordStart, prevIdx + 1);
      if (!["return", "throw", "case", "typeof", "void", "delete", "in", "of", "yield", "await"].includes(prevWord)) {
        return -1;
      }
    }
  }
  let idx = slashIdx + 1;
  let inCharClass = false;
  while (idx < source.length) {
    const ch = source[idx];
    if (ch === "\n" || ch === "\r") {
      return -1;
    }
    if (ch === "\\") {
      idx += 2;
      continue;
    }
    if (ch === "[") {
      inCharClass = true;
      idx += 1;
      continue;
    }
    if (ch === "]" && inCharClass) {
      inCharClass = false;
      idx += 1;
      continue;
    }
    if (ch === "/" && !inCharClass) {
      idx += 1;
      while (idx < source.length && /[A-Za-z]/.test(source[idx])) {
        idx += 1;
      }
      return idx;
    }
    idx += 1;
  }
  return -1;
}

function skipQuotedString(source, startIdx) {
  const quote = source[startIdx];
  let idx = startIdx + 1;
  while (idx < source.length) {
    const ch = source[idx];
    if (ch === "\\") {
      idx += 2;
      continue;
    }
    if (ch === quote) {
      return idx + 1;
    }
    idx += 1;
  }
  return source.length;
}

function skipTemplateExpression(source, braceOpenIdx) {
  let idx = braceOpenIdx + 1;
  let depth = 1;
  while (idx < source.length && depth > 0) {
    const ch = source[idx];
    const next = source[idx + 1];
    if (ch === "/" && next === "/") {
      idx += 2;
      while (idx < source.length && source[idx] !== "\n") {
        idx += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      idx += 2;
      while (idx < source.length && !(source[idx] === "*" && source[idx + 1] === "/")) {
        idx += 1;
      }
      idx = Math.min(source.length, idx + 2);
      continue;
    }
    if (ch === "'" || ch === '"') {
      idx = skipQuotedString(source, idx);
      continue;
    }
    if (ch === "`") {
      idx = skipTemplateLiteral(source, idx);
      continue;
    }
    if (ch === "/") {
      const regexEnd = trySkipRegexLiteral(source, idx);
      if (regexEnd > idx) {
        idx = regexEnd;
        continue;
      }
    }
    if (ch === "{") {
      depth += 1;
    } else if (ch === "}") {
      depth -= 1;
      if (depth === 0) {
        return idx + 1;
      }
    }
    idx += 1;
  }
  return source.length;
}

function skipTemplateLiteral(source, startIdx) {
  let idx = startIdx + 1;
  while (idx < source.length) {
    const ch = source[idx];
    if (ch === "\\") {
      idx += 2;
      continue;
    }
    if (ch === "`") {
      return idx + 1;
    }
    if (ch === "$" && source[idx + 1] === "{") {
      idx = skipTemplateExpression(source, idx + 1);
      continue;
    }
    idx += 1;
  }
  return source.length;
}

function parseCallArguments(source, openParenIdx) {
  const args = [];
  let idx = openParenIdx + 1;
  let argStart = idx;
  let parenDepth = 0;
  let bracketDepth = 0;
  let braceDepth = 0;

  while (idx < source.length) {
    const ch = source[idx];
    const next = source[idx + 1];
    if (ch === "/" && next === "/") {
      idx += 2;
      while (idx < source.length && source[idx] !== "\n") {
        idx += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      idx += 2;
      while (idx < source.length && !(source[idx] === "*" && source[idx + 1] === "/")) {
        idx += 1;
      }
      idx = Math.min(source.length, idx + 2);
      continue;
    }
    if (ch === "'" || ch === '"') {
      idx = skipQuotedString(source, idx);
      continue;
    }
    if (ch === "`") {
      idx = skipTemplateLiteral(source, idx);
      continue;
    }
    if (ch === "/") {
      const regexEnd = trySkipRegexLiteral(source, idx);
      if (regexEnd > idx) {
        idx = regexEnd;
        continue;
      }
    }
    if (ch === "(") {
      parenDepth += 1;
    } else if (ch === ")") {
      if (parenDepth === 0 && bracketDepth === 0 && braceDepth === 0) {
        const raw = source.slice(argStart, idx).trim();
        if (raw || args.length > 0) {
          let trimmedStart = argStart;
          while (trimmedStart < idx && /\s/.test(source[trimmedStart])) {
            trimmedStart += 1;
          }
          args.push({ raw, startOffset: trimmedStart });
        }
        return { args, endIdx: idx + 1 };
      }
      parenDepth = Math.max(0, parenDepth - 1);
    } else if (ch === "[") {
      bracketDepth += 1;
    } else if (ch === "]") {
      bracketDepth = Math.max(0, bracketDepth - 1);
    } else if (ch === "{") {
      braceDepth += 1;
    } else if (ch === "}") {
      braceDepth = Math.max(0, braceDepth - 1);
    } else if (ch === "," && parenDepth === 0 && bracketDepth === 0 && braceDepth === 0) {
      const raw = source.slice(argStart, idx).trim();
      let trimmedStart = argStart;
      while (trimmedStart < idx && /\s/.test(source[trimmedStart])) {
        trimmedStart += 1;
      }
      args.push({ raw, startOffset: trimmedStart });
      argStart = idx + 1;
    }
    idx += 1;
  }
  return null;
}

function unescapeSimpleString(raw) {
  return raw.replace(/\\(["'`\\nrt])/g, (_, ch) => {
    if (ch === "n") return "\n";
    if (ch === "r") return "\r";
    if (ch === "t") return "\t";
    return ch;
  });
}

function memberReceiverWord(source, dotIdx) {
  let end = dotIdx;
  while (end > 0 && /\s/.test(source[end - 1])) {
    end -= 1;
  }
  let start = end;
  while (start > 0 && isIdentChar(source[start - 1])) {
    start -= 1;
  }
  return source.slice(start, end);
}

function isSupportedTCall(source, identStartIdx, parsedArgs) {
  if (parsedArgs.length !== 2) {
    return false;
  }
  const prevChar = identStartIdx > 0 ? source[identStartIdx - 1] : "";
  if (prevChar !== ".") {
    return true;
  }
  return memberReceiverWord(source, identStartIdx - 1) === "props";
}

function extractLiteralChunks(exprSource, { includeTemplateExpressions = false } = {}) {
  const chunks = [];
  let idx = 0;
  while (idx < exprSource.length) {
    const ch = exprSource[idx];
    const next = exprSource[idx + 1];
    if (ch === "/" && next === "/") {
      idx += 2;
      while (idx < exprSource.length && exprSource[idx] !== "\n") {
        idx += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      idx += 2;
      while (idx < exprSource.length && !(exprSource[idx] === "*" && exprSource[idx + 1] === "/")) {
        idx += 1;
      }
      idx = Math.min(exprSource.length, idx + 2);
      continue;
    }
    if (ch === "'" || ch === '"') {
      const endIdx = skipQuotedString(exprSource, idx);
      chunks.push(unescapeSimpleString(exprSource.slice(idx + 1, endIdx - 1)));
      idx = endIdx;
      continue;
    }
    if (ch === "`") {
      let cursor = idx + 1;
      let staticParts = [];
      while (cursor < exprSource.length) {
        const tch = exprSource[cursor];
        if (tch === "\\") {
          staticParts.push(exprSource.slice(cursor, cursor + 2));
          cursor += 2;
          continue;
        }
        if (tch === "`") {
          cursor += 1;
          break;
        }
        if (tch === "$" && exprSource[cursor + 1] === "{") {
          const exprEnd = skipTemplateExpression(exprSource, cursor + 1);
          staticParts.push("${EXPR}");
          if (includeTemplateExpressions) {
            const innerExpr = exprSource.slice(cursor + 2, exprEnd - 1);
            chunks.push(...extractLiteralChunks(innerExpr, { includeTemplateExpressions: true }));
          }
          cursor = exprEnd;
          continue;
        }
        staticParts.push(tch);
        cursor += 1;
      }
      chunks.push(unescapeSimpleString(staticParts.join("")));
      idx = cursor;
      continue;
    }
    if (/[A-Za-z_$]/.test(ch)) {
      let endIdx = idx + 1;
      while (endIdx < exprSource.length && isIdentChar(exprSource[endIdx])) {
        endIdx += 1;
      }
      const ident = exprSource.slice(idx, endIdx);
      if (BILINGUAL_HELPERS.has(ident)) {
        let parenIdx = endIdx;
        while (parenIdx < exprSource.length && /\s/.test(exprSource[parenIdx])) {
          parenIdx += 1;
        }
        if (exprSource[parenIdx] === "(") {
          const parsed = parseCallArguments(exprSource, parenIdx);
          if (parsed && (ident !== "t" || isSupportedTCall(exprSource, idx, parsed.args))) {
            idx = parsed.endIdx;
            continue;
          }
        }
      }
      idx = endIdx;
      continue;
    }
    if (ch === "/") {
      const regexEnd = trySkipRegexLiteral(exprSource, idx);
      if (regexEnd > idx) {
        idx = regexEnd;
        continue;
      }
    }
    idx += 1;
  }
  return chunks;
}

function scanSourceTemplate(content, startIdx, baseOffset, calls, bareToLocaleCalls) {
  let idx = startIdx + 1;
  while (idx < content.length) {
    const ch = content[idx];
    if (ch === "\\") {
      idx += 2;
      continue;
    }
    if (ch === "`") {
      return idx + 1;
    }
    if (ch === "$" && content[idx + 1] === "{") {
      const exprEnd = skipTemplateExpression(content, idx + 1);
      const innerSource = content.slice(idx + 2, exprEnd - 1);
      const innerResult = scanSourceCalls(innerSource, baseOffset + idx + 2);
      calls.push(...innerResult.calls);
      bareToLocaleCalls.push(...innerResult.bareToLocaleCalls);
      idx = exprEnd;
      continue;
    }
    idx += 1;
  }
  return content.length;
}

function scanSourceCalls(content, baseOffset = 0) {
  const calls = [];
  const bareToLocaleCalls = [];
  let idx = 0;
  let lastWord = "";

  while (idx < content.length) {
    const ch = content[idx];
    const next = content[idx + 1];
    if (ch === "/" && next === "/") {
      idx += 2;
      while (idx < content.length && content[idx] !== "\n") {
        idx += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      idx += 2;
      while (idx < content.length && !(content[idx] === "*" && content[idx + 1] === "/")) {
        idx += 1;
      }
      idx = Math.min(content.length, idx + 2);
      continue;
    }
    if (ch === "'" || ch === '"') {
      idx = skipQuotedString(content, idx);
      lastWord = "";
      continue;
    }
    if (ch === "`") {
      idx = scanSourceTemplate(content, idx, baseOffset, calls, bareToLocaleCalls);
      lastWord = "";
      continue;
    }
    if (ch === "/") {
      const regexEnd = trySkipRegexLiteral(content, idx);
      if (regexEnd > idx) {
        idx = regexEnd;
        lastWord = "";
        continue;
      }
    }
    if (/[A-Za-z_$]/.test(ch)) {
      const prevChar = idx > 0 ? content[idx - 1] : "";
      let endIdx = idx + 1;
      while (endIdx < content.length && isIdentChar(content[endIdx])) {
        endIdx += 1;
      }
      const ident = content.slice(idx, endIdx);
      const isDeclaration = prevChar !== "." && lastWord === "function";
      if (prevChar === "." && BARE_TO_LOCALE_METHODS.has(ident)) {
        let parenIdx = endIdx;
        while (parenIdx < content.length && /\s/.test(content[parenIdx])) {
          parenIdx += 1;
        }
        if (content[parenIdx] === "(") {
          const parsed = parseCallArguments(content, parenIdx);
          if (parsed && parsed.args.length === 0) {
            bareToLocaleCalls.push({
              methodName: ident,
              callOffset: baseOffset + idx,
            });
          }
        }
      }
      if (BILINGUAL_HELPERS.has(ident) && !isDeclaration) {
        let parenIdx = endIdx;
        while (parenIdx < content.length && /\s/.test(content[parenIdx])) {
          parenIdx += 1;
        }
        if (content[parenIdx] === "(") {
          const parsed = parseCallArguments(content, parenIdx);
          if (parsed) {
            let zhArg = null;
            let enArg = null;
            if ((ident === "tr" || ident === "localeText") && parsed.args.length >= 3) {
              zhArg = parsed.args[1];
              enArg = parsed.args[2];
            } else if (ident === "pickCopy" && parsed.args.length >= 2) {
              zhArg = parsed.args[0];
              enArg = parsed.args[1];
            } else if (ident === "text") {
              if (parsed.args.length === 2) {
                zhArg = parsed.args[0];
                enArg = parsed.args[1];
              } else if (parsed.args.length >= 3) {
                zhArg = parsed.args[1];
                enArg = parsed.args[2];
              }
            } else if (ident === "t" && isSupportedTCall(content, idx, parsed.args)) {
              zhArg = parsed.args[0];
              enArg = parsed.args[1];
            }
            if (zhArg && enArg) {
              calls.push({
                fnName: prevChar === "." ? `.${ident}` : ident,
                callOffset: baseOffset + idx,
                zhArg: { raw: zhArg.raw, startOffset: baseOffset + zhArg.startOffset },
                enArg: { raw: enArg.raw, startOffset: baseOffset + enArg.startOffset },
              });
            }
          }
        }
      }
      lastWord = ident;
      idx = endIdx;
      continue;
    }
    if (!/\s/.test(ch)) {
      lastWord = "";
    }
    idx += 1;
  }
  return { calls, bareToLocaleCalls };
}

function summarizeSnippet(value) {
  const compact = String(value || "").replace(/\s+/g, " ").trim();
  return compact.length > 80 ? `${compact.slice(0, 77)}...` : compact;
}

function auditJsxBadges(relPath, content, lines, lineStarts, violations) {
  const badgeElementRe = /<Badge\b([^>]*)>([\s\S]*?)<\/Badge>/g;
  for (const match of content.matchAll(badgeElementRe)) {
    const attrs = match[1] || "";
    const body = (match[2] || "").trim();
    if (attrs.includes("badge--diagnostic") || !body) {
      continue;
    }
    const line = lineNumberAt(lineStarts, match.index ?? 0);
    if (isAllowedAtLine(lines, line)) {
      continue;
    }
    if (!body.includes("{") && !body.includes("<") && /^[A-Za-z][A-Za-z0-9 _:/.-]*$/.test(body)) {
      violations.push(
        `${relPath}:${line} [unlocalized-badge] <Badge>${summarizeSnippet(body)}</Badge> uses hardcoded English without badge--diagnostic or tr()`,
      );
      continue;
    }
    if (/^\{\s*`[A-Za-z][A-Za-z0-9_.-]*=\$\{[\s\S]*`\s*\}$/.test(body)) {
      violations.push(
        `${relPath}:${line} [unlocalized-badge] <Badge>${summarizeSnippet(body)}</Badge> renders raw key=value machine chip without badge--diagnostic or tr()`,
      );
    }
  }

  const jsxOpenTagWithBadgePropRe = /<[A-Z][A-Za-z0-9_.]*\b([\s\S]*?)\/?>/g;
  for (const match of content.matchAll(jsxOpenTagWithBadgePropRe)) {
    const tagAttrs = match[1] || "";
    if (!/\bbadge\s*=/.test(tagAttrs) || tagAttrs.includes("badge--diagnostic")) {
      continue;
    }
    const literalProp = tagAttrs.match(/\bbadge\s*=\s*"([^"]+)"/);
    if (literalProp && /^[A-Za-z][A-Za-z0-9 _:/.-]*$/.test(literalProp[1].trim())) {
      const propOffset = (match.index ?? 0) + (literalProp.index ?? 0);
      const line = lineNumberAt(lineStarts, propOffset);
      if (!isAllowedAtLine(lines, line)) {
        violations.push(
          `${relPath}:${line} [unlocalized-badge] badge="${summarizeSnippet(literalProp[1])}" uses hardcoded English without badge--diagnostic or tr()`,
        );
      }
    }
    const machineTemplateProp = tagAttrs.match(/\bbadge\s*=\s*\{\s*(`[A-Za-z][A-Za-z0-9_.-]*=\$\{[^`]*`)\s*\}/);
    if (machineTemplateProp) {
      const propOffset = (match.index ?? 0) + (machineTemplateProp.index ?? 0);
      const line = lineNumberAt(lineStarts, propOffset);
      if (!isAllowedAtLine(lines, line)) {
        violations.push(
          `${relPath}:${line} [unlocalized-badge] badge={${summarizeSnippet(machineTemplateProp[1])}} renders raw key=value chip without badge--diagnostic or tr()`,
        );
      }
    }
  }
}

export function auditViewerCssText(relPath, content) {
  const violations = [];
  const lines = content.split("\n");
  const lineStarts = buildLineStarts(content);
  const commentMasked = content.replace(/\/\*[\s\S]*?\*\//g, (block) => block.replace(/[^\n]/g, " "));
  const contentRuleRe = /(?<![A-Za-z0-9_-])content\s*:\s*(["'])((?:\\.|(?!\1)[^\\\r\n])*)\1/g;
  for (const match of commentMasked.matchAll(contentRuleRe)) {
    const literalValue = unescapeSimpleString(match[2] || "");
    if (!NATURAL_LANG_CHAR_RE.test(literalValue)) {
      continue;
    }
    const line = lineNumberAt(lineStarts, match.index ?? 0);
    if (isAllowedAtLine(lines, line)) {
      continue;
    }
    violations.push(
      `${relPath}:${line} [css-hardcoded-text] CSS content: "${summarizeSnippet(literalValue)}" embeds natural-language text; bind localized copy via JSX or attr(data-*)`,
    );
  }
  return violations;
}

export function auditViewerI18nSourceText(relPath, content) {
  const violations = [];
  const lines = content.split("\n");
  const lineStarts = buildLineStarts(content);
  const { calls, bareToLocaleCalls } = scanSourceCalls(content);

  for (const bareCall of bareToLocaleCalls) {
    const line = lineNumberAt(lineStarts, bareCall.callOffset);
    if (!isAllowedAtLine(lines, line)) {
      violations.push(
        `${relPath}:${line} [unlocalized-tolocalestring] .${bareCall.methodName}() called without an explicit locale argument; pass an active locale tag or use formatLocaleNumber()`,
      );
    }
  }

  for (const call of calls) {
    const zhLine = lineNumberAt(lineStarts, call.zhArg.startOffset);
    const enLine = lineNumberAt(lineStarts, call.enArg.startOffset);
    const callLine = lineNumberAt(lineStarts, call.callOffset);

    if (!isAllowedAtLine(lines, enLine) && !isAllowedAtLine(lines, callLine)) {
      const enChunks = extractLiteralChunks(call.enArg.raw, { includeTemplateExpressions: true });
      for (const chunk of enChunks) {
        if (CJK_CHAR_RE.test(chunk)) {
          violations.push(
            `${relPath}:${enLine} [en-cjk-leak] English copy slot in ${call.fnName}() contains CJK characters: "${summarizeSnippet(chunk)}"`,
          );
          break;
        }
      }
      for (const chunk of enChunks) {
        const pseudoMatch = chunk.match(PSEUDO_PLURAL_RE);
        if (pseudoMatch) {
          violations.push(
            `${relPath}:${enLine} [pseudo-plural-s] English copy slot in ${call.fnName}() uses "${pseudoMatch[0]}" pseudo-plural; use trPlural() or explicit singular/plural forms`,
          );
          break;
        }
      }
    }

    if (!isAllowedAtLine(lines, zhLine) && !isAllowedAtLine(lines, callLine)) {
      const zhChunks = extractLiteralChunks(call.zhArg.raw, { includeTemplateExpressions: false });
      for (const chunk of zhChunks) {
        for (const rule of BANNED_ZH_JARGON_PATTERNS) {
          if (rule.pattern.test(chunk)) {
            violations.push(
              `${relPath}:${zhLine} [zh-banned-jargon:${rule.id}] Chinese copy slot in ${call.fnName}() leaks mixed developer jargon: "${summarizeSnippet(chunk)}"`,
            );
            break;
          }
        }
        const pseudoMatch = chunk.match(PSEUDO_PLURAL_RE);
        if (pseudoMatch) {
          violations.push(
            `${relPath}:${zhLine} [pseudo-plural-s] Chinese copy slot in ${call.fnName}() uses "${pseudoMatch[0]}" pseudo-plural`,
          );
          break;
        }
      }
    }
  }

  if (relPath.endsWith(".jsx")) {
    auditJsxBadges(relPath, content, lines, lineStarts, violations);
  }

  return violations;
}

async function listNonTestSourceFiles(dirPath) {
  const entries = await readdir(dirPath, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const entryPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      files.push(...await listNonTestSourceFiles(entryPath));
      continue;
    }
    if (entry.isFile() && /\.(js|jsx)$/.test(entry.name) && !/\.test\.(js|jsx)$/.test(basename(entry.name))) {
      files.push(entryPath);
    }
  }
  files.sort();
  return files;
}

const SHARED_CATALOG_FILE_NAME = "shared_gameplay_i18n_catalog.js";
const SHARED_CATALOG_PREFIX = "export const SHARED_GAMEPLAY_I18N_CATALOG = ";

function auditCatalogPair(relPath, keyPath, pair, violations) {
  if (!Array.isArray(pair) || pair.length !== 2 || typeof pair[0] !== "string" || typeof pair[1] !== "string") {
    violations.push(`${relPath} [shared-catalog-pair] ${keyPath} must be a 2-string [zh, en] array`);
    return;
  }
  const zh = pair[0].trim();
  const en = pair[1].trim();
  if (!zh || !en) {
    violations.push(`${relPath} [shared-catalog-pair] ${keyPath} must contain non-empty zh and en strings`);
    return;
  }
  if (!CJK_CHAR_RE.test(zh)) {
    violations.push(`${relPath} [shared-catalog-zh-missing-cjk] ${keyPath}.zh must contain Chinese text: "${summarizeSnippet(zh)}"`);
  }
  if (CJK_CHAR_RE.test(en)) {
    violations.push(`${relPath} [en-cjk-leak] ${keyPath}.en contains CJK characters: "${summarizeSnippet(en)}"`);
  }
  for (const rule of BANNED_ZH_JARGON_PATTERNS) {
    if (rule.pattern.test(zh)) {
      violations.push(`${relPath} [zh-banned-jargon:${rule.id}] ${keyPath}.zh leaks mixed developer jargon: "${summarizeSnippet(zh)}"`);
      break;
    }
  }
  if (PSEUDO_PLURAL_RE.test(zh) || PSEUDO_PLURAL_RE.test(en)) {
    violations.push(`${relPath} [pseudo-plural-s] ${keyPath} uses "(s)" pseudo-plural`);
  }
}

export function auditSharedGameplayI18nCatalogText(relPath, content) {
  const violations = [];
  const trimmed = String(content || "").trim();
  if (!trimmed.startsWith(SHARED_CATALOG_PREFIX) || !trimmed.endsWith(";")) {
    violations.push(
      `${relPath} [shared-catalog-format] must start with "${SHARED_CATALOG_PREFIX}" and end with ";" for Rust serde_json interop`,
    );
    return violations;
  }
  const jsonBody = trimmed.slice(SHARED_CATALOG_PREFIX.length, -1);
  let parsed;
  try {
    parsed = JSON.parse(jsonBody);
  } catch (error) {
    violations.push(`${relPath} [shared-catalog-json] body must be strict RFC 8259 JSON: ${error.message}`);
    return violations;
  }
  if (!parsed || typeof parsed !== "object" || parsed.schemaVersion !== 1) {
    violations.push(`${relPath} [shared-catalog-schema] schemaVersion must equal 1`);
    return violations;
  }

  for (const requiredMap of [
    "goalsById",
    "goalKindAliases",
    "bridgeGoalsByKind",
    "blockerLabels",
    "causalityLabels",
    "actionLabelsById",
    "bridgeActionOverridesByToken",
  ]) {
    const section = parsed[requiredMap];
    if (!section || typeof section !== "object" || Array.isArray(section) || Object.keys(section).length === 0) {
      violations.push(`${relPath} [shared-catalog-schema] ${requiredMap} must be a non-empty object`);
    }
  }
  if (!Array.isArray(parsed.bridgeSubGoalIds) || parsed.bridgeSubGoalIds.length === 0) {
    violations.push(`${relPath} [shared-catalog-schema] bridgeSubGoalIds must be a non-empty array`);
  }
  if (!parsed.bridgeDefaultGoal || typeof parsed.bridgeDefaultGoal !== "object") {
    violations.push(`${relPath} [shared-catalog-schema] bridgeDefaultGoal must be an object`);
  }
  if (violations.length > 0) {
    return violations;
  }

  for (const [goalId, entry] of Object.entries(parsed.goalsById)) {
    auditCatalogPair(relPath, `goalsById.${goalId}.title`, entry?.title, violations);
    auditCatalogPair(relPath, `goalsById.${goalId}.objective`, entry?.objective, violations);
  }
  for (const [kindToken, targetGoalId] of Object.entries(parsed.goalKindAliases)) {
    if (!Object.hasOwn(parsed.goalsById, targetGoalId)) {
      violations.push(
        `${relPath} [shared-catalog-ref] goalKindAliases.${kindToken} references missing goalId "${targetGoalId}"`,
      );
    }
  }
  for (const subGoalId of parsed.bridgeSubGoalIds) {
    if (!Object.hasOwn(parsed.goalsById, subGoalId)) {
      violations.push(
        `${relPath} [shared-catalog-ref] bridgeSubGoalIds references missing goalId "${subGoalId}"`,
      );
    }
  }
  for (const [kindToken, entry] of Object.entries(parsed.bridgeGoalsByKind)) {
    auditCatalogPair(relPath, `bridgeGoalsByKind.${kindToken}.title`, entry?.title, violations);
    auditCatalogPair(relPath, `bridgeGoalsByKind.${kindToken}.objective`, entry?.objective, violations);
  }
  auditCatalogPair(relPath, "bridgeDefaultGoal.title", parsed.bridgeDefaultGoal.title, violations);
  auditCatalogPair(relPath, "bridgeDefaultGoal.objective", parsed.bridgeDefaultGoal.objective, violations);

  for (const sectionName of ["blockerLabels", "causalityLabels", "actionLabelsById", "bridgeActionOverridesByToken"]) {
    for (const [entryKey, pair] of Object.entries(parsed[sectionName])) {
      auditCatalogPair(relPath, `${sectionName}.${entryKey}`, pair, violations);
    }
  }

  return violations;
}

export async function auditViewerI18nDirectory(sourceDir, repoRoot = sourceDir) {
  const files = await listNonTestSourceFiles(sourceDir);
  const violations = [];
  let sawSharedCatalog = false;
  for (const filePath of files) {
    const relPath = relative(repoRoot, filePath).replaceAll("\\", "/");
    const content = await readFile(filePath, "utf8");
    violations.push(...auditViewerI18nSourceText(relPath, content));
    if (basename(filePath) === SHARED_CATALOG_FILE_NAME) {
      sawSharedCatalog = true;
      violations.push(...auditSharedGameplayI18nCatalogText(relPath, content));
    }
  }
  if (!sawSharedCatalog) {
    violations.push(
      `${relative(repoRoot, join(sourceDir, SHARED_CATALOG_FILE_NAME)).replaceAll("\\", "/")} [shared-catalog-missing] shared cross-layer gameplay i18n catalog must exist`,
    );
  }
  if (basename(sourceDir) === "software_safe_src") {
    const viewerCrateDir = dirname(sourceDir);
    const entries = await readdir(viewerCrateDir, { withFileTypes: true });
    const cssFiles = entries
      .filter((entry) => entry.isFile() && entry.name.endsWith(".css"))
      .map((entry) => join(viewerCrateDir, entry.name))
      .sort();
    for (const cssPath of cssFiles) {
      const relPath = relative(repoRoot, cssPath).replaceAll("\\", "/");
      const content = await readFile(cssPath, "utf8");
      violations.push(...auditViewerCssText(relPath, content));
    }
  }
  return violations;
}
