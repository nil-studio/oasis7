#!/usr/bin/env python3
"""Read-only Trace ID queries and offline deterministic tracked-tree checks.

Python 3.9+, standard library only. See requirement-trace.README.md for scope,
GitHub snapshot format, cache semantics, tracked-tree gate boundaries and
interpretation limits.
"""
import argparse
import datetime as dt
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
from urllib.parse import unquote, urlsplit

SCHEMA_VERSION = 1
ID_BODY = r'O7-REQ-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}'
ID_RE = re.compile(r'(?<![\w-])' + ID_BODY + r'(?![\w-])')
FULL_ID = re.compile(ID_BODY + r'\Z')
FIELD = re.compile(r'Trace[- ](ID|[Rr]efs)\s*[:：]\s*')
TASK_TEMPLATE_PREFIX = re.compile(
    r'^(?:(?:\*{1,2}|_{1,2})?(?:'
    r'Requirement\s+trace'
    r'|Trace[- ][Rr]efs,\s*requirement\s+declaration\s+and\s+applicable\s+design\s+links'
    r')(?:\*{1,2}|_{1,2})?\s*[:：]\s*)+',
    re.I,
)
EXAMPLE = re.compile(r'示例|模板|样例|代码样本|\b(?:examples?|templates?|samples?)\b', re.I)
LINK = re.compile(r'\[[^\]]*\]\(\s*(<?[^\s)>]+>?)')
CODE_ENDPOINT_PREFIXES = ('crates/', 'tools/', 'scripts/')
BARE_REPO_CODE_RE = re.compile(r'(?<![A-Za-z0-9_./:-])(?:crates|tools|scripts)/[A-Za-z0-9_./-]+')
EXCLUDED = {'.git', 'node_modules', 'target', '.venv', 'venv', 'third_party', '__pycache__'}
CHECK_EXCLUDED_DIRS = EXCLUDED | {'vendor', 'archive', 'evidence'}
RESERVED_EXAMPLE_ID = 'O7-REQ-7b97fe34-2be1-4b6c-9e8a-54fb03b52c16'
EXAMPLE_ID_ALLOWED_PATHS = frozenset({
    'doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md',
})
DETERMINISTIC_ERROR_CODES = frozenset({
    'invalid_id',
    'ambiguous_declaration',
    'duplicate_declaration',
    'example_id_used',
})
TASK_URL = re.compile(r'https://github\.com/([^/]+/[^/]+)/(issues|pull)/(\d+)(?:#[^?]*)?\Z')


def utc_now():
    return dt.datetime.now(dt.timezone.utc).isoformat()


def diagnostic(code, message, source=None, line=None, certainty='needs_review'):
    return dict(code=code, message=message, source=source, line=line, certainty=certainty)


def clean_markdown(text):
    """Remove comments, fenced/indented samples, preserving source line numbers."""
    text = re.sub(r'<!--.*?(?:-->|\Z)', lambda m: '\n' * m.group().count('\n'), text, flags=re.S)
    result, fence = [], None
    for line in text.splitlines():
        match = re.match(r'^ {0,3}(`{3,}|~{3,})', line)
        if fence:
            if match and match[1][0] == fence[0] and len(match[1]) >= len(fence) and not line[match.end():].strip():
                fence = None
            result.append('')
        elif match:
            fence = match[1]
            result.append('')
        elif line.startswith(('    ', '\t')):
            result.append('')
        else:
            result.append(line)
    return result


def slug(text):
    text = re.sub(r'<[^>]+>', '', text)
    text = re.sub(r'\[([^\]]+)\]\([^)]*\)', r'\1', text)
    text = text.replace('`', '').replace('*', '').replace('_', '_').strip().lower()
    return re.sub(r'[^\w\- ]', '', text).replace(' ', '-')


def parse_markdown(text, source):
    """Parse explicit fields and table columns, never bare ID mentions.

    Supports space/hyphenated and emphasized `Trace ID:` / `Trace-Refs:` labels
    plus PR-template task bullets. GitHub Issue/PR records are always classified
    as `reference` records so task bodies never compete with `doc/` declarations.
    """
    lines = clean_markdown(text)
    records, diagnostics, anchors = [], [], set()
    headings, section, counts = [], {}, {}
    current_anchor, pending_anchor, table, definitions = None, None, None, None
    is_task = source.get('kind') in ('issue', 'pull_request')
    parts = Path(source.get('path', '')).parts
    ignored_path = any(part.lower() in ('templates', 'examples', 'fixtures') for part in parts[:-1]) or (
        bool(parts) and parts[-1].lower() in ('pull_request_template.md', 'issue_template.md'))
    # Compute section boundaries before assigning each record its source context.
    bounds = [i for i, line in enumerate(lines) if re.match(r'^ {0,3}#{1,6}\s', line)]
    bounds = [-1] + bounds + [len(lines)]
    for start, end in zip(bounds, bounds[1:]):
        context = '\n'.join(lines[max(start, 0):end]).strip()
        for number in range(start + 1, end):
            section[number] = context
    for i, line in enumerate(lines):
        explicit_ids = re.findall(r'<a\s+(?:name|id)=["\']([^"\']+)["\'][^>]*>', line, re.I)
        if explicit_ids:
            anchors.update(explicit_ids)
            pending_anchor = explicit_ids[0]
            current_anchor = explicit_ids[0]
        heading = re.match(r'^ {0,3}(#{1,6})\s+(.+?)\s*#*$', line)
        if heading:
            level, title = len(heading[1]), heading[2]
            while headings and headings[-1][0] >= level:
                headings.pop()
            headings.append((level, title))
            base = slug(title)
            n = counts.get(base, 0)
            counts[base] = n + 1
            auto = base + ('-' + str(n) if n else '')
            anchors.add(auto)
            current_anchor = pending_anchor or auto
            pending_anchor = None
            table = None
        excluded = ignored_path or any(
            EXAMPLE.search(title) and (level > 1 or re.fullmatch(r'(?:examples?|templates?|samples?|示例|模板|样例)(?:\s*[:：].*)?', title, re.I))
            for level, title in headings)
        if excluded or not line.strip() or line.lstrip().startswith('>'):
            if not line.strip():
                table = None
            continue
        cells = [c.strip() for c in line.strip().strip('|').split('|')] if '|' in line else None
        fields = []
        if cells and i + 1 < len(lines) and re.match(r'^\s*\|?\s*:?-{3,}', lines[i + 1]):
            table = {j: ('refs' if is_task else 'ID') if re.fullmatch(r'Trace[- ]ID\s*[:：]?', c.strip('`*_ ')) else 'refs'
                     for j, c in enumerate(cells)
                     if re.fullmatch(r'Trace[- ](?:ID|[Rr]efs)\s*[:：]?', c.strip('`*_ '))}
            continue
        if cells and all(re.fullmatch(r':?-+:?', c) for c in cells):
            continue
        if table and cells:
            fields.extend((role, cells[j], False) for j, role in table.items() if j < len(cells))
        # Explicit marker must begin a paragraph/list item or table cell.
        candidates = cells if cells else [re.sub(r'^\s*(?:[-*+]\s+|\d+[.)]\s+)?', '', line)]
        for candidate in candidates:
            if is_task:
                m_tpl = TASK_TEMPLATE_PREFIX.match(candidate)
                if m_tpl:
                    rest = candidate[m_tpl.end():].lstrip()
                    if re.match(r'(?:\*{1,2}|_{1,2}|`)?Trace[- ](?:ID|[Rr]efs)\b', rest):
                        candidate = rest
                    elif re.match(r'`?' + ID_BODY + r'|\[' + ID_BODY + r'\]', rest):
                        candidate = 'Trace-Refs: ' + rest
            candidate = re.sub(
                r'^(?:\*{1,2}|_{1,2})(Trace[- ](?:ID|[Rr]efs))(?:\*{1,2}|_{1,2})\s*([:：])\s*',
                r'\1\2 ',
                candidate,
            )
            candidate = re.sub(
                r'^(?:\*{1,2}|_{1,2})(Trace[- ](?:ID|[Rr]efs)\s*[:：])(?:\*{1,2}|_{1,2})\s*',
                r'\1 ',
                candidate,
            )
            candidate = re.sub(
                r'^`(Trace[- ](?:ID|[Rr]efs)\s*[:：])`(\s*(?=`?O7-REQ-|\[O7-REQ-))',
                r'\1\2',
                candidate,
            )
            candidate = re.sub(
                r'^`(Trace[- ](?:ID|[Rr]efs))`\s*([:：])(\s*(?=`?O7-REQ-|\[O7-REQ-))',
                r'\1\2\3',
                candidate,
            )
            non_code = re.sub(
                r'`[^`]*`',
                lambda m: ' ' * len(m[0]) if re.search(r'Trace[- ](?:ID|[Rr]efs)', m[0]) else m[0],
                candidate,
            )
            inline_refs_re = re.compile(
                r'(?:(?<=[\s;；,，。·:：（(\]])|^)(?:\*{1,2}|_{1,2})?Trace[- ][Rr]efs(?:\*{1,2}|_{1,2})?\s*[:：]\s*(?=`?O7-REQ-|\[O7-REQ-)'
            )
            field = FIELD.match(candidate)
            if field:
                norm_role = 'refs' if is_task else ('ID' if field[1] == 'ID' else 'refs')
                fields.append((norm_role, candidate[field.end():], False))
                for m_extra in inline_refs_re.finditer(non_code, field.end()):
                    fields.append(('refs', candidate[m_extra.end():], False))
                if re.search(r'(?:\*{1,2}|_{1,2})?Trace[- ]ID\s*[:：]', non_code[field.end():]):
                    diagnostics.append(diagnostic('ambiguous_field', 'Field is not in a supported formal position; inspect original text.', source, i + 1))
            else:
                inline_matches = list(inline_refs_re.finditer(non_code))
                if inline_matches:
                    for m_ir in inline_matches:
                        fields.append(('refs', candidate[m_ir.end():], False))
                    if re.search(r'(?:\*{1,2}|_{1,2})?Trace[- ]ID\s*[:：]', non_code):
                        diagnostics.append(diagnostic('ambiguous_field', 'Field is not in a supported formal position; inspect original text.', source, i + 1))
                elif FIELD.search(non_code):
                    diagnostics.append(diagnostic('ambiguous_field', 'Field is not in a supported formal position; inspect original text.', source, i + 1))
        for role, payload, _ in fields:
            # Stop at prose after a formal field; only comma/semicolon/space-separated
            # IDs or Markdown ID links are accepted. A later successor is not a declaration.
            payload = re.sub(r'\[(' + ID_BODY + r')\]\([^)]*\)', r'\1', payload)
            payload = payload.strip()
            ids = []
            remainder = payload
            while remainder:
                match = re.match(r'`?(' + ID_BODY + r')`?(?![\w-])', remainder)
                if not match:
                    break
                ids.append(match[1])
                remainder = remainder[match.end():]
                separator = re.match(r'\s*[,;，；、]\s*|\s+(?=`?O7-REQ-)', remainder)
                if not separator:
                    break
                remainder = remainder[separator.end():]
            if not ids:
                if 'O7-REQ-' in payload:
                    diagnostics.append(diagnostic('invalid_id', 'Formal field has no valid complete lowercase UUID v4 ID.', source, i + 1))
                else:
                    diagnostics.append(diagnostic('ambiguous_field', 'Formal field has no concrete ID; inspect the source.', source, i + 1))
                continue
            if role == 'ID' and len(ids) != 1:
                diagnostics.append(diagnostic('ambiguous_declaration', 'A declaration field names multiple IDs; no unique ownership inferred.', source, i + 1))
                continue
            context = line.strip() if cells else section.get(i, line.strip())
            if re.search(r'拆分|合并|替代|退役|前身|后继|\b(?:split|merge|supersed\w*|retir\w*|predecessor|successor)\b', context, re.I):
                diagnostics.append(diagnostic('lifecycle_manual_review', 'Lifecycle wording preserved verbatim; inspect predecessor/successor links manually.', source, i + 1))
            links = list(dict.fromkeys(m[1].strip('<>') for m in LINK.finditer(context)))
            # Preserve reference-style Markdown links too; unresolved labels are explicit.
            if definitions is None:
                definitions = dict(re.findall(r'^\s*\[([^\]]+)\]:\s*(\S+)', '\n'.join(lines), re.M))
            for match in re.finditer(r'\[[^\]]+\]\[([^\]]+)\]', context):
                if match[1] in definitions:
                    links.append(definitions[match[1]].strip('<>'))
                else:
                    diagnostics.append(diagnostic('unresolved_link_label', match[1], source, i + 1))
            for trace_id in dict.fromkeys(ids):
                record = dict(id=trace_id, role='declaration' if role == 'ID' else 'reference',
                              line=i + 1, anchor=current_anchor, context=context, links=links, source=dict(source))
                if record not in records:
                    records.append(record)
    return dict(records=records, anchors=sorted(anchors), diagnostics=diagnostics)


def git_value(root, *args):
    try:
        result = subprocess.run(['git', '-C', str(root), *args], capture_output=True, text=True, timeout=10)
        return result.stdout.strip() if result.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def snapshot_freshness(snapshot, max_age=24):
    fetched = snapshot.get('fetched_at')
    try:
        stamp = dt.datetime.fromisoformat(fetched.replace('Z', '+00:00'))
        if stamp.tzinfo is None:
            raise ValueError('timezone required')
        age = (dt.datetime.now(dt.timezone.utc) - stamp).total_seconds()
        return dict(fetched_at=fetched, age_seconds=round(age, 3), status='fresh' if 0 <= age <= max_age * 3600 else 'stale', max_age_hours=max_age)
    except (AttributeError, TypeError, ValueError):
        return dict(fetched_at=fetched, age_seconds=None, status='unknown', max_age_hours=max_age)


def _walk_safe_repo_path(target_path, root):
    """Lexically resolve target_path under root via lstat(), refusing symlinks or escapes."""
    try:
        parts = target_path.relative_to(root).parts
    except ValueError:
        return None, None, 'outside_scope'
    cursor = root
    mode = None
    for position, part in enumerate(parts):
        if part == '.':
            continue
        if part == '..':
            if cursor == root:
                return None, None, 'outside_scope'
            cursor = cursor.parent
            try:
                mode = cursor.lstat().st_mode
            except FileNotFoundError:
                return None, None, 'path_not_found_in_working_tree'
            continue
        cursor = cursor / part
        try:
            mode = cursor.lstat().st_mode
        except FileNotFoundError:
            return None, None, 'path_not_found_in_working_tree'
        if stat.S_ISLNK(mode):
            return None, None, 'unverifiable_symlink_not_followed'
        if position < len(parts) - 1 and not stat.S_ISDIR(mode):
            return None, None, 'unverifiable_local_path'
    if mode is None:
        try:
            mode = cursor.lstat().st_mode
        except FileNotFoundError:
            return None, None, 'path_not_found_in_working_tree'
    return cursor.relative_to(root).as_posix(), mode, None


def check_link(link, record, root, documents):
    """Check one locator in isolation, never following a local symlink.

    Walk lexical path components with lstat, including before '..', so a symlink
    cannot be hidden by normalization or redirect inspection outside the corpus.
    """
    check = dict(link=link, status='unverified_external')
    try:
        parsed = urlsplit(link)
    except (ValueError, TypeError):
        check['status'] = 'invalid_url'
        return check
    if parsed.scheme or parsed.netloc or record['source']['kind'] != 'document':
        return check
    try:
        target = ((root / record['source']['path']).parent / unquote(parsed.path)
                  if parsed.path else root / record['source']['path'])
        rel, _mode, err = _walk_safe_repo_path(target, root)
        if err is not None:
            check['status'] = err
            return check
        check['target'] = rel
        if rel not in documents:
            check['status'] = 'unverified_outside_document_scope'
        elif parsed.fragment and unquote(parsed.fragment) not in documents[rel]:
            check['status'] = 'anchor_not_found_in_supported_markdown'
        else:
            check['status'] = 'resolved_in_working_tree'
    except (OSError, RuntimeError, ValueError):
        # A bad URL, path, permission, loop or filesystem error affects this link
        # only. Do not expose arbitrary exception text or discard formal records.
        check['status'] = 'unverifiable_local_path'
    return check


def is_active_design_doc_path(rel_path):
    if tracked_markdown_excluded(rel_path):
        return False
    if rel_path.startswith(('doc/product/', 'doc/fiction/')):
        return False
    parts = Path(rel_path).parts
    if any(part.lower() in ('templates', 'examples', 'fixtures') for part in parts[:-1]):
        return False
    if rel_path.endswith('.design.md'):
        return True
    return rel_path.startswith('doc/') and parts[-1] == 'design.md'


def _build_declaration_anchor_lookup(doc_contents, records):
    """Map (doc_path, anchor_lower) -> set of declared O7-REQ-* IDs, inheriting onto child AC headings."""
    valid_declared = {r['id'] for r in records if r['role'] == 'declaration' and r['id'] != RESERVED_EXAMPLE_ID}
    anchor_map = {}
    doc_single_decl = {}
    decls_by_doc = {}
    decl_lines_by_doc = {}
    for rec in records:
        if rec['role'] != 'declaration' or rec['id'] not in valid_declared:
            continue
        dpath = rec['source'].get('path', '')
        if not dpath:
            continue
        decls_by_doc.setdefault(dpath, set()).add(rec['id'])
        if rec.get('line'):
            decl_lines_by_doc.setdefault(dpath, {}).setdefault(rec['line'], set()).add(rec['id'])
        if rec.get('anchor'):
            anchor_map.setdefault((dpath, rec['anchor'].lower()), set()).add(rec['id'])
    for dpath, tids in decls_by_doc.items():
        if len(tids) == 1:
            doc_single_decl[dpath] = set(tids)

    # Propagate declared Trace IDs within a section hierarchy to child headings (e.g. #### AC-*)
    # that do not declare a different Trace ID, strictly from formal declaration records (never Trace refs).
    for dpath, text in doc_contents.items():
        if dpath not in decls_by_doc:
            continue
        doc_decl_lines = decl_lines_by_doc.get(dpath, {})
        lines = clean_markdown(text)
        headings = []  # list of [level, set_of_anchors, set_of_trace_ids]
        counts = {}
        pending_anchors = []
        for idx, line in enumerate(lines, start=1):
            explicit_ids = [a.lower() for a in re.findall(r'<a\s+(?:name|id)=["\']([^"\']+)["\'][^>]*>', line, re.I)]
            if explicit_ids:
                pending_anchors.extend(explicit_ids)
                if headings and not re.match(r'^ {0,3}#{1,6}\s', line):
                    # Do not attach a pre-heading `<a id="...">` anchor to the previous heading;
                    # it belongs to the upcoming heading unless no heading follows.
                    pass
            heading = re.match(r'^ {0,3}(#{1,6})\s+(.+?)\s*#*$', line)
            if heading:
                level, title = len(heading[1]), heading[2]
                while headings and headings[-1][0] >= level:
                    headings.pop()
                base = slug(title)
                n = counts.get(base, 0)
                counts[base] = n + 1
                auto = (base + ('-' + str(n) if n else '')).lower()
                sec_anchors = set(pending_anchors) | {auto}
                pending_anchors = []
                direct = set()
                for anc in sec_anchors:
                    direct.update(anchor_map.get((dpath, anc), ()))
                inherited = set(direct)
                if not inherited and headings:
                    inherited = set(headings[-1][2])
                headings.append([level, sec_anchors, inherited])
                if inherited:
                    for anc in sec_anchors:
                        anchor_map.setdefault((dpath, anc), set()).update(inherited)
            else:
                line_decl_ids = doc_decl_lines.get(idx)
                if headings and line_decl_ids:
                    headings[-1][2] = set(line_decl_ids)
                    for anc in headings[-1][1]:
                        anchor_map[(dpath, anc)] = set(line_decl_ids)
    return valid_declared, anchor_map, doc_single_decl


def _extract_line_links(line, definitions):
    links = [m[1].strip('<>') for m in LINK.finditer(line)]
    for match in re.finditer(r'\[[^\]]+\]\[([^\]]+)\]', line):
        label = match[1]
        if label in definitions:
            links.append(definitions[label].strip('<>'))
    return list(dict.fromkeys(links))


def _resolve_code_link_or_path(raw, doc_path, root, is_repo_relative=False):
    try:
        parsed = urlsplit(raw)
    except (ValueError, TypeError):
        return None
    if parsed.scheme or parsed.netloc or not parsed.path:
        return None
    raw_path = unquote(parsed.path).rstrip('/')
    if not raw_path:
        return None
    target = (root / raw_path) if is_repo_relative else ((root / doc_path).parent / raw_path)
    rel, mode, err = _walk_safe_repo_path(target, root)
    if err is not None or rel is None or mode is None:
        return None
    if rel.lower().endswith('.md'):
        return None
    if not (rel.startswith(CODE_ENDPOINT_PREFIXES) or rel in ('crates', 'tools', 'scripts')):
        return None
    if stat.S_ISREG(mode):
        return rel, 'file'
    if stat.S_ISDIR(mode):
        return rel, 'directory'
    return None


def _resolve_upstream_decl_ids(link, doc_path, root, documents, anchor_map, doc_single_decl):
    try:
        parsed = urlsplit(link)
    except (ValueError, TypeError):
        return set()
    if parsed.scheme or parsed.netloc:
        return set()
    frag = unquote(parsed.fragment).lower() if parsed.fragment else ''
    if not parsed.path:
        return set(anchor_map.get((doc_path, frag), ())) if frag else set()
    target = (root / doc_path).parent / unquote(parsed.path)
    rel, _mode, err = _walk_safe_repo_path(target, root)
    if err is not None or rel not in documents:
        return set()
    if frag and (rel, frag) in anchor_map:
        return set(anchor_map[(rel, frag)])
    return set(doc_single_decl.get(rel, ()))


def build_derived_code_endpoints(doc_contents, records, documents, root):
    """Derive zero-invasion L2 (.design.md) -> L3 (crates/tools/scripts) reverse mappings."""
    valid_declared, anchor_map, doc_single_decl = _build_declaration_anchor_lookup(doc_contents, records)
    best_by_key = {}  # (code_path, trace_id, design_path) -> endpoint_dict

    for doc_path in sorted(doc_contents):
        if not is_active_design_doc_path(doc_path):
            continue
        lines = clean_markdown(doc_contents[doc_path])
        definitions = dict(re.findall(r'^\s*\[([^\]]+)\]:\s*(\S+)', '\n'.join(lines), re.M))

        headings = []
        counts = {}
        current_anchor = None
        pending_anchor = None
        section_anchors_by_primary = {}
        current_sec_anchors = set()
        line_meta = []  # (line_no, line, primary_anchor, sec_anchors, excluded)

        for i, line in enumerate(lines):
            explicit_ids = re.findall(r'<a\s+(?:name|id)=["\']([^"\']+)["\'][^>]*>', line, re.I)
            if explicit_ids:
                pending_anchor = explicit_ids[0]
                current_anchor = explicit_ids[0]
                current_sec_anchors.update(a.lower() for a in explicit_ids)
            heading = re.match(r'^ {0,3}(#{1,6})\s+(.+?)\s*#*$', line)
            if heading:
                level, title = len(heading[1]), heading[2]
                while headings and headings[-1][0] >= level:
                    headings.pop()
                headings.append((level, title))
                base = slug(title)
                n = counts.get(base, 0)
                counts[base] = n + 1
                auto = base + ('-' + str(n) if n else '')
                current_anchor = pending_anchor or auto
                current_sec_anchors = ({pending_anchor.lower()} if pending_anchor else set()) | {auto.lower()}
                section_anchors_by_primary[current_anchor] = set(current_sec_anchors)
                pending_anchor = None
            elif current_anchor and explicit_ids:
                section_anchors_by_primary.setdefault(current_anchor, set()).update(current_sec_anchors)

            excluded = any(
                EXAMPLE.search(title) and (
                    level > 1 or re.fullmatch(r'(?:examples?|templates?|samples?|示例|模板|样例)(?:\s*[:：].*)?', title, re.I)
                )
                for level, title in headings
            )
            line_meta.append((i + 1, line, current_anchor, set(current_sec_anchors), excluded))

        section_ids = {}
        local_anchor_ids = {}
        doc_all_ids = set()
        line_direct_ids = {}
        line_links_map = {}

        for line_no, line, primary_anchor, sec_anchors, excluded in line_meta:
            if excluded or not line.strip() or line.lstrip().startswith('>'):
                continue
            links = _extract_line_links(line, definitions)
            line_links_map[line_no] = links
            ids_here = {tid for tid in ID_RE.findall(line) if tid in valid_declared}
            for lnk in links:
                ids_here.update(_resolve_upstream_decl_ids(lnk, doc_path, root, documents, anchor_map, doc_single_decl))
            if ids_here:
                line_direct_ids[line_no] = set(ids_here)
                doc_all_ids.update(ids_here)
                if primary_anchor:
                    section_ids.setdefault(primary_anchor, set()).update(ids_here)
                for anc in sec_anchors:
                    local_anchor_ids.setdefault(anc, set()).update(ids_here)
                # Propagate demand-allocation row IDs to local `#fragment` targets on the same row.
                for lnk in links:
                    try:
                        p = urlsplit(lnk)
                    except (ValueError, TypeError):
                        continue
                    if not p.scheme and not p.netloc and p.fragment:
                        same_doc = not p.path
                        if not same_doc:
                            t_rel, _, t_err = _walk_safe_repo_path((root / doc_path).parent / unquote(p.path), root)
                            same_doc = (t_err is None and t_rel == doc_path)
                        if same_doc:
                            local_anchor_ids.setdefault(unquote(p.fragment).lower(), set()).update(ids_here)

        for line_no, line, primary_anchor, sec_anchors, excluded in line_meta:
            if excluded or not line.strip() or line.lstrip().startswith('>'):
                continue
            links = line_links_map.get(line_no, ())
            code_targets = []
            for lnk in links:
                resolved = _resolve_code_link_or_path(lnk, doc_path, root, is_repo_relative=False)
                if resolved is not None and resolved not in code_targets:
                    code_targets.append(resolved)
            for m_bare in BARE_REPO_CODE_RE.finditer(line):
                candidate = m_bare.group(0).rstrip(".,;:`')]>")
                resolved = _resolve_code_link_or_path(candidate, doc_path, root, is_repo_relative=True)
                if resolved is not None and resolved not in code_targets:
                    code_targets.append(resolved)
            if not code_targets:
                continue

            row_ids = set(line_direct_ids.get(line_no, ()))
            for lnk in links:
                try:
                    p = urlsplit(lnk)
                except (ValueError, TypeError):
                    continue
                if not p.scheme and not p.netloc and p.fragment:
                    same_doc = not p.path
                    if not same_doc:
                        t_rel, _, t_err = _walk_safe_repo_path((root / doc_path).parent / unquote(p.path), root)
                        same_doc = (t_err is None and t_rel == doc_path)
                    if same_doc:
                        row_ids.update(local_anchor_ids.get(unquote(p.fragment).lower(), ()))

            sec_ids = set(section_ids.get(primary_anchor, ()))
            for anc in sec_anchors:
                sec_ids.update(local_anchor_ids.get(anc, ()))

            bound_ids = set()
            scope = None
            if row_ids:
                bound_ids = row_ids
                scope = 'row_or_section'
            elif 1 <= len(sec_ids) <= 5:
                bound_ids = sec_ids
                scope = 'row_or_section'
            elif 1 <= len(doc_all_ids) <= 2:
                bound_ids = doc_all_ids
                scope = 'row_or_section'
            elif len(doc_all_ids) > 2:
                bound_ids = doc_all_ids
                scope = 'doc_level'

            if not bound_ids or scope is None:
                continue

            for code_path, target_kind in code_targets:
                for tid in sorted(bound_ids):
                    key = (code_path, tid, doc_path)
                    entry = dict(
                        code_path=code_path,
                        target_kind=target_kind,
                        trace_id=tid,
                        binding_scope=scope,
                        design_path=doc_path,
                        design_anchor=primary_anchor,
                        line=line_no,
                    )
                    prev = best_by_key.get(key)
                    if prev is None or (prev['binding_scope'] == 'doc_level' and scope == 'row_or_section'):
                        best_by_key[key] = entry

    return sorted(
        best_by_key.values(),
        key=lambda e: (e['code_path'], e['trace_id'], e['design_path'], e['line']),
    )


def build_index(root, github=None, repository=None, revision=None):
    root = Path(root).resolve()
    if not root.is_dir():
        raise ValueError('repository root must be an existing directory')
    commit = git_value(root, 'rev-parse', 'HEAD')
    local = dict(kind='repository', repository=repository, commit=commit,
                 requested_revision=revision, version_kind='working_tree',
                 dirty=bool(git_value(root, 'status', '--porcelain')) if commit else None,
                 scope='UTF-8 *.md files under root; excluded directories: ' + ', '.join(sorted(EXCLUDED)),
                 complete=True, errors=[], files=0, fetched_at=utc_now())
    records, diagnostics, documents, doc_contents = [], [], {}, {}
    def walk_error(exc):
        local['complete'] = False
        local['errors'].append(dict(reason=type(exc).__name__, path=str(exc.filename)))
    for directory, dirs, files in os.walk(root, onerror=walk_error, followlinks=False):
        dirs[:] = sorted(d for d in dirs if d not in EXCLUDED and not Path(directory, d).is_symlink())
        for filename in sorted(files):
            path = Path(directory, filename)
            if path.suffix.lower() != '.md':
                continue
            relative = path.relative_to(root).as_posix()
            if path.is_symlink():
                local['complete'] = False
                local['errors'].append(dict(path=relative, reason='symlink_not_followed'))
                continue
            try:
                content = path.read_text(encoding='utf-8')
            except (OSError, UnicodeError) as exc:
                local['complete'] = False
                local['errors'].append(dict(path=relative, reason=type(exc).__name__))
                continue
            source = dict(kind='document', path=relative, repository=repository, commit=commit,
                          version_kind='working_tree', sha256=hashlib.sha256(content.encode()).hexdigest())
            parsed = parse_markdown(content, source)
            documents[relative] = parsed['anchors']
            doc_contents[relative] = content
            records.extend(parsed['records'])
            diagnostics.extend(parsed['diagnostics'])
            local['files'] += 1
    gh_source = dict(kind='github', status='unavailable', complete=False, scope='Issue and PR bodies only; no comments or Project fields', reason='offline_not_requested')
    if github is not None:
        if repository and github.get('repository') != repository:
            raise ValueError('GitHub snapshot repository does not match local repository identity')
        if not isinstance(github.get('coverage', {}), dict) or not isinstance(github.get('records'), list):
            raise ValueError('invalid GitHub snapshot coverage or records')
        gh_source.update(repository=github.get('repository'), fetched_at=github.get('fetched_at'),
                         coverage=github.get('coverage', {}), freshness=snapshot_freshness(github),
                         index_delay='REST listing avoids search index; pagination is not a transactional snapshot',
                         reason=github.get('refresh_error'), known_links=github.get('known_links', []))
        coverage = github.get('coverage', {})
        if any(not isinstance(coverage.get(k, {}), dict) for k in ('issues', 'pull_requests')):
            raise ValueError('snapshot coverage scopes must be objects')
        complete = snapshot_complete(github)
        gh_source['complete'] = complete and gh_source['freshness']['status'] == 'fresh'
        gh_source['status'] = ('complete_in_snapshot_scope' if complete else 'partial') if gh_source['freshness']['status'] == 'fresh' else 'stale_or_unknown_snapshot'
        for item in github.get('records', []):
            if (not isinstance(item, dict) or item.get('kind') not in ('issue', 'pull_request')
                    or not isinstance(item.get('body', ''), (str, type(None)))
                    or not isinstance(item.get('url'), str) or not isinstance(item.get('number'), int)):
                diagnostics.append(diagnostic('invalid_github_record', 'Unsupported task record; not interpreted as a formal source.'))
                gh_source['complete'] = False
                gh_source['status'] = 'partial'
                continue
            source = {k: item.get(k) for k in ('kind', 'number', 'url', 'state', 'updated_at', 'merged_at', 'head_sha', 'title')}
            source.update(repository=github.get('repository'), fetched_at=github.get('fetched_at'), version_kind='github_snapshot')
            parsed = parse_markdown(item.get('body') or '', source)
            records.extend(parsed['records'])
            diagnostics.extend(parsed['diagnostics'])
    by_id = {}
    for record in records:
        by_id.setdefault(record['id'], []).append(record)
        record['locator'] = (record['source'].get('url') or record['source'].get('path', '')) + ('#' + record['anchor'] if record['anchor'] else '')
        record['link_checks'] = []
        for link in record['links']:
            check = check_link(link, record, root, documents)
            if check['status'] in ('path_not_found_in_working_tree', 'anchor_not_found_in_supported_markdown'):
                diagnostics.append(diagnostic('broken_locator', check['status'] + ': ' + link, record['source'], record['line'], 'within_local_scope'))
            elif check['status'] in ('invalid_url', 'unverifiable_local_path', 'unverifiable_symlink_not_followed'):
                diagnostics.append(diagnostic('unverifiable_locator', check['status'] + ': ' + link, record['source'], record['line']))
            record['link_checks'].append(check)
    for trace_id, matches in sorted(by_id.items()):
        declarations = [r for r in matches if r['role'] == 'declaration']
        if len(declarations) > 1:
            diagnostics.append(dict(code='duplicate_declaration', id=trace_id, certainty='confirmed_in_observed_sources',
                                    message='Multiple formal declarations; references are not counted.', locations=[r['locator'] for r in declarations]))
        elif not declarations:
            diagnostics.append(dict(code='unresolved_reference', id=trace_id, certainty='needs_review',
                                    message='No declaration observed in scanned sources; not a global missing claim.', locations=[r['locator'] for r in matches]))
    code_endpoints = build_derived_code_endpoints(doc_contents, records, documents, root)
    return dict(schema_version=SCHEMA_VERSION, generated_at=utc_now(), records=records,
                code_endpoints=code_endpoints,
                diagnostics=diagnostics, sources=[local, gh_source], documents=documents,
                interpretation='Shared IDs show association only, never acceptance, publication or completion. Context includes applicability and lifecycle text; no semantic successor inference.')


def _matches_code_query(endpoint_path, norm_query):
    if endpoint_path == norm_query or endpoint_path.startswith(norm_query + '/'):
        return True
    if norm_query.startswith(endpoint_path + '/'):
        return True
    if '/' not in norm_query:
        for prefix in ('crates/', 'tools/'):
            cand = prefix + norm_query
            if endpoint_path == cand or endpoint_path.startswith(cand + '/'):
                return True
    return False


def query_index(index, trace_id=None, document=None, task=None, code=None, include_doc_scoped=False):
    if sum(value is not None for value in (trace_id, document, task, code)) != 1:
        raise ValueError('choose exactly one of trace_id, document, task or code')
    if trace_id is not None and not FULL_ID.fullmatch(trace_id):
        raise ValueError('expected a complete lowercase O7-REQ-UUID-v4')
    code_summary = None
    if code is not None:
        norm_code = code.strip().replace('\\', '/').lstrip('./').rstrip('/')
        if not norm_code:
            raise ValueError('expected a non-empty root-relative code path or crate prefix')
        matched_ep = [ep for ep in index.get('code_endpoints', []) if _matches_code_query(ep['code_path'], norm_code)]
        high_ep = [ep for ep in matched_ep if ep['binding_scope'] == 'row_or_section']
        doc_ep = [ep for ep in matched_ep if ep['binding_scope'] == 'doc_level']
        active_ep = (high_ep + doc_ep) if include_doc_scoped else high_ep
        ids = sorted({ep['trace_id'] for ep in active_ep})
        design_pairs = {(ep['design_path'], ep['trace_id']) for ep in active_ep}
        selected = [
            r for r in index['records']
            if (r['source'].get('path'), r['id']) in design_pairs
            or (r['role'] == 'declaration' and r['id'] in ids)
        ]
        records = [r for r in index['records'] if r['id'] in ids]
        code_summary = dict(
            query_path=norm_code,
            include_doc_scoped=bool(include_doc_scoped),
            row_or_section_count=len(high_ep),
            doc_level_count=len(doc_ep),
            matched=active_ep,
        )
        found = bool(active_ep)
    elif trace_id:
        selected = [r for r in index['records'] if r['id'] == trace_id]
        ids = sorted({r['id'] for r in selected})
        records = selected
        id_ep = [ep for ep in index.get('code_endpoints', []) if ep['trace_id'] == trace_id]
        code_summary = dict(
            row_or_section=[ep for ep in id_ep if ep['binding_scope'] == 'row_or_section'],
            doc_level=[ep for ep in id_ep if ep['binding_scope'] == 'doc_level'],
        )
        found = bool(selected)
    else:
        selected = [r for r in index['records'] if (document is not None and r['source'].get('path') == document)
                    or (task is not None and r['source'].get('url') == task)]
        ids = sorted({r['id'] for r in selected})
        # Reverse query returns the whole associated chain plus exact originating hits.
        records = [r for r in index['records'] if r['id'] in ids]
        found = bool(selected)

    result = {k: v for k, v in index.items() if k not in ('records', 'documents', 'code_endpoints')}
    groups = dict(declarations=[], design_references=[], tasks=[], other_document_references=[])
    for record in records:
        if record['role'] == 'declaration':
            key = 'declarations'
        elif record['source']['kind'] in ('issue', 'pull_request'):
            key = 'tasks'
        elif record['source'].get('path', '').endswith('.design.md'):
            key = 'design_references'
        else:
            key = 'other_document_references'
        groups[key].append(record)
    result.update(records=records, groups=groups, grouping_basis='Explicit declaration/ref role; design filename suffix; Issue/PR source kind. No inferred product applicability.', ids=ids, matched_records=selected,
                  query=dict(trace_id=trace_id, document=document, task=task, code=code, include_doc_scoped=bool(include_doc_scoped) if code is not None else False),
                  outcome='found' if found else 'not_found_in_observed_sources',
                  coverage='partial' if any(not s.get('complete') for s in index['sources']) else 'complete_only_in_declared_snapshot_scopes')
    if code_summary is not None:
        result['code_endpoints'] = code_summary
    return result


def gh_error(result):
    """Do not echo gh stderr: it may contain tokens, URLs or credential details."""
    stderr = (result.stderr or '').lower()
    for terms, reason in [(['429', 'rate limit'], 'rate_limited'), (['401', '403', 'permission', 'forbidden'], 'permission_denied'), (['404', 'not found'], 'not_found_or_not_authorized')]:
        if any(term in stderr for term in terms):
            return reason
    return 'gh_request_failed_exit_' + str(result.returncode)


def snapshot_complete(snapshot):
    coverage = snapshot.get('coverage', {})
    known = snapshot.get('known_links', [])
    if not isinstance(coverage, dict) or any(not isinstance(coverage.get(k, {}), dict) for k in ('issues', 'pull_requests')):
        raise ValueError('snapshot coverage scopes must be objects')
    if not isinstance(known, list) or any(not isinstance(item, dict) for item in known):
        raise ValueError('snapshot known_links must be objects in a list')
    return all(coverage.get(k, {}).get('complete') is True for k in ('issues', 'pull_requests')) and all(
        item.get('status') in ('read', 'outside_requested_repository') for item in known)


def fetch_github(repository, runner=None, known_urls=()):
    """Read REST pages via existing gh auth; no search cap, writes or new grants."""
    if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.-]*/[A-Za-z0-9][A-Za-z0-9_.-]*', repository):
        raise ValueError('repository must be OWNER/REPO')
    runner = runner or subprocess.run
    snapshot = dict(schema_version=SCHEMA_VERSION, repository=repository, fetched_at=utc_now(), records=[], coverage={})
    items = {}
    def request(endpoint):
        try:
            result = runner(['gh', 'api', '--method', 'GET', endpoint], text=True, capture_output=True, timeout=30)
        except subprocess.TimeoutExpired:
            return None, 'timeout'
        except OSError:
            return None, 'gh_unavailable'
        if result.returncode:
            return None, gh_error(result)
        try:
            return json.loads(result.stdout), None
        except (ValueError, TypeError):
            return None, 'invalid_json_response'
    def retain(value, kind):
        if not isinstance(value, dict) or not isinstance(value.get('number'), int) or not isinstance(value.get('html_url', value.get('url')), str):
            return False
        if not isinstance(value.get('body'), (str, type(None))) or not isinstance(value.get('head') or {}, dict):
            return False
        if kind == 'issue' and value.get('pull_request'):
            return True
        item = dict(kind=kind, number=value['number'], url=value.get('html_url', value.get('url')),
                    body=value.get('body') or '', title=value.get('title'), state=value.get('state'),
                    updated_at=value.get('updated_at'), merged_at=value.get('merged_at'),
                    head_sha=(value.get('head') or {}).get('sha'))
        items[(kind, item['number'])] = item
        return True
    for name, endpoint, kind in [('issues', 'issues', 'issue'), ('pull_requests', 'pulls', 'pull_request')]:
        scope = dict(complete=False, pages=0, state_filter='all', endpoint='repos/' + repository + '/' + endpoint,
                     permissions='existing gh identity; visible records only, inaccessible records unknowable', errors=[])
        snapshot['coverage'][name] = scope
        page, seen = 1, set()
        while True:
            data, error = request(scope['endpoint'] + '?state=all&per_page=100&page=' + str(page))
            if error or not isinstance(data, list):
                scope['errors'].append(error or 'unexpected_response_shape')
                break
            fingerprint = hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()
            if data and fingerprint in seen:
                scope['errors'].append('repeated_page')
                break
            seen.add(fingerprint)
            scope['pages'] += 1
            valid = [retain(value, kind) for value in data]
            if not all(valid):
                scope['errors'].append('invalid_record')
                break
            if len(data) < 100:
                scope['complete'] = True
                break
            page += 1
    direct = []
    for url in sorted(set(known_urls)):
        match = TASK_URL.fullmatch(url)
        if not match or match[1] != repository:
            direct.append(dict(url=url, status='outside_requested_repository'))
            continue
        kind = 'issue' if match[2] == 'issues' else 'pull_request'
        endpoint = 'issues' if kind == 'issue' else 'pulls'
        data, error = request('repos/' + repository + '/' + endpoint + '/' + match[3])
        ok = not error and retain(data, kind)
        direct.append(dict(url=url, status='read' if ok else (error or 'invalid_record')))
    snapshot['known_links'] = direct
    snapshot['records'] = sorted(items.values(), key=lambda x: (x['kind'], x['number']))
    snapshot['completed_at'] = utc_now()
    return snapshot


def load_snapshot(path):
    value = json.loads(Path(path).read_text(encoding='utf-8'))
    if not isinstance(value, dict) or not isinstance(value.get('records'), list):
        raise ValueError('snapshot must be an object containing records')
    return value


def validate_cache_path(path, root):
    """Only a dedicated outside-root JSON cache is eligible for writes."""
    path, root = Path(path).absolute(), Path(root).resolve()
    try:
        path.resolve().relative_to(root)
    except ValueError:
        pass
    else:
        raise ValueError('--cache must be outside repository root; source files are never overwritten')
    if path.is_symlink():
        raise ValueError('refusing a symlink cache')
    if path.suffix.lower() != '.json':
        raise ValueError('--cache must use a dedicated .json file')
    return path


def write_cache(path, snapshot, root):
    """Atomically replace only an explicitly selected derived cache."""
    path = validate_cache_path(path, root)
    if path.exists():
        previous = load_snapshot(path)
        if not isinstance(previous.get('coverage'), dict) or not previous.get('repository') or not previous.get('fetched_at'):
            raise ValueError('existing cache is not a recognized GitHub trace snapshot')
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temp = tempfile.mkstemp(prefix='.trace-cache-', dir=path.parent)
    try:
        with os.fdopen(fd, 'w', encoding='utf-8') as stream:
            json.dump(snapshot, stream, ensure_ascii=False, indent=2)
            stream.write('\n')
        os.replace(temp, path)
    finally:
        if os.path.exists(temp):
            os.unlink(temp)


def git_bytes(root, *args):
    try:
        result = subprocess.run(['git', '-C', str(root), *args], capture_output=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ValueError('git command failed: ' + type(exc).__name__) from exc
    if result.returncode != 0:
        raise ValueError('git command failed: ' + ' '.join(args[:2]))
    return result.stdout


def git_name_status(root, *args):
    tokens = git_bytes(root, 'diff', '--name-status', '--no-renames', '-z', *args, '--').split(b'\0')
    if tokens[-1:] == [b'']:
        tokens.pop()
    if len(tokens) % 2:
        raise ValueError('malformed git diff name-status output')
    return {tokens[i + 1].decode('utf-8', 'surrogateescape'): tokens[i].decode('ascii', 'replace')
            for i in range(0, len(tokens), 2)}


def read_git_blobs(root, oids):
    unique = list(dict.fromkeys(oids))
    if not unique:
        return {}
    try:
        proc = subprocess.run(
            ['git', '-C', str(root), 'cat-file', '--batch'],
            input=('\n'.join(unique) + '\n').encode('ascii'),
            capture_output=True,
            timeout=30,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ValueError('git cat-file failed: ' + type(exc).__name__) from exc
    if proc.returncode != 0:
        raise ValueError('git cat-file --batch failed')
    stream = io.BytesIO(proc.stdout)
    blobs = {}
    for oid in unique:
        header = stream.readline()
        if not header:
            raise ValueError('unexpected EOF from git cat-file --batch')
        parts = header.decode('ascii', 'replace').strip().split()
        if len(parts) < 3 or parts[1] == 'missing':
            raise ValueError('missing git object: ' + oid)
        size = int(parts[2])
        data = stream.read(size)
        trailing = stream.read(1)
        if len(data) != size or trailing != b'\n':
            raise ValueError('truncated git object payload: ' + oid)
        blobs[oid] = data
    return blobs


def tracked_markdown_excluded(rel_path):
    parts = Path(rel_path).parts
    if not parts or not rel_path.lower().endswith('.md'):
        return True
    if parts[:2] == ('doc', 'devlog'):
        return True
    return any(part in CHECK_EXCLUDED_DIRS for part in parts[:-1])


def check_tracked(root, head=None, worktree=False):
    """Run offline deterministic Trace ID checks strictly on tracked Git Markdown files.

    Never reads untracked files or caches. Fails only on deterministic errors:
    invalid_id, ambiguous_declaration, duplicate_declaration, example_id_used.
    """
    root = Path(root).resolve()
    if not root.is_dir():
        raise ValueError('repository root must be an existing directory')
    head_ref = head or 'HEAD'
    head_oid = git_bytes(root, 'rev-parse', '--verify', head_ref + '^{commit}').decode('ascii').strip()

    tree_entries = {}
    for entry in git_bytes(root, 'ls-tree', '-r', '-z', head_oid).split(b'\0'):
        if not entry:
            continue
        meta, raw_path = entry.split(b'\t', 1)
        meta_parts = meta.decode('ascii').split()
        if len(meta_parts) >= 3:
            tree_entries[raw_path.decode('utf-8', 'surrogateescape')] = (meta_parts[0], meta_parts[2])

    staged = git_name_status(root, '--cached', head_oid) if worktree else {}
    unstaged = git_name_status(root) if worktree else {}

    candidates = sorted(
        path for path in (set(tree_entries) | set(staged) | set(unstaged))
        if not tracked_markdown_excluded(path)
    )

    # Identify which committed blobs we need to batch-read from Git.
    needed_oids = []
    staged_paths = []
    worktree_paths = []
    committed_paths = []

    for path in candidates:
        if worktree and path in unstaged:
            if unstaged[path].startswith('D'):
                continue
            worktree_paths.append(path)
        elif worktree and path in staged:
            if staged[path].startswith('D'):
                continue
            staged_paths.append(path)
        elif path in tree_entries:
            mode, oid = tree_entries[path]
            if mode == '120000':
                continue
            committed_paths.append((path, oid))
            needed_oids.append(oid)

    blobs = read_git_blobs(root, needed_oids)
    contents = {}
    for path, oid in committed_paths:
        contents[path] = blobs[oid].decode('utf-8')

    for path in staged_paths:
        stage_raw = git_bytes(root, 'ls-files', '--stage', '-z', '--', path).split(b'\0')
        entries = [r.split(b'\t', 1)[0].split() for r in stage_raw if r]
        if len(entries) != 1 or entries[0][2] != b'0':
            raise ValueError('unresolved git index entry: ' + path)
        if entries[0][0] == b'120000':
            continue
        contents[path] = git_bytes(root, 'show', ':' + path).decode('utf-8')

    for path in worktree_paths:
        full_path = root / path
        if full_path.is_symlink() or not full_path.is_file():
            continue
        contents[path] = full_path.read_text(encoding='utf-8')

    records, errors, suppressed_non_blocking = [], [], 0
    for path in sorted(contents):
        content = contents[path]
        if 'Trace ' not in content and 'Trace-' not in content:
            continue
        source = dict(kind='document', path=path, commit=head_oid,
                      version_kind='tracked_worktree' if worktree else 'git_tree',
                      sha256=hashlib.sha256(content.encode('utf-8')).hexdigest())
        parsed = parse_markdown(content, source)
        for item in parsed['diagnostics']:
            if item['code'] in DETERMINISTIC_ERROR_CODES:
                errors.append(item)
            else:
                suppressed_non_blocking += 1
        for record in parsed['records']:
            record['locator'] = path + ('#' + record['anchor'] if record['anchor'] else '')
            records.append(record)
            if record['id'] == RESERVED_EXAMPLE_ID and path not in EXAMPLE_ID_ALLOWED_PATHS:
                errors.append(diagnostic(
                    'example_id_used',
                    'Reserved specification example Trace ID cannot be used in formal Trace ID/refs fields.',
                    source,
                    record['line'],
                    'confirmed_in_observed_sources',
                ))

    by_id = {}
    for record in records:
        by_id.setdefault(record['id'], []).append(record)
    for trace_id, matches in sorted(by_id.items()):
        declarations = [r for r in matches if r['role'] == 'declaration']
        if len(declarations) > 1:
            errors.append(dict(
                code='duplicate_declaration',
                id=trace_id,
                certainty='confirmed_in_observed_sources',
                message='Multiple formal declarations; references are not counted.',
                locations=[r['locator'] for r in declarations],
            ))

    return dict(
        schema_version=SCHEMA_VERSION,
        generated_at=utc_now(),
        mode='tracked_deterministic_check',
        head=head_oid,
        worktree=worktree,
        files_scanned=len(contents),
        records_count=len(records),
        ok=len(errors) == 0,
        errors=errors,
        suppressed_non_blocking_count=suppressed_non_blocking,
    )


def render_check_text(result):
    if result['ok']:
        return (
            f"requirement-trace check: OK ({result['files_scanned']} tracked markdown files, "
            f"{result['records_count']} formal records, 0 deterministic errors)"
        )
    lines = []
    for err in result['errors']:
        if 'locations' in err:
            loc = ', '.join(err['locations'])
            lines.append(f"requirement-trace check: ERROR [{err['code']}] {err.get('id', '')} ({loc}): {err['message']}")
        else:
            src = (err.get('source') or {}).get('path', '<unknown>')
            line = err.get('line')
            loc = f'{src}:{line}' if line is not None else src
            lines.append(f"requirement-trace check: ERROR [{err['code']}] {loc}: {err['message']}")
    lines.append(f"requirement-trace check: FAILED ({len(result['errors'])} deterministic error(s))")
    return '\n'.join(lines)


def render_text(result):
    lines = ['Trace query: ' + result.get('outcome', 'rebuilt derived index'), result['interpretation']]
    for source in result['sources']:
        lines.append('Source: ' + json.dumps(source, ensure_ascii=False, sort_keys=True))
    groups = result.get('groups', {'observed_records': result['records']})
    for name, records in groups.items():
        lines.append('\n' + name + ' (' + str(len(records)) + ')')
        for record in records:
            lines.append(record['id'] + ' ' + record['role'] + ' ' + record['locator'] + ':' + str(record['line']))
            lines.append(record['context'])
            for check in record.get('link_checks', []):
                lines.append('  Link: ' + check['link'] + ' [' + check['status'] + ']')
    code_ep = result.get('code_endpoints')
    if isinstance(code_ep, dict):
        if 'matched' in code_ep:
            lines.append(
                f"\ncode_endpoints ({len(code_ep['matched'])}; "
                f"row_or_section={code_ep['row_or_section_count']}, doc_level={code_ep['doc_level_count']})"
            )
            for ep in code_ep['matched']:
                anchor_sfx = ('#' + ep['design_anchor']) if ep.get('design_anchor') else ''
                lines.append(
                    f"{ep['code_path']} -> {ep['trace_id']} [{ep['binding_scope']}] "
                    f"via {ep['design_path']}{anchor_sfx}:{ep['line']}"
                )
        elif 'row_or_section' in code_ep:
            high_list = code_ep['row_or_section']
            doc_list = code_ep.get('doc_level', [])
            lines.append(
                f"\ncode_endpoints (row_or_section={len(high_list)}, doc_level={len(doc_list)})"
            )
            for ep in high_list:
                anchor_sfx = ('#' + ep['design_anchor']) if ep.get('design_anchor') else ''
                lines.append(
                    f"  {ep['code_path']} [{ep['binding_scope']}] via {ep['design_path']}{anchor_sfx}:{ep['line']}"
                )
    for item in result['diagnostics']:
        lines.append('Diagnostic: ' + json.dumps(item, ensure_ascii=False, sort_keys=True))
    return '\n'.join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', default='.', help='local checkout or exported Markdown corpus (read-only)')
    parser.add_argument('--repository', help='source repository identity OWNER/REPO')
    parser.add_argument('--revision', help='claimed source revision, kept separately from detected checkout HEAD')
    parser.add_argument('--format', choices=['json', 'text'], default='text')
    group = parser.add_mutually_exclusive_group()
    group.add_argument('--github-snapshot', help='offline JSON snapshot; does not contact GitHub')
    group.add_argument('--github', metavar='OWNER/REPO', help='opt in to read-only gh REST listing, all states and pages')
    parser.add_argument('--known-url', action='append', default=[], help='read this known issue/PR URL directly with --github')
    parser.add_argument('--cache', help='explicit derived GitHub cache outside repository; optional')
    parser.add_argument('--refresh', action='store_true', help='refresh --github cache; keep old records on failure')
    parser.add_argument('--max-age', type=float, default=24, help='cache freshness in hours (default 24)')
    sub = parser.add_subparsers(dest='command', required=True)
    query = sub.add_parser('query', help='exact complete ID query')
    query.add_argument('id')
    reverse = sub.add_parser('reverse', help='document, task, or code path to associated IDs and source chains')
    selector = reverse.add_mutually_exclusive_group(required=True)
    selector.add_argument('--document', help='exact root-relative Markdown path')
    selector.add_argument('--task', help='exact GitHub task URL')
    selector.add_argument('--code', help='root-relative code/test path or crate/directory prefix derived from Layer-2 design links')
    reverse.add_argument('--include-doc-scoped', action='store_true', help='include doc_level soft code bindings when using reverse --code')
    sub.add_parser('rebuild', help='rebuild the derived index to stdout; never edits sources')
    check = sub.add_parser('check', help='offline deterministic Trace ID check over tracked Git Markdown files')
    check.add_argument('--head', help='Git commit ref/OID to inspect (default: HEAD)')
    check.add_argument('--worktree', action='store_true', help='overlay staged and unstaged changes to tracked files (never reads untracked files)')
    args = parser.parse_args(argv)
    if args.command == 'check' and (args.github or args.github_snapshot or args.cache or args.refresh or args.known_url):
        parser.error('check is strictly offline and does not accept GitHub/cache options')
    if args.command == 'reverse' and args.include_doc_scoped and not args.code:
        parser.error('--include-doc-scoped is only valid with reverse --code')
    if args.refresh and not args.github:
        parser.error('--refresh requires --github')
    if args.known_url and not args.github:
        parser.error('--known-url requires --github')
    if args.github_snapshot and args.cache:
        parser.error('choose --github-snapshot or --cache')
    if not math.isfinite(args.max_age) or args.max_age < 0:
        parser.error('--max-age must be finite and nonnegative')
    try:
        if args.command == 'check':
            result = check_tracked(args.root, head=args.head, worktree=args.worktree)
            print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True) if args.format == 'json' else render_check_text(result))
            return 0 if result['ok'] else 1
        if args.command == 'query' and not FULL_ID.fullmatch(args.id):
            raise ValueError('expected a complete lowercase O7-REQ-UUID-v4')
        if args.cache:
            validate_cache_path(args.cache, args.root)
        old = load_snapshot(args.cache) if args.cache and Path(args.cache).exists() else None
        if old and args.github and old.get('repository') != args.github:
            raise ValueError('cache repository does not match --github')
        github = load_snapshot(args.github_snapshot) if args.github_snapshot else old
        if args.github and (github is None or args.refresh or args.known_url or (args.command == 'reverse' and args.task)):
            known = list(args.known_url)
            if args.command == 'reverse' and args.task:
                known.append(args.task)
            # Follow existing task links in local formal context, same repository only.
            local = build_index(args.root, repository=args.repository or args.github, revision=args.revision)
            known.extend(link for r in local['records'] for link in r['links'] if TASK_URL.fullmatch(link))
            fresh = fetch_github(args.github, known_urls=known)
            if old and not snapshot_complete(fresh):
                github = dict(old)
                github['refresh_error'] = dict(at=fresh['fetched_at'], coverage=fresh['coverage'], known_links=fresh.get('known_links', []), reason='refresh_incomplete_previous_snapshot_preserved')
            else:
                github = fresh
                if args.cache:
                    write_cache(args.cache, github, args.root)
        index = build_index(args.root, github, args.repository or args.github or (github or {}).get('repository'), args.revision)
        if github:
            gh_source = index['sources'][1]
            gh_source['freshness'] = snapshot_freshness(github, args.max_age)
            if gh_source['freshness']['status'] != 'fresh':
                gh_source['complete'] = False
                gh_source['status'] = 'stale_or_unknown_snapshot'
            elif gh_source['status'] == 'stale_or_unknown_snapshot':
                gh_source['complete'] = snapshot_complete(github)
                gh_source['status'] = 'complete_in_snapshot_scope' if gh_source['complete'] else 'partial'
            if github.get('refresh_error'):
                index['sources'][1]['complete'] = False
                index['sources'][1]['status'] = 'partial_previous_snapshot'
        result = index if args.command == 'rebuild' else query_index(
            index,
            trace_id=args.id if args.command == 'query' else None,
            document=args.document if args.command == 'reverse' else None,
            task=args.task if args.command == 'reverse' else None,
            code=args.code if args.command == 'reverse' else None,
            include_doc_scoped=args.include_doc_scoped if args.command == 'reverse' else False,
        )
        print(json.dumps(result, ensure_ascii=False, indent=2, sort_keys=True) if args.format == 'json' else render_text(result))
        return 0
    except (OSError, ValueError, TypeError, KeyError) as exc:
        # No credential values or arbitrary subprocess stderr are included.
        print(json.dumps(dict(error='input_or_source_error', message=(type(exc).__name__ if isinstance(exc, OSError) else str(exc))), ensure_ascii=False), file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
