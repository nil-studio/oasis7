//! Crate-local source contract for the reviewed runtime envelope seed seam (#8977, #8337).
//!
//! Scans `src/**/*.rs` with Rust lexical tokenization (stripping comments, normal/raw/byte/C
//! strings, char literals, lifetimes, and `r#` raw-identifier prefixes) under `cargo test`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;

const SEED_NAMES: &[&str] = &[
    "trusted_runtime_envelope_seed_v1",
    "read_runtime_envelope_in_frame_v1",
    "runtime_envelope_strict_impl_v1",
];

// Format: "<src-relative-file>|<optional-enclosing-fn>|<exact-token-fragment>"
const REVIEWED_REFS: &[&str] = &[
    "consensus_action_wire.rs||mod runtime_envelope_strict_impl_v1;",
    "consensus_action_wire.rs||pub use runtime_envelope_strict_impl_v1::decode_strict_runtime_envelope_v1;",
    "consensus_action_wire.rs||pub mod trusted_runtime_envelope_seed_v1 { pub use super::runtime_envelope_strict_impl_v1::read_runtime_envelope_in_frame_v1; }",
    "consensus_action_wire_strict.rs||pub fn read_runtime_envelope_in_frame_v1(",
    "consensus_action_wire_strict.rs|decode_strict_runtime_envelope_v1|decode_budgeted_cbor_root(bytes, memory, work, cancelled, maximum, read_runtime_envelope_in_frame_v1,)",
    "consensus_action_wire_cleanup.rs||use super::{ ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope, IgnoredSidePayloadV1, runtime_envelope_strict_impl_v1::read_runtime_envelope_in_frame_v1, };",
    "consensus_action_wire_cleanup.rs|native_catalog_root|let runtime = read_runtime_envelope_in_frame_v1(frame, span)?; ",
];

const ID: u8 = 0;
const DELIM: u8 = 1;
const PUNCT: u8 = 2;
const OTHER: u8 = 3;
type Tok<'a> = (u8, &'a str, usize);

fn parse_ref(spec: &'static str) -> (&'static str, Option<&'static str>, &'static str) {
    let (file, rest) = spec.split_once('|').unwrap();
    let (func, frag) = rest.split_once('|').unwrap();
    (file, (!func.is_empty()).then_some(func), frag.trim())
}

fn scan_ident(text: &str, pos: usize) -> Option<usize> {
    let s = pos + usize::from(text.as_bytes().get(pos..pos + 2) == Some(b"r#")) * 2;
    let mut chars = text.get(s..)?.char_indices();
    chars
        .next()
        .filter(|(_, c)| *c == '_' || c.is_alphabetic())?;
    let end = chars.find(|(_, c)| !(*c == '_' || c.is_alphanumeric()));
    Some(end.map_or(text.len(), |(o, _)| s + o))
}

fn scan_raw_str(b: &[u8], i: usize) -> Result<Option<usize>, &'static str> {
    let rp = match (b[i], b.get(i + 1).copied()) {
        (b'r', _) => 1,
        (b'b' | b'c', Some(b'r')) => 2,
        _ => return Ok(None),
    };
    let hashes = b
        .get(i + rp..)
        .map_or(0, |s| s.iter().take_while(|&&x| x == b'#').count());
    let q = i + rp + hashes;
    if !matches!(b.get(i + rp), Some(b'"' | b'#')) || b.get(q) != Some(&b'"') {
        return Ok(None);
    }
    for k in q + 1..b.len() {
        if b[k] == b'"'
            && b.get(k + 1..k + 1 + hashes)
                .is_some_and(|s| s.iter().all(|&x| x == b'#'))
        {
            return Ok(Some(k + 1 + hashes));
        }
    }
    Err("unterminated raw string")
}

fn scan_cooked_str(b: &[u8], i: usize) -> Result<Option<usize>, &'static str> {
    let mut k = match (b[i], b.get(i + 1).copied()) {
        (b'"', _) => i + 1,
        (b'b' | b'c', Some(b'"')) => i + 2,
        _ => return Ok(None),
    };
    while k < b.len() {
        match b[k] {
            b'\\' if k + 2 <= b.len() => k += 2,
            b'\\' => return Err("unterminated string escape"),
            b'"' => return Ok(Some(k + 1)),
            _ => k += 1,
        }
    }
    Err("unterminated string literal")
}

fn scan_char_lit(text: &str, i: usize) -> Option<usize> {
    let b = text.as_bytes();
    let ap = match (b[i], b.get(i + 1).copied()) {
        (b'\'', _) => i,
        (b'b', Some(b'\'')) => i + 1,
        _ => return None,
    };
    if b.get(ap + 1) == Some(&b'\\') && b.get(ap + 2).is_some_and(|&c| c != b'\n') {
        let s = ap + 2 + text[ap + 2..].chars().next()?.len_utf8();
        let pos = b[s..b.len().min(ap + 14)]
            .iter()
            .take_while(|&&c| c != b'\n')
            .position(|&c| c == b'\'');
        return pos.map(|o| s + o + 1);
    }
    let c1 = text.get(ap + 1..)?.chars().next()?;
    let cl = ap + 1 + c1.len_utf8();
    (!matches!(c1, '\'' | '\\' | '\n' | '\r') && b.get(cl) == Some(&b'\'')).then_some(cl + 1)
}

fn scan_block_comment(b: &[u8], i: usize, line: usize) -> Result<usize, String> {
    let (mut depth, mut k) = (1usize, i + 2);
    while k < b.len() && depth > 0 {
        match b.get(k..k + 2) {
            Some(b"/*") => (depth += 1, k += 2),
            Some(b"*/") => (depth -= 1, k += 2),
            _ => ((), k += 1),
        };
    }
    (depth == 0)
        .then_some(k)
        .ok_or_else(|| format!("unterminated block comment at line {line}"))
}

fn tokenize<'a>(
    text: &'a str,
    balanced: bool,
) -> Result<(Vec<Tok<'a>>, HashMap<usize, usize>), String> {
    let (b, n) = (text.as_bytes(), text.len());
    let (mut toks, mut closing, mut stack, mut i, mut line) =
        (Vec::new(), HashMap::new(), Vec::new(), 0, 1);
    while i < n {
        let ch = b[i];
        let err_at = |e: &'static str| format!("{e} at line {line}");
        let (kind, end) = if matches!(ch, b' ' | b'\t' | b'\r' | b'\n') {
            (None, i + 1)
        } else if b.get(i..i + 2) == Some(b"//") {
            let nl = b[i + 2..].iter().position(|&x| x == b'\n');
            (None, nl.map_or(n, |p| i + 2 + p))
        } else if b.get(i..i + 2) == Some(b"/*") {
            (None, scan_block_comment(b, i, line)?)
        } else if let Some(end) = scan_raw_str(b, i).map_err(err_at)? {
            (Some(OTHER), end)
        } else if let Some(end) = scan_cooked_str(b, i).map_err(err_at)? {
            (Some(OTHER), end)
        } else if let Some(end) = scan_char_lit(text, i) {
            (Some(OTHER), end)
        } else if ch == b'\''
            && let Some(end) = scan_ident(text, i + 1)
        {
            (Some(OTHER), end)
        } else if let Some(end) = scan_ident(text, i) {
            (Some(ID), end)
        } else if matches!(ch, b'(' | b'[' | b'{' | b')' | b']' | b'}') {
            (Some(DELIM), i + 1)
        } else if b.get(i..i + 2) == Some(b"::") {
            (Some(PUNCT), i + 2)
        } else {
            let step = text[i..].chars().next().map_or(1, char::len_utf8);
            (Some(PUNCT), i + step)
        };
        if let Some(k) = kind {
            let raw = &text[i..end];
            let norm = raw.strip_prefix("r#").filter(|_| k == ID).unwrap_or(raw);
            let idx = toks.len();
            toks.push((k, norm, line));
            if k == DELIM && matches!(ch, b'(' | b'[' | b'{') {
                stack.push((ch, idx));
            } else if k == DELIM {
                let exp = b"([{"[usize::from(ch == b']') + usize::from(ch == b'}') * 2];
                match stack.pop() {
                    Some((op, op_idx)) if op == exp => _ = closing.insert(op_idx, idx),
                    _ if balanced => return Err(format!("mismatched delimiter at line {line}")),
                    _ => {}
                }
            }
        }
        line += b[i..end].iter().filter(|&&x| x == b'\n').count();
        i = end;
    }
    (!balanced || stack.is_empty())
        .then_some((toks, closing))
        .ok_or_else(|| "unclosed".into())
}

fn extract_fns<'a>(
    toks: &[Tok<'a>],
    closing: &HashMap<usize, usize>,
) -> Result<Vec<(&'a str, usize, usize)>, String> {
    let (mut fns, mut cfg_test, mut i, n) = (Vec::new(), false, 0usize, toks.len());
    while i < n {
        let inner = i + 1 < n && toks[i + 1].0 == PUNCT && toks[i + 1].1 == "!";
        let open = i + 1 + usize::from(inner);
        if toks[i].0 == PUNCT && toks[i].1 == "#" && open < n && toks[open].1 == "[" {
            let &end = closing.get(&open).ok_or("unclosed attribute")?;
            let p: Vec<_> = toks[open + 1..end]
                .iter()
                .map(|(k, v, _)| (*k, *v))
                .collect();
            let is_cfg = p == [(ID, "cfg"), (DELIM, "("), (ID, "test"), (DELIM, ")")];
            cfg_test |= !inner && (is_cfg || p == [(ID, "test")]);
            i = end + 1;
        } else if toks[i].0 == ID && toks[i].1 == "fn" && i + 1 < n && toks[i + 1].0 == ID {
            let (name, mut j) = (toks[i + 1].1, i + 2);
            while j < n && !(toks[j].0 == PUNCT && toks[j].1 == ";") && toks[j].1 != "{" {
                let skip = toks[j].0 == DELIM && matches!(toks[j].1, "(" | "[");
                j = if skip {
                    *closing.get(&j).ok_or("unclosed sig")? + 1
                } else {
                    j + 1
                };
            }
            if j < n && toks[j].0 == DELIM && toks[j].1 == "{" {
                let &end = closing.get(&j).ok_or("unclosed fn body")?;
                if !cfg_test {
                    fns.push((name, j, end));
                }
                i = end + 1;
            } else {
                i = j + 1;
            }
            cfg_test = false;
        } else if toks[i].0 == DELIM && toks[i].1 == "{" {
            cfg_test = false;
            i = *closing.get(&i).ok_or("unclosed block")? + 1;
        } else {
            cfg_test &= !(toks[i].0 == PUNCT && toks[i].1 == ";");
            i += 1;
        }
    }
    Ok(fns)
}

fn tok_eq(a: &[Tok<'_>], b: &[Tok<'_>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0 && x.1 == y.1)
}

fn check_contract(sources: &BTreeMap<String, String>) -> Result<usize, Vec<String>> {
    let specs: Vec<_> = REVIEWED_REFS.iter().map(|s| parse_ref(s)).collect();
    let pats: Vec<_> = specs
        .iter()
        .map(|(_, _, f)| tokenize(f, false).unwrap().0)
        .collect();
    let (mut violations, mut observed) = (Vec::new(), BTreeSet::new());
    for (path, src) in sources {
        let entries: Vec<_> = specs
            .iter()
            .enumerate()
            .filter_map(|(i, (f, _, _))| (*f == path).then_some(i))
            .collect();
        if entries.is_empty() && !SEED_NAMES.iter().any(|name| src.contains(name)) {
            continue;
        }
        let parsed = tokenize(src, true).and_then(|(t, c)| extract_fns(&t, &c).map(|f| (t, c, f)));
        let (toks, closing, fns) = match parsed {
            Ok(v) => v,
            Err(e) => {
                violations.push(format!("{path}: {e}"));
                continue;
            }
        };
        let refs: BTreeSet<_> = toks
            .iter()
            .enumerate()
            .filter_map(|(i, (k, v, _))| (*k == ID && SEED_NAMES.contains(v)).then_some(i))
            .collect();
        let mut permitted = BTreeSet::new();
        for &eidx in &entries {
            let ((_, enc_fn, frag), wanted) = (specs[eidx], &pats[eidx]);
            let mut hits = Vec::new();
            for s in 0..=toks.len().saturating_sub(wanted.len()) {
                let slice = toks.get(s..s + wanted.len()).unwrap_or_default();
                let in_scope = match enc_fn {
                    Some(fn_name) => fns
                        .iter()
                        .any(|(n, bs, be)| *n == fn_name && *bs < s && s + wanted.len() <= *be),
                    None => !closing.iter().any(|(&op, &cl)| op < s && s < cl),
                };
                if tok_eq(slice, wanted) && in_scope {
                    hits.push(s);
                }
            }
            if let [m] = hits.as_slice() {
                permitted.extend((*m..*m + wanted.len()).filter(|i| refs.contains(i)));
                observed.insert(eidx);
            } else {
                violations.push(format!(
                    "{path}: expected one reviewed reference `{frag}` (found {})",
                    hits.len()
                ));
            }
        }
        for &i in refs.difference(&permitted) {
            violations.push(format!(
                "{path}:{}: unreviewed trusted seed reference `{}`",
                toks[i].2, toks[i].1
            ));
        }
    }
    for (i, (f, _, frag)) in specs.iter().enumerate() {
        if !observed.contains(&i) {
            violations.push(format!(
                "{f}: missing reviewed runtime seed reference `{frag}`"
            ));
        }
    }
    violations
        .is_empty()
        .then_some(observed.len())
        .ok_or(violations)
}

fn collect_rs(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_rs(root, &p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            let rel: Vec<_> = p
                .strip_prefix(root)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect();
            out.insert(rel.join("/"), fs::read_to_string(&p).unwrap());
        }
    }
}

fn load_sources() -> BTreeMap<String, String> {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = BTreeMap::new();
    collect_rs(&src_root, &src_root, &mut out);
    assert!(!out.is_empty());
    out
}

#[test]
fn crate_sources_match_exact_reviewed_runtime_seed_references() {
    assert_eq!(check_contract(&load_sources()), Ok(7));
}

#[test]
fn comments_and_string_literals_mentioning_seed_names_are_ignored() {
    let mut s = load_sources();
    s.insert("synthetic_comment.rs".into(), "// trusted_runtime_envelope_seed_v1\n/* /* runtime_envelope_strict_impl_v1 */ */\npub fn f() -> &'static str { let _ = r#\"read_runtime_envelope_in_frame_v1\"#; \"trusted_runtime_envelope_seed_v1\" }\n".into());
    assert_eq!(check_contract(&s), Ok(7));
}

#[test]
fn rejects_extra_call_alias_glob_wrong_function_and_missing_reference() {
    let base = load_sources();
    let check_err = |s: &BTreeMap<String, String>, needle: &str| {
        assert!(
            check_contract(s)
                .unwrap_err()
                .iter()
                .any(|e| e.contains(needle))
        );
    };
    for (file, code, needle) in [
        (
            "s_call.rs",
            "fn rogue(f: &mut F, s: S) { let _ = r#read_runtime_envelope_in_frame_v1(f, s); }\n",
            "unreviewed trusted seed reference",
        ),
        (
            "s_cfg_test.rs",
            "#[cfg(test)] fn native_catalog_root(frame: &mut F, span: S) { let _ = read_runtime_envelope_in_frame_v1(frame, span); }\n",
            "unreviewed trusted seed reference",
        ),
        (
            "s_alias.rs",
            "use crate::consensus_action_wire::trusted_runtime_envelope_seed_v1 as alias;\n",
            "trusted_runtime_envelope_seed_v1",
        ),
        (
            "s_glob.rs",
            "pub use crate::consensus_action_wire::trusted_runtime_envelope_seed_v1::*;\n",
            "trusted_runtime_envelope_seed_v1",
        ),
    ] {
        let mut s = base.clone();
        s.insert(file.into(), code.into());
        check_err(&s, needle);
    }
    let mut wrong_fn = base.clone();
    let replaced = base["consensus_action_wire_cleanup.rs"]
        .replace("fn native_catalog_root(", "fn unreviewed_root(");
    wrong_fn.insert("consensus_action_wire_cleanup.rs".into(), replaced);
    check_err(&wrong_fn, "expected one reviewed reference");

    let mut missing = base;
    missing.remove("consensus_action_wire_strict.rs");
    check_err(&missing, "missing reviewed runtime seed reference");
}
