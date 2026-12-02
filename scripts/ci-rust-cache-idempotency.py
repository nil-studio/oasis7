#!/usr/bin/env python3
"""Fail-open same-SHA idempotency check for scheduled rust-cache.yml jobs."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.parse import quote
from urllib.request import HTTPRedirectHandler, Request, build_opener

DEFAULT_WORKFLOW = 'rust-cache.yml'
DEFAULT_MAX_AGE_HOURS = 24.0
MAX_RESPONSE_BYTES = 2 * 1024 * 1024
REQUEST_TIMEOUT_SECONDS = 10.0
RUST_CACHE_KEY_PREFIX = 'v0-rust-'


class IdempotencyError(RuntimeError):
    """Sanitized API or input validation failure (always fails open)."""


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        # Never forward GITHUB_TOKEN to a redirected URL.
        return None


class GitHubApi:
    def __init__(self, repository: str, token: str, timeout: float = REQUEST_TIMEOUT_SECONDS):
        if (not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+', repository or '')
                or repository.split('/')[-1] in ('.', '..')):
            raise IdempotencyError('invalid-repository')
        if not token:
            raise IdempotencyError('missing-token')
        self.repository = repository
        self.token = token
        self.timeout = timeout
        self.opener = build_opener(NoRedirect())

    def get_json(self, path: str) -> dict:
        if not isinstance(path, str) or not path.startswith('/actions/') or '..' in path:
            raise IdempotencyError('invalid-api-path')
        headers = {
            'Accept': 'application/vnd.github+json',
            'X-GitHub-Api-Version': '2022-11-28',
            'User-Agent': 'oasis7-ci-rust-cache-idempotency',
            'Authorization': 'Bearer ' + self.token,
        }
        request = Request(
            f'https://api.github.com/repos/{self.repository}{path}',
            headers=headers,
            method='GET',
        )
        try:
            with self.opener.open(request, timeout=self.timeout) as response:
                body = response.read(MAX_RESPONSE_BYTES + 1)
                if len(body) > MAX_RESPONSE_BYTES:
                    raise IdempotencyError('response-too-large')
                data = json.loads(body)
                if not isinstance(data, dict):
                    raise IdempotencyError('invalid-json-root')
                return data
        except HTTPError as error:
            raise IdempotencyError(f'http-{error.code}') from None
        except (URLError, OSError, ValueError, TimeoutError) as error:
            if isinstance(error, IdempotencyError):
                raise
            raise IdempotencyError(f'api-{type(error).__name__}') from None


def parse_utc_timestamp(value: str | None) -> datetime | None:
    if not isinstance(value, str) or not value:
        return None
    try:
        parsed = datetime.fromisoformat(value.replace('Z', '+00:00'))
    except ValueError:
        return None
    if parsed.tzinfo is None:
        return parsed.replace(tzinfo=timezone.utc)
    return parsed.astimezone(timezone.utc)


def has_recent_successful_run(
    api: GitHubApi,
    workflow: str,
    head_sha: str,
    current_run_id: str,
    now: datetime,
    max_age_hours: float = DEFAULT_MAX_AGE_HOURS,
) -> bool:
    if not re.fullmatch(r'[A-Za-z0-9_.-]+\.ya?ml', workflow or ''):
        raise IdempotencyError('invalid-workflow')
    if not re.fullmatch(r'[0-9a-f]{40}', head_sha or ''):
        raise IdempotencyError('invalid-head-sha')
    path = (
        f'/actions/workflows/{quote(workflow, safe="")}/runs'
        f'?branch=main&event=schedule&status=success&head_sha={head_sha}&per_page=10'
    )
    payload = api.get_json(path)
    runs = payload.get('workflow_runs')
    if not isinstance(runs, list):
        return False
    max_age_seconds = max_age_hours * 3600.0
    for run in runs:
        if not isinstance(run, dict):
            continue
        if str(run.get('id', '')) == str(current_run_id):
            continue
        if run.get('head_sha') != head_sha:
            continue
        if run.get('event') != 'schedule':
            continue
        if run.get('conclusion') != 'success':
            continue
        stamp = parse_utc_timestamp(run.get('updated_at') or run.get('created_at'))
        if stamp is None:
            continue
        age_seconds = (now - stamp).total_seconds()
        if -60.0 <= age_seconds <= max_age_seconds:
            return True
    return False


def normalize_cache_key_prefix(key_prefix: str) -> str:
    if not key_prefix or any(ch.isspace() for ch in key_prefix) or '..' in key_prefix:
        raise IdempotencyError('invalid-key-prefix')
    cache_key_prefix = (
        key_prefix if key_prefix.startswith(RUST_CACHE_KEY_PREFIX)
        else f'{RUST_CACHE_KEY_PREFIX}{key_prefix}'
    )
    if cache_key_prefix == RUST_CACHE_KEY_PREFIX:
        raise IdempotencyError('invalid-key-prefix')
    return cache_key_prefix


def has_active_cache_entry(api: GitHubApi, key_prefix: str, ref: str = 'refs/heads/main') -> bool:
    cache_key_prefix = normalize_cache_key_prefix(key_prefix)
    path = f'/actions/caches?ref={quote(ref, safe="")}&key={quote(cache_key_prefix, safe="")}&per_page=1'
    payload = api.get_json(path)
    total_count = payload.get('total_count')
    caches = payload.get('actions_caches')
    return isinstance(total_count, int) and total_count > 0 and isinstance(caches, list) and len(caches) > 0


def evaluate_idempotency(
    *,
    event_name: str,
    ref: str,
    repository: str,
    head_sha: str,
    run_id: str,
    token: str,
    key_prefix: str,
    workflow: str = DEFAULT_WORKFLOW,
    max_age_hours: float = DEFAULT_MAX_AGE_HOURS,
    now: datetime | None = None,
    api_factory=GitHubApi,
) -> tuple[bool, str]:
    if event_name != 'schedule':
        return False, f'non-schedule-event:{event_name or "unknown"}'
    if ref != 'refs/heads/main':
        return False, 'non-main-ref'
    if not token:
        return False, 'missing-token'
    if not re.fullmatch(r'[0-9a-f]{40}', head_sha or ''):
        return False, 'invalid-head-sha'
    if not key_prefix:
        return False, 'missing-key-prefix'
    current_time = now or datetime.now(timezone.utc)
    try:
        api = api_factory(repository, token)
        if not has_recent_successful_run(
            api,
            workflow=workflow,
            head_sha=head_sha,
            current_run_id=run_id,
            now=current_time,
            max_age_hours=max_age_hours,
        ):
            return False, 'no-recent-success-run'
        if not has_active_cache_entry(api, key_prefix=key_prefix, ref=ref):
            return False, 'cache-entry-missing'
        return True, 'same-sha-warm-cache-hit'
    except IdempotencyError as error:
        return False, f'fail-open:{error}'
    except Exception as error:  # pragma: no cover - defensive fail-open
        return False, f'fail-open:{type(error).__name__}'


def write_github_output(output_path: str | None, skip: bool, reason: str) -> None:
    if not output_path:
        return
    clean_reason = re.sub(r'[\r\n]+', ' ', reason).strip()
    with Path(output_path).open('a', encoding='utf-8') as handle:
        handle.write(f'skip={"true" if skip else "false"}\n')
        handle.write(f'reason={clean_reason}\n')


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description='Check same-SHA idempotency for rust-cache.yml jobs.')
    parser.add_argument('--key-prefix', required=True, help='Exact Swatinem/rust-cache shared-key prefix.')
    parser.add_argument('--workflow', default=DEFAULT_WORKFLOW, help='Workflow filename under .github/workflows/.')
    parser.add_argument('--max-age-hours', type=float, default=DEFAULT_MAX_AGE_HOURS)
    parser.add_argument('--github-output', default=os.environ.get('GITHUB_OUTPUT', ''))
    return parser.parse_args(argv)


def main(argv: list[str] | None = None, api_factory=GitHubApi) -> int:
    args = parse_args(argv)
    skip, reason = evaluate_idempotency(
        event_name=os.environ.get('GITHUB_EVENT_NAME', ''),
        ref=os.environ.get('GITHUB_REF', ''),
        repository=os.environ.get('GITHUB_REPOSITORY', ''),
        head_sha=os.environ.get('GITHUB_SHA', ''),
        run_id=os.environ.get('GITHUB_RUN_ID', ''),
        token=os.environ.get('GITHUB_TOKEN', ''),
        key_prefix=args.key_prefix,
        workflow=args.workflow,
        max_age_hours=args.max_age_hours,
        api_factory=api_factory,
    )
    write_github_output(args.github_output, skip, reason)
    print(f'rust-cache idempotency: skip={"true" if skip else "false"} reason={reason}')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
