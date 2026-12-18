"""Read-only local input capture and private Git trees for the shared planner."""
import errno
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tarfile
import tomllib
import unicodedata


class Blocked(ValueError):
    pass


_WS_RE = re.compile(r"\s+")
_BSTEP_RE = re.compile(r"/\*|\*/")
_RAW_RE = re.compile(r'(?:br|cr|r)(#*)"')
_SBODY_RE = re.compile(r'(?:[^"\\]|\\.)*"', re.DOTALL)
_FIDENT_RE = re.compile(r"(?:r#)?(?:[^\W\d]|_)\w*")
_SUF_RE = re.compile(r"(?:[^\W\d]|_)\w*")
_NUM_RE = re.compile(r"[0-9][0-9_]*(?:\.[0-9_]+)?(?:[eE][+-]?[0-9_]+)?")
_CHR_RE = re.compile(r"(?:b)?'(?:[^'\\\r\n]|\\(?:[nrt0\\'\"]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}))'")
_PSTR_RE = re.compile(r'(?:b|c)?"([^"\\\r\n]*)"')
_PARG_RE = re.compile(r'"([^"\\\r\n]*)"')
_CENV_RE = re.compile(r'concat!\(env!\("(CARGO_MANIFEST_DIR|OUT_DIR)",?\),"([^"\\\r\n]+)",?\)')


def rust_literal_path(value):
    plain = re.fullmatch(r'"([^"\\]+)"', value)
    raw = re.fullmatch(r'r(#+)"(.*)"\1', value)
    if value.startswith('r"') and value.endswith('"'):
        return value[2:-1]
    if plain:
        return plain.group(1)
    if raw:
        return raw.group(2)
    return None


def rust_source_inputs(source, return_tokens=False, with_module_paths=False, with_module_safety=False):
    """Standalone pure-stdlib Rust lexical scanner for local referenced-input closure."""
    tokens = []
    pos, slen = 0, len(source)

    def add_lit(kind, s, e):
        if e < slen and (source[e] == "_" or source[e].isalpha() or not source[e].isascii()) and (m := _SUF_RE.match(source, e)):
            e = m.end()
            if e < slen and not source[e].isascii():
                while e < slen and ("_" + source[e]).isidentifier():
                    e += 1
            kind = "suffixed_literal"
        tokens.append((kind, source[s:e], s))
        return e

    while pos < slen:
        if ws := _WS_RE.match(source, pos):
            pos = ws.end()
            if pos >= slen:
                break
        start, ch = pos, source[pos]
        if ch == "/" and source.startswith("//", pos):
            nl = source.find("\n", pos + 2)
            pos = slen if nl < 0 else nl + 1
        elif ch == "/" and source.startswith("/*", pos):
            depth, pos = 1, pos + 2
            while depth:
                if (step := _BSTEP_RE.search(source, pos)) is None:
                    raise ValueError("unterminated Rust block comment")
                depth, pos = depth + (1 if step.group(0) == "/*" else -1), step.end()
        elif ch in ("r", "b", "c") and (raw := _RAW_RE.match(source, pos)):
            cd = '"' + raw.group(1)
            if (end := source.find(cd, raw.end())) < 0:
                raise ValueError("unterminated Rust raw string")
            pos = add_lit("string", start, end + len(cd))
        elif ch == '"' or (ch in ("b", "c") and pos + 1 < slen and source[pos + 1] == '"'):
            if (body := _SBODY_RE.match(source, (pos if ch == '"' else pos + 1) + 1)) is None:
                raise ValueError("unterminated Rust string")
            pos = add_lit("string", start, body.end())
        elif (ch == "'" or (ch == "b" and pos + 1 < slen and source[pos + 1] == "'")) and (cm := _CHR_RE.match(source, pos)):
            pos = add_lit("character", start, cm.end())
        elif "0" <= ch <= "9":
            pos = add_lit("number", start, _NUM_RE.match(source, pos).end())
        elif (ch == "_" or ("a" <= ch <= "z") or ("A" <= ch <= "Z") or not ch.isascii()) and (im := _FIDENT_RE.match(source, pos)):
            pos = im.end()
            if pos < slen and not source[pos].isascii():
                while pos < slen and ("_" + source[pos]).isidentifier():
                    pos += 1
            tokens.append(("identifier", source[start:pos], start))
        else:
            tokens.append(("punctuation", ch, pos))
            pos += 1

    closing, stack, pairs = {}, [], {")": "(", "]": "[", "}": "{"}
    for idx, (kind, val, _) in enumerate(tokens):
        if kind == "punctuation" and val in ("(", "[", "{"):
            stack.append(idx)
        elif kind == "punctuation" and val in pairs:
            if not stack or tokens[stack[-1]][1] != pairs[val]:
                raise ValueError("unbalanced Rust token delimiters")
            closing[stack.pop()] = idx
    if stack:
        raise ValueError("unclosed Rust token delimiter")
    if return_tokens:
        return tokens, closing

    literals, lit_tokens, calls = [], [], []
    for idx, (kind, val, start) in enumerate(tokens):
        if kind == "string":
            prev = len(literals)
            if lm := _PSTR_RE.fullmatch(val):
                literals.append(lm.group(1))
            elif rm := _RAW_RE.match(val):
                literals.append(val[rm.end() : -(len(rm.group(1)) + 1)])
            if with_module_safety and len(literals) != prev:
                lit_tokens.append((idx, literals[-1]))
        name = val.removeprefix("r#")
        if kind != "identifier" or name not in ("include", "include_str", "include_bytes") or idx + 1 >= len(tokens) or tokens[idx + 1][1] != "!":
            continue
        end, cur, ns = closing.get(idx + 2), idx - 1, []
        call = {"macro": name, "kind": "unknown", "path": None, "line": source.count("\n", 0, start) + 1,
                "expression": source[start : tokens[end][2] + 1] if end is not None else val + "!"}
        while cur > 0 and tokens[cur - 1][1] == tokens[cur][1] == ":" and cur - 2 >= 0 and tokens[cur - 2][0] == "identifier":
            ns.append(tokens[cur - 2][1].removeprefix("r#"))
            cur -= 3
        if cur > 0 and tokens[cur - 1][1] == tokens[cur][1] == ":":
            cur -= 2
        qual = ((idx > 1 and tokens[idx - 2][1] == tokens[idx - 1][1] == ":" and ns not in (["std"], ["core"])) or (cur >= 0 and tokens[cur][1] == "$"))
        if end is not None and not qual:
            args = tokens[idx + 3 : end]
            args = args[:-1] if (args and args[-1][1] == ",") else args
            expr = "".join(t[1] for t in args)
            if len(args) == 1 and (pm := _PARG_RE.fullmatch(expr)):
                call.update(kind="literal", path=pm.group(1))
            elif cm := _CENV_RE.fullmatch(expr):
                call.update(kind="manifest" if cm.group(1) == "CARGO_MANIFEST_DIR" else "generated", path=cm.group(2))
        calls.append(call)
    if not with_module_paths:
        return literals, calls
    uncertain = False
    for idx, (_, tok, _) in enumerate(tokens[:-1]):
        if tok == "#" and idx + 1 in closing and tokens[idx + 1][1] == "[":
            vals = tuple(v.removeprefix("r#") if k == "identifier" else v for k, v, _ in tokens[idx + 2 : closing[idx + 1]])
            cur = closing[idx + 1] + 1
            while cur < len(tokens) and tokens[cur][1] not in ("mod", "{", "}", ";"):
                cur = closing[cur + 1] + 1 if (tokens[cur][1] == "#" and cur + 1 in closing) else cur + 1
            inl = bool(vals) and vals[0] == "path" and cur + 2 < len(tokens) and tokens[cur][1] == "mod" and tokens[cur + 2][1] == "{"
            uncertain |= bool(vals) and ((vals[0] == "path" and (len(vals) != 3 or vals[1] != "=" or rust_literal_path(vals[2]) is None)) or (vals[0] == "cfg_attr" and "path" in vals) or inl)
    if not with_module_safety:
        return literals, calls, uncertain
    m_ranges = [(s, e) for s, e in closing.items() if (s and tokens[s - 1][1] == "!") or (s > 1 and tokens[s - 2][1] == "!" and tokens[s - 1][0] == "identifier")]
    opaque = any(idx + 2 >= len(tokens) or tokens[idx + 1][0] != "identifier" or tokens[idx + 2][1] not in (";", "{") or any(s < idx < e for s, e in m_ranges) for idx, (k, t, _) in enumerate(tokens) if k == "identifier" and t == "mod")
    inc_set = {"include", "include_str", "include_bytes"}
    for idx, (kind, tok, _) in enumerate(tokens):
        if tok == "use":
            eu = next((j for j in range(idx + 1, len(tokens)) if tokens[j][1] == ";"), len(tokens))
            opaque |= any(v.removeprefix("r#") in inc_set for k, v, _ in tokens[idx + 1 : eu] if k == "identifier")
        opaque |= (kind == "identifier" and tok.removeprefix("r#") in inc_set and (idx + 1 >= len(tokens) or tokens[idx + 1][1] != "!") and any(s < idx < e for s, e in m_ranges)) or (tok == "$" and idx + 2 < len(tokens) and tokens[idx + 1][0] == "identifier" and tokens[idx + 2][1] == "!") or (kind == "identifier" and (tok == "macro" or (not tok.isascii() and unicodedata.normalize("NFC", tok) != tok)))
    data_lits = [lv for idx, lv in lit_tokens if not (idx >= 4 and idx + 1 < len(tokens) and [v for _, v, _ in tokens[idx - 4 : idx]] == ["#", "[", "path", "="] and tokens[idx + 1][1] == "]") and not (idx >= 3 and idx + 1 < len(tokens) and [v for _, v, _ in tokens[idx - 3 : idx]] == ["include", "!", "("] and tokens[idx + 1][1] in (",", ")"))]
    return literals, calls, uncertain, opaque, tuple(data_lits)


class _BuiltinRustScanner:
    rust_literal_path = staticmethod(rust_literal_path)
    rust_source_inputs = staticmethod(rust_source_inputs)


def environment():
    # A caller's alternate index/object store, replace refs or injected Git
    # configuration must not retarget the source or the local trust anchor.
    env = {key: value for key, value in os.environ.items() if not key.startswith('GIT_')}
    env.update(GIT_OPTIONAL_LOCKS='0', GIT_NO_REPLACE_OBJECTS='1')
    return env


def git(root, *args, data=None, env=None):
    try:
        return subprocess.check_output(
            ['git', '-C', str(root), '-c', 'core.fsmonitor=false', '-c', 'core.filemode=true', *args],
            input=data, stderr=subprocess.PIPE, env=env or environment(), timeout=30)
    except (OSError, subprocess.SubprocessError) as error:
        detail = getattr(error, 'stderr', b'').decode('utf-8', 'replace').strip()
        raise Blocked(f'git {args[0]} failed: {detail or error}') from error


def commit(root, ref):
    if not ref or ref.startswith('-'):
        raise Blocked('invalid revision')
    return git(root, 'rev-parse', '--verify', '--end-of-options', ref + '^{commit}').decode().strip()


def baseline(root, requested):
    head, anchor = commit(root, 'HEAD'), commit(root, 'refs/remotes/origin/main')
    if requested:
        base = commit(root, requested)
    else:
        bases = git(root, 'merge-base', '--all', head, anchor).decode().splitlines()
        if len(bases) != 1:
            raise Blocked('HEAD and local origin/main must have one unique merge base')
        base = bases[0]
    try:
        git(root, 'merge-base', '--is-ancestor', base, anchor)
    except Blocked as error:
        raise Blocked('base is not a trusted ancestor of local origin/main') from error
    return head, anchor, base


def paths(blob):
    return [os.fsdecode(value) for value in blob.split(b'\0') if value]


def changes(root, origin, *comparison):
    records = paths(git(root, 'diff', '--no-ext-diff', '--no-textconv', '--name-status',
                        '-z', '--find-renames', '--find-copies', *comparison, '--'))
    result = []
    index = 0
    while index < len(records):
        status, path = records[index:index + 2]
        index += 2
        entry = dict(origin=origin, status=status, path=path)
        if status[0] in 'RC':
            entry.update(old_path=path, path=records[index])
            index += 1
        result.append(entry)
    return result


def file_bytes(root, path):
    target = root / path
    try:
        details = target.lstat()
    except FileNotFoundError:
        return None
    # Never follow a directory symlink to capture an unrelated external tree.
    if any(parent.is_symlink() for parent in target.parents if parent != root and root in parent.parents):
        raise Blocked(f'symlink directory input is unsupported: {path!r}')
    if stat.S_ISLNK(details.st_mode):
        raise Blocked(f'symlink input is unsupported until its transitive read set is audited: {path!r}')
    if not stat.S_ISREG(details.st_mode):
        raise Blocked(f'nonregular input is unsupported: {path!r}')
    if not details.st_mode & 0o444:
        raise Blocked(f'unreadable input: {path!r}')
    return ('100755' if details.st_mode & 0o111 else '100644'), target.read_bytes()


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def blob_oid(data):
    return hashlib.sha1(b'blob ' + str(len(data)).encode() + b'\0' + data).hexdigest()


def capture(root, base, extra=()):
    head = commit(root, 'HEAD')
    flags = paths(git(root, 'ls-files', '-v', '-z'))
    if any(not entry or entry[0] == 'S' or entry[0].islower() for entry in flags):
        raise Blocked('assume-unchanged and skip-worktree inputs are unsupported')
    if git(root, 'ls-files', '--unmerged', '-z'):
        raise Blocked('unmerged index entries')
    index_path = Path(os.fsdecode(git(root, 'rev-parse', '--git-path', 'index').rstrip(b'\n')))
    if not index_path.is_absolute():
        index_path = root / index_path
    index_before = index_path.read_bytes()
    refs_before = git(root, 'show-ref', '--head', '-d')
    entries = {}
    for record in git(root, 'ls-files', '--stage', '-z').split(b'\0'):
        if not record:
            continue
        identity, raw_path = record.split(b'\t', 1)
        mode, oid, stage = identity.decode().split()
        if stage != '0' or set(oid) == {'0'}:
            raise Blocked('unresolved or intent-to-add index entry')
        entries[os.fsdecode(raw_path)] = (mode, oid)
    untracked = paths(git(root, 'ls-files', '--others', '--exclude-standard', '-z'))
    observed = set(entries) | set(untracked) | set(extra)
    # Baseline checkers explicitly walk these directories, including ignored
    # documents/skills. Generated Python bytecode is not a checker input.
    for relative in ('doc', '.agents/skills', 'skills', 'scripts'):
        start = root / relative
        if not start.is_dir():
            continue
        for directory, dirs, names in os.walk(start, followlinks=False):
            if Path(directory).is_symlink() or any((Path(directory) / name).is_symlink() for name in dirs):
                raise Blocked(f'symlink directory in baseline read scope: {directory}')
            dirs[:] = [name for name in dirs if name != '__pycache__']
            for name in names:
                if not name.endswith(('.pyc', '.pyo')):
                    observed.add((Path(directory) / name).relative_to(root).as_posix())
    files, submodules = {}, {}
    for path in sorted(observed):
        if entries.get(path, (None,))[0] == '160000':
            # Submodules are not traversed by this entry. A changed checkout
            # cannot be represented by its recorded gitlink alone.
            status = git(root, 'status', '--porcelain=v1', '--ignore-submodules=none', '--', path)
            if status:
                raise Blocked(f'dirty or uninitialized changed submodule: {path}')
            submodules[path] = entries[path]
            continue
        value = file_bytes(root, path)
        if value is not None:
            files[path] = value
    attributes = git(root, 'check-attr', '-z', '--stdin', 'filter', 'working-tree-encoding',
                     data=b''.join(os.fsencode(path) + b'\0' for path in sorted(observed)))
    attrs = paths(attributes)
    for index in range(0, len(attrs), 3):
        if attrs[index + 2] not in ('unspecified', 'unset'):
            raise Blocked(f'unsupported Git content transformation: {attrs[index]!r} ({attrs[index + 1]})')
    origins = changes(root, 'committed', base, head)
    origins += changes(root, 'staged', '--cached', head)
    # Compare raw bytes to the index, not Git's filtered worktree view. EOL
    # normalization must not erase input that the real checker/compiler reads.
    for path, (mode, oid) in entries.items():
        if mode == '160000':
            continue
        value = files.get(path)
        if value is None:
            origins.append(dict(origin='unstaged', status='D', path=path))
        elif value[0] != mode or blob_oid(value[1]) != oid:
            origins.append(dict(origin='unstaged', status='M', path=path))
    origins += [dict(origin='untracked', status='??', path=path) for path in untracked]
    origins += [dict(origin='referenced', status='A', path=path)
                for path in sorted(set(files) - set(entries) - set(untracked))]
    identity = {path: dict(mode=mode, sha256=sha256(data)) for path, (mode, data) in files.items()}
    if (commit(root, 'HEAD') != head or index_path.read_bytes() != index_before
            or git(root, 'show-ref', '--head', '-d') != refs_before):
        raise Blocked('HEAD, refs or index changed while capturing input')
    summary = dict(source_sha=head, index_sha256=sha256(index_before),
                   refs_sha256=sha256(refs_before),
                   entries_sha256=sha256(json.dumps(entries, ensure_ascii=True, sort_keys=True).encode()),
                   git_attributes_sha256=sha256(attributes),
                   files_sha256=sha256(json.dumps(identity, ensure_ascii=True, sort_keys=True).encode()),
                   file_count=len(files), submodules=submodules, changes=origins,
                   dirty=any(item['origin'] in ('staged', 'unstaged') for item in origins),
                   untracked=bool(untracked), referenced_paths=sorted(set(extra)),
                   absent_referenced_paths=sorted(set(extra) - set(files)),
                   scope='tracked, index, nonignored untracked and baseline directory inputs')
    return dict(summary=summary, files=files, entries=entries, submodules=submodules)


def _assert_no_symlinks(path):
    if path.is_symlink():
        raise Blocked(f'refusing symlinked trusted policy path: {path}')
    if path.is_dir():
        for dirpath, dirnames, filenames in os.walk(path, followlinks=False):
            cur = Path(dirpath)
            if cur.is_symlink():
                raise Blocked(f'refusing symlinked trusted policy directory: {cur}')
            for entry in (*dirnames, *filenames):
                if (cur / entry).is_symlink():
                    raise Blocked(f'refusing symlinked trusted policy entry: {cur / entry}')


def _git_object_exists(root, spec):
    return subprocess.run(
        ['git', '-C', str(root), 'cat-file', '-e', spec],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=environment(),
    ).returncode == 0


def extract_authority_engine(root, ref, dest):
    """Safely extract run-ci-authority-python.py and scripts/ci_engine from ref:scripts."""
    extracted = {}
    launcher_spec = f'{ref}:scripts/run-ci-authority-python.py'
    if _git_object_exists(root, launcher_spec):
        data = git(root, 'show', launcher_spec)
        (dest / 'run-ci-authority-python.py').write_bytes(data)
        extracted['run-ci-authority-python.py'] = data
    engine_spec = f'{ref}:scripts/ci_engine'
    if not _git_object_exists(root, engine_spec):
        return extracted
    listing = git(root, 'ls-tree', '-r', engine_spec).decode('utf-8')
    for line in listing.splitlines():
        if not line:
            continue
        meta, rel = line.split('\t', 1)
        mode, obj_type, _ = meta.split(' ', 2)
        if mode not in ('100644', '100755') or obj_type != 'blob':
            raise Blocked(f'untrusted ci_engine tree entry at {ref}: {mode} {rel}')
    archive_bytes = git(root, 'archive', '--format=tar', f'{ref}:scripts', 'ci_engine')
    with tarfile.open(fileobj=io.BytesIO(archive_bytes), mode='r:') as tar:
        members = tar.getmembers()
        for member in members:
            parts = Path(member.name).parts
            if (not (member.isfile() or member.isdir())
                    or not member.name.startswith('ci_engine')
                    or '..' in parts or Path(member.name).is_absolute()):
                raise Blocked(f'untrusted ci_engine archive member: {member.name}')
        tar.extractall(dest, **(dict(filter='data') if hasattr(tarfile, 'data_filter') else {}))
    engine_dir = dest / 'ci_engine'
    _assert_no_symlinks(engine_dir)
    for file_path in sorted(p for p in engine_dir.rglob('*') if p.is_file()):
        extracted[file_path.relative_to(dest).as_posix()] = file_path.read_bytes()
    return extracted


def _parse_semver_triple(raw):
    if not isinstance(raw, str):
        return None
    core = raw.strip().split('-', 1)[0].split('+', 1)[0]
    parts = core.split('.')
    if len(parts) != 3 or any(not part.isdigit() for part in parts):
        return None
    return (int(parts[0]), int(parts[1]), int(parts[2]))


def extract_rust_planner_authority(root, ref, dest):
    """Safely extract ci/policy.toml, third_party/oasis7-ci, and scripts/governance from trusted ref.

    Returns (rust_auth_dir, extracted_blobs, policy_doc) when the baseline enables
    rust-cli-v1 planner authority (with rust_auth_dir=None if the trusted release
    manifest predates v1.1.0 --output-selection, before any Rust toolchain lookup),
    or None when the baseline has no active Rust bundle.
    """
    required_specs = (
        'ci/policy.toml',
        'third_party/oasis7-ci/RELEASE_MANIFEST.json',
        'scripts/governance/ci_replay/live_shadow_plan.py',
        'scripts/governance/ci_launcher/oasis7_ci_launcher.py',
        'scripts/governance/ci_admission/release_admission.py',
    )
    if not all(_git_object_exists(root, f'{ref}:{rel}') for rel in required_specs):
        return None
    try:
        policy_doc = tomllib.loads(git(root, 'show', f'{ref}:ci/policy.toml').decode('utf-8'))
    except (UnicodeDecodeError, ValueError) as error:
        raise Blocked(f'unreadable trusted ci/policy.toml at {ref}: {error}') from error
    ff = policy_doc.get('feature_flags') if isinstance(policy_doc.get('feature_flags'), dict) else {}
    if policy_doc.get('carrier_kind') != 'rust-cli-v1' or ff.get('enable_rust_planner') is not True:
        return None
    try:
        manifest_doc = json.loads(git(root, 'show', f'{ref}:third_party/oasis7-ci/RELEASE_MANIFEST.json').decode('utf-8'))
    except (UnicodeDecodeError, ValueError) as error:
        raise Blocked(f'unreadable trusted oasis7-ci RELEASE_MANIFEST.json at {ref}: {error}') from error
    if not isinstance(manifest_doc, dict):
        raise Blocked(f'invalid trusted oasis7-ci RELEASE_MANIFEST.json at {ref}')
    manifest_ver = _parse_semver_triple(manifest_doc.get('ci_version'))
    policy_ver = _parse_semver_triple(policy_doc.get('ci_version'))
    if manifest_ver is None or policy_ver is None or manifest_doc.get('ci_version') != policy_doc.get('ci_version'):
        raise Blocked(f'inconsistent ci_version in trusted oasis7-ci metadata at {ref}')
    if manifest_ver < (1, 1, 0):
        return None, {}, policy_doc
    tree_roots = ('ci/policy.toml', 'third_party/oasis7-ci', 'scripts/governance')
    for tree_rel in tree_roots:
        listing = git(root, 'ls-tree', '-r', ref, '--', tree_rel).decode('utf-8')
        for line in listing.splitlines():
            if not line:
                continue
            meta, rel = line.split('\t', 1)
            mode, obj_type, _ = meta.split(' ', 2)
            if mode not in ('100644', '100755') or obj_type != 'blob':
                raise Blocked(f'untrusted oasis7-ci authority tree entry at {ref}: {mode} {rel}')
    rust_auth = dest / 'rust-authority'
    rust_auth.mkdir(parents=True, exist_ok=True)
    archive_bytes = git(root, 'archive', '--format=tar', ref, *tree_roots)
    with tarfile.open(fileobj=io.BytesIO(archive_bytes), mode='r:') as tar:
        for member in tar.getmembers():
            parts = Path(member.name).parts
            if (not (member.isfile() or member.isdir())
                    or '..' in parts or Path(member.name).is_absolute()):
                raise Blocked(f'untrusted oasis7-ci authority archive member: {member.name}')
        tar.extractall(rust_auth, **(dict(filter='data') if hasattr(tarfile, 'data_filter') else {}))
    _assert_no_symlinks(rust_auth)
    extracted = {}
    for file_path in sorted(p for p in rust_auth.rglob('*') if p.is_file()):
        extracted[file_path.relative_to(rust_auth).as_posix()] = file_path.read_bytes()
    return rust_auth, extracted, policy_doc


def _resolve_rust_scanner(planner_path):
    if planner_path is None:
        return _BuiltinRustScanner
    planner_file = Path(planner_path)
    if not planner_file.is_symlink() and not planner_file.exists() and not planner_file.parent.is_symlink():
        return _BuiltinRustScanner
    _assert_no_symlinks(planner_file)
    if planner_file.parent.is_symlink():
        raise Blocked(f'refusing symlinked trusted policy directory: {planner_file.parent}')
    if planner_file.suffix != '.py':
        return _BuiltinRustScanner
    sibling_engine = planner_file.parent / 'ci_engine'
    saved_modules = {}
    injected_engine = False
    if sibling_engine.exists() or sibling_engine.is_symlink():
        _assert_no_symlinks(sibling_engine)
        init_file = sibling_engine / '__init__.py'
        if not init_file.is_file():
            raise Blocked(f'trusted sibling ci_engine missing __init__.py: {sibling_engine}')
        saved_modules = {k: v for k, v in sys.modules.items() if k == 'ci_engine' or k.startswith('ci_engine.')}
        for k in list(saved_modules):
            del sys.modules[k]
        eng_spec = importlib.util.spec_from_file_location(
            'ci_engine', init_file, submodule_search_locations=[str(sibling_engine.resolve())])
        eng_mod = importlib.util.module_from_spec(eng_spec)
        sys.modules['ci_engine'] = eng_mod
        eng_spec.loader.exec_module(eng_mod)
        injected_engine = True
    try:
        spec = importlib.util.spec_from_file_location('local_trusted_scope', planner_file)
        planner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(planner)
        return planner
    finally:
        if injected_engine:
            for k in [k for k in sys.modules if k == 'ci_engine' or k.startswith('ci_engine.')]:
                del sys.modules[k]
            sys.modules.update(saved_modules)


def referenced_inputs(root, snapshot, planner_path=None):
    """Use the trusted Rust tokenizer; this adds input bytes, never selection rules."""
    planner = _resolve_rust_scanner(planner_path)
    files = snapshot['files']
    manifests = {}
    for path, (_, data) in files.items():
        if Path(path).name == 'Cargo.toml':
            try:
                manifests[str(Path(path).parent)] = tomllib.loads(data.decode())
            except (ValueError, UnicodeError) as error:
                raise Blocked(f'unreadable Cargo manifest: {path}: {error}') from error
    extra = set()

    def include(path, owner, required=False):
        if '\0' in path:
            if required:
                raise Blocked(f'invalid referenced input path in {owner}: {path!r}')
            return
        candidate = Path(os.path.normpath(path))
        if candidate.is_absolute() or '..' in candidate.parts:
            if required:
                raise Blocked(f'external referenced input in {owner}: {path!r}')
            return
        relative = candidate.as_posix()
        target = root / candidate
        try:
            exists = target.is_file() or target.is_symlink()
        except OSError as error:
            if not required and error.errno in (errno.ENAMETOOLONG, errno.EINVAL, errno.ENOTDIR):
                return
            raise Blocked(f'unstatable referenced input in {owner}: {path!r}: {error}') from error
        if exists:
            if relative not in files:
                extra.add(relative)
        elif required:
            # A source file can name a fixture behind an inactive feature. Keep
            # its absence in the immutable read set instead of guessing Rust
            # cfg here. If the selected compiler actually needs it, that real
            # command fails; creating it during this run makes the input stale.
            extra.add(relative)

    for directory, manifest in manifests.items():
        for member in manifest.get('workspace', {}).get('members', []):
            if Path(member).is_absolute() or '..' in Path(member).parts:
                raise Blocked(f'external workspace member in {directory}: {member!r}')
            for member_dir in (root / directory).glob(member):
                include((member_dir / 'Cargo.toml').relative_to(root).as_posix(), directory, required=True)
        targets = [manifest.get('lib', {})]
        for kind in ('bin', 'test', 'example', 'bench'):
            targets.extend(manifest.get(kind, []))
        build = manifest.get('package', {}).get('build')
        declared = [target['path'] for target in targets if 'path' in target]
        if isinstance(build, str):
            declared.append(build)
        elif build is not False and (root / directory / 'build.rs').exists():
            declared.append('build.rs')
        for path in declared:
            include(str(Path(directory) / path), directory, required=True)
            parent = Path(os.path.normpath(str(Path(directory) / path))).parent
            if parent.is_absolute() or '..' in parent.parts:
                raise Blocked(f'external Cargo target path in {directory}: {path!r}')
            # A custom target's adjacent module tree is an actual compiler
            # input even when its directory is ignored by Git.
            for current, dirs, names in os.walk(root / parent, followlinks=False):
                if Path(current).is_symlink() or any((Path(current) / name).is_symlink() for name in dirs):
                    raise Blocked(f'symlink directory in Cargo target read scope: {current}')
                dirs[:] = [name for name in dirs if name not in ('target', 'node_modules', '.git', '__pycache__')]
                for name in names:
                    if name.endswith('.rs'):
                        include((Path(current) / name).relative_to(root).as_posix(), directory, required=True)
        # Rust module lookup can read ignored source without an include macro.
        # Capture every .rs in the manifest's source/target directories instead
        # of maintaining a second Rust module resolver beside the planner.
        for relative in ('src', 'tests', 'examples', 'benches'):
            for parent, dirs, names in os.walk(root / directory / relative, followlinks=False):
                if Path(parent).is_symlink() or any((Path(parent) / name).is_symlink() for name in dirs):
                    raise Blocked(f'symlink directory in Rust read scope: {parent}')
                dirs[:] = [name for name in dirs if name not in ('target', 'node_modules', '__pycache__')]
                for name in names:
                    if name.endswith('.rs'):
                        include((Path(parent) / name).relative_to(root).as_posix(), directory, required=True)
        tables = [manifest, manifest.get('workspace', {}), *manifest.get('target', {}).values()]
        for table in tables:
            for section in ('dependencies', 'dev-dependencies', 'build-dependencies', 'patch'):
                for dependency in table.get(section, {}).values():
                    candidates = dependency.values() if section == 'patch' and isinstance(dependency, dict) else [dependency]
                    for value in candidates:
                        if isinstance(value, dict) and 'path' in value:
                            include(str(Path(directory) / value['path'] / 'Cargo.toml'),
                                    str(Path(directory) / 'Cargo.toml'), required=True)
    for path, (_, data) in files.items():
        if not path.endswith('.rs'):
            continue
        owners = [directory for directory in manifests if Path(path).is_relative_to(directory)]
        owner = max(owners, key=len) if owners else '.'
        try:
            source = data.decode('utf-8', 'replace')
            literals, calls, _ = planner.rust_source_inputs(source, with_module_paths=True)
            # The second token view is needed only for path attributes; avoid
            # tokenizing every unrelated Rust file twice.
            tokens = planner.rust_source_inputs(source, return_tokens=True)[0] if 'path' in source and '#' in source else []
        except ValueError as error:
            raise Blocked(f'uncertain Rust inputs in {path}: {error}') from error
        for index in range(len(tokens) - 5):
            if [value.removeprefix('r#') if kind == 'identifier' else value
                for kind, value, _ in tokens[index:index + 4]] == ['#', '[', 'path', '=']:
                value = planner.rust_literal_path(tokens[index + 4][1])
                if value is None:
                    raise Blocked(f'uncertain module path in {path}')
                include(str(Path(path).parent / value), path, required=True)
        for call in calls:
            if call['kind'] == 'literal':
                include(str(Path(path).parent / call['path']), path, required=True)
            elif call['kind'] == 'manifest':
                include(str(Path(owner) / call['path'].lstrip('/')), path, required=True)
            # Dynamic/generated include expressions remain the planner's
            # conservative policy; they never authorize targeted local success.
        for literal in literals:
            if (('/' in literal or literal.endswith('.rs'))
                    and not any(char in literal for char in '\\\0\r\n')
                    and len(literal) <= 512):
                for directory in ('.', owner, str(Path(path).parent)):
                    include(str(Path(directory) / literal), path)
    return extra


def private_trees(root, snapshot, directory):
    if git(root, 'rev-parse', '--show-object-format').strip() != b'sha1':
        raise Blocked('the shared planner requires SHA-1 Git identities')
    objects = directory / 'objects'
    objects.mkdir()
    common = Path(os.fsdecode(git(root, 'rev-parse', '--git-common-dir').rstrip(b'\n')))
    if not common.is_absolute():
        common = root / common
    env = environment()
    env.update(GIT_OBJECT_DIRECTORY=str(objects),
               GIT_ALTERNATE_OBJECT_DIRECTORIES=json.dumps(str((common / 'objects').resolve()), ensure_ascii=False))

    def tree(entries):
        directories = {}
        for path, entry in entries.items():
            current = directories
            parts = path.split('/')
            for part in parts[:-1]:
                current = current.setdefault(part, {})
            current[parts[-1]] = entry

        def write(children):
            records = []
            for name, value in children.items():
                if isinstance(value, dict):
                    mode, oid = '040000', write(value)
                else:
                    mode, oid = value
                kind = 'tree' if mode == '040000' else 'commit' if mode == '160000' else 'blob'
                records.append(f'{mode} {kind} {oid}\t'.encode() + os.fsencode(name) + b'\0')
            return git(root, 'mktree', '-z', '--missing', data=b''.join(records), env=env).decode().strip()
        return write(directories)

    worktree = dict(snapshot['submodules'])
    for path, (mode, data) in snapshot['files'].items():
        oid = blob_oid(data)
        if snapshot['entries'].get(path, (None, None))[1] != oid:
            actual = git(root, 'hash-object', '-w', '--stdin', data=data, env=env).decode().strip()
            if actual != oid:
                raise Blocked('captured blob identity mismatch')
        worktree[path] = mode, oid
    return tree(snapshot['entries']), tree(worktree), env
