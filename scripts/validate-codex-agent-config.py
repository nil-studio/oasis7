#!/usr/bin/env python3
"""Validate repository Codex configuration syntax and minimal execution contract."""
import argparse
import pathlib
try:
    import tomllib
except ModuleNotFoundError:
    raise SystemExit("Python 3.11 or newer with tomllib is required; select it with scripts/find-python-with-module.sh tomllib")


def validate(root):
    directory = root / '.codex'
    config_path = directory / 'config.toml'
    data = tomllib.loads(config_path.read_text(encoding='utf-8'))
    sandbox_mode = data.get('sandbox_mode')
    if not isinstance(sandbox_mode, str) or not sandbox_mode.strip():
        raise ValueError('missing explicit sandbox_mode in .codex/config.toml')
    if 'agents' in data or (directory / 'agents').exists():
        raise ValueError('retired subagent configuration (.codex/agents or [agents]) is not permitted')
    if 'memories' in data:
        raise ValueError('retired repo-local [memories] configuration is not permitted in .codex/config.toml')
    features = data.get('features')
    if features is not None:
        if not isinstance(features, dict):
            raise ValueError('invalid [features] table in .codex/config.toml')
        for retired_key in ('multi_agent_v2', 'memories'):
            if retired_key in features:
                raise ValueError(f'retired feature flag {retired_key!r} is not permitted in .codex/config.toml')
    return 0


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo-root', type=pathlib.Path, default=pathlib.Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    try:
        print('validated agent configurations:', validate(args.repo_root))
    except (OSError, KeyError, TypeError, ValueError) as exc:
        parser.exit(1, str(exc) + '\n')
