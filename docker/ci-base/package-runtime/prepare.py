#!/usr/bin/env python3
"""Fetch the fixed Markdown wheels/Worker source; install without resolution."""
import argparse
import hashlib
import gzip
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
import urllib.parse
import urllib.request

EXPECTED = {
    'markdown_it_py-3.0.0-py3-none-any.whl': ('markdown-it-py', '3.0.0'),
    'mdurl-0.1.2-py3-none-any.whl': ('mdurl', '0.1.2'),
    'worker-build-0.7.5.crate': ('worker-build', '0.7.5'),
}


def records():
    rows = json.loads(Path(__file__).with_name('artifacts.json').read_text())
    if len(rows) != 3 or {r['filename'] for r in rows} != set(EXPECTED):
        raise ValueError('unexpected package runtime distribution inventory')
    for row in rows:
        url = urllib.parse.urlsplit(row['url'])
        host = 'static.crates.io' if row['filename'].endswith('.crate') else 'files.pythonhosted.org'
        if ((row['package'], row['version']) != EXPECTED[row['filename']]
                or url.scheme != 'https' or url.netloc != host or url.query or url.fragment
                or Path(url.path).name != row['filename']
                or not re.fullmatch('[0-9a-f]{64}', row['sha256'])
                or type(row['size']) is not int or not 0 < row['size'] <= 2 * 1024 * 1024):
            raise ValueError('invalid package runtime distribution pin')
    return rows


def verified(directory, row):
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(directory / row['filename'], flags), 'rb') as handle:
        info = os.fstat(handle.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size != row['size']:
            raise ValueError('distribution is not the exact bounded regular file')
        data = handle.read(row['size'] + 1)
    if len(data) != row['size'] or hashlib.sha256(data).hexdigest() != row['sha256']:
        raise ValueError('distribution size/hash differs from its pin')
    return data


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


def fetch(directory):
    directory.mkdir()
    opener = urllib.request.build_opener(NoRedirect())
    for row in records():
        with opener.open(row['url'], timeout=30) as response:
            data = response.read(row['size'] + 1)
        if len(data) != row['size'] or hashlib.sha256(data).hexdigest() != row['sha256']:
            raise ValueError('download size/hash differs from its pin')
        with (directory / row['filename']).open('xb') as output:
            output.write(data)
        verified(directory, row)


def install_python(directory, prefix):
    if prefix.exists() or prefix.is_symlink():
        raise ValueError('Python environment must be freshly created')
    rows = [r for r in records() if r['filename'].endswith('.whl')]
    for row in rows:
        verified(directory, row)
    lock = directory / 'python-requirements.lock'
    with lock.open('x') as output:
        for row in rows:
            output.write(f"{row['package']}=={row['version']} --hash=sha256:{row['sha256']}\n")
    subprocess.run([sys.executable, '-m', 'venv', str(prefix)], check=True)
    subprocess.run([str(prefix / 'bin/python'), '-m', 'pip', '--isolated', 'install',
                    '--no-index', '--no-deps', '--no-compile', '--require-hashes',
                    '--find-links', str(directory), '--requirement', str(lock)], check=True)


def extract_worker(directory, destination):
    row = next(r for r in records() if r['filename'].endswith('.crate'))
    data = verified(directory, row)
    with gzip.GzipFile(fileobj=io.BytesIO(data)) as compressed:
        raw = compressed.read(2 * 1024 * 1024 + 1)
    if len(raw) > 2 * 1024 * 1024:
        raise ValueError('Worker archive expansion exceeds its bound')
    with tarfile.open(fileobj=io.BytesIO(raw), mode='r:') as archive:
        members = archive.getmembers()
        seen, total = set(), 0
        for member in members:
            parts = member.name.split('/')
            if (parts[0] != 'worker-build-0.7.5' or len(parts) < 2
                    or any(p in ('', '.', '..') for p in parts[1:])
                    or member.name in seen or not (member.isfile() or member.isdir())
                    or member.pax_headers or member.size < 0):
                raise ValueError('unexpected Worker source archive member')
            seen.add(member.name)
            total += member.size
        if len(members) > 1024 or total > 2 * 1024 * 1024:
            raise ValueError('Worker source archive exceeds its bound')
        manifest = tomllib.loads(archive.extractfile('worker-build-0.7.5/Cargo.toml').read().decode())
        if (manifest['package']['name'], manifest['package']['version']) != ('worker-build', '0.7.5'):
            raise ValueError('unexpected Worker source package')
        lock = tomllib.loads(archive.extractfile('worker-build-0.7.5/Cargo.lock').read().decode())
        if lock.get('version') not in (3, 4):
            raise ValueError('unsupported Worker dependency lock')
        for package in lock['package']:
            if package.get('source'):
                if (package['source'] != 'registry+https://github.com/rust-lang/crates.io-index'
                        or not re.fullmatch('[0-9a-f]{64}', package.get('checksum', ''))):
                    raise ValueError('Worker dependency is not checksum-locked crates.io source')
            elif (package['name'], package['version']) != ('worker-build', '0.7.5'):
                raise ValueError('unexpected local Worker package')
        destination.mkdir()
        for member in members:
            target = destination.joinpath(*member.name.split('/')[1:])
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with archive.extractfile(member) as source, target.open('xb') as output:
                    output.write(source.read(member.size + 1))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('fetch', 'install-python', 'extract-worker'))
    parser.add_argument('directory', type=Path)
    parser.add_argument('destination', type=Path, nargs='?')
    args = parser.parse_args()
    if args.mode == 'fetch':
        if args.destination is not None:
            parser.error('fetch accepts one directory')
        fetch(args.directory)
    else:
        if args.destination is None:
            parser.error('a fresh destination is required')
        {'install-python': install_python, 'extract-worker': extract_worker}[args.mode](
            args.directory, args.destination)


if __name__ == '__main__':
    main()
