import {lstat, readFile} from 'node:fs/promises';
import path from 'node:path';
import {spawnSync, execFileSync} from 'node:child_process';
import {fullRegressionCacheLayout} from './ci-trusted-full-regression-cache-roles.mjs';

const repository = 'nil-studio/oasis7';
const mainRef = 'refs/heads/main';
const commit = /^[0-9a-f]{40}$/;
const positiveId = /^[1-9][0-9]*$/;
const budget = 30_000_000_000;

const npmLock = 'crates/oasis7_viewer/package-lock.json';
export const candidatePolicyFiles = [
  '.github/actions/full-regression-cache/run.mjs',
  'scripts/ci-trusted-full-regression-cache-roles.mjs',
  'scripts/ci-trusted-full-regression-cache-transport.mjs',
  'vendor/actions-cache-explicit-context/index.mjs',
  'scripts/ci-trusted-full-regression-cache.py',
  'scripts/ci-portable-cache-archive.py',
  'scripts/ci-tool-cache.py',
  'scripts/ci_process_runner.py',
];

export function cacheGitEnvironment(environment) {
  return Object.fromEntries(['PATH','LANG','LC_ALL','HOME','TMPDIR']
    .filter(key => environment[key]).map(key => [key,environment[key]]));
}

export async function verifyCandidatePolicyTools(directory, repositoryRoot, policySha, environment = process.env) {
  if (!commit.test(policySha || '')) throw new Error('invalid cache workflow revision');
  for (const name of candidatePolicyFiles) {
    const filename = path.join(directory,name);
    const info = await physicalPath(filename);
    if (!info.isFile() || info.nlink !== 1 || info.size > 8 * 1024 * 1024) throw new Error('invalid cache policy tool');
    const expected = execFileSync('/usr/bin/git', [
      '--no-replace-objects', '--no-pager',
      '-c', `safe.directory=${repositoryRoot}`, '-C', repositoryRoot, 'show', `${policySha}:${name}`,
    ], {env:cacheGitEnvironment(environment),timeout:10_000,maxBuffer:8 * 1024 * 1024});
    if (!(await readFile(filename)).equals(expected)) throw new Error('cache tool differs from workflow policy');
  }
}

export async function physicalPath(value, allowMissing = false) {
  if (typeof value !== 'string' || !path.isAbsolute(value) ||
      path.normalize(value) !== value || /[\u0000-\u001f\u007f]/.test(value)) {
    throw new Error('invalid cache filesystem path');
  }
  const ancestors = [];
  for (let directory = path.dirname(value); ; directory = path.dirname(directory)) {
    ancestors.push(directory);
    if (directory === path.dirname(directory)) break;
  }
  try {
    for (const directory of ancestors.reverse()) {
      if (!(await lstat(directory)).isDirectory()) {
        throw new Error('cache path ancestor is not a physical directory');
      }
    }
    const info = await lstat(value);
    if (info.isSymbolicLink()) throw new Error('cache path uses a symlink');
    return info;
  } catch (error) {
    if (allowMissing && error.code === 'ENOENT') return null;
    throw error;
  }
}

async function sameDirectory(canonical, mapped) {
  const [first, second] = await Promise.all([physicalPath(canonical), physicalPath(mapped)]);
  return first.isDirectory() && second.isDirectory() &&
    first.dev === second.dev && first.ino === second.ino;
}

export async function verifyFullCacheGeometry(environment, layout) {
  if (!(await sameDirectory(layout.archiveWorkingDirectory, environment.GITHUB_WORKSPACE)) ||
      !(await sameDirectory('/home/runner/work/_temp', environment.RUNNER_TEMP))) {
    throw new Error('cache workspace or temporary directory alias differs');
  }
  const root = await physicalPath(layout.rawPaths[0], true);
  if (root && (root.uid !== 1001 || root.gid !== 1001 ||
      !(layout.role === 'trunk' ? root.isFile() : root.isDirectory()))) {
    throw new Error('cache root has an incompatible type or owner');
  }
}

export async function verifiedNpmLockDigest(workspace, hashFiles) {
  if (!(await physicalPath(path.join(workspace, npmLock))).isFile()) {
    throw new Error('setup-node lock is not a regular file');
  }
  const digest = await hashFiles(path.join(workspace, npmLock), workspace);
  if (!/^[a-f0-9]{64}$/.test(digest || '')) {
    throw new Error('upstream setup-node lock digest is unavailable');
  }
  return digest;
}

export function verifyFullCacheAuthority(environment, identity, operation, dispatchInputs) {
  const sha = environment.GITHUB_SHA || '';
  if (!['restore', 'save'].includes(operation) ||
      environment.GITHUB_ACTIONS !== 'true' ||
      environment.GITHUB_REPOSITORY !== repository ||
      environment.GITHUB_REF !== mainRef ||
      environment.GITHUB_WORKFLOW_REF !== `${repository}/.github/workflows/rust-full.yml@${mainRef}` ||
      environment.GITHUB_JOB !== 'full-regression' ||
      !commit.test(sha) || sha !== environment.GITHUB_WORKFLOW_SHA || sha !== identity.head || sha !== identity.selectedSource ||
      !positiveId.test(environment.GITHUB_RUN_ID || '') ||
      !positiveId.test(environment.GITHUB_RUN_ATTEMPT || '') ||
      environment.RUNNER_ENVIRONMENT !== 'github-hosted' ||
      environment.RUNNER_OS !== 'Linux' || environment.RUNNER_ARCH !== 'X64' ||
      identity.platform !== 'linux' || identity.uid !== 1001 || identity.gid !== 1001 ||
      !['true', 'True'].includes(environment.ACTIONS_CACHE_SERVICE_V2) ||
      !['read', 'write'].includes(environment.ACTIONS_CACHE_MODE) ||
      (operation === 'save' && environment.ACTIONS_CACHE_MODE !== 'write')) {
    throw new Error('full cache transport requires the exact trusted Linux main job');
  }
  if (environment.GITHUB_EVENT_NAME !== 'schedule' &&
      !(environment.GITHUB_EVENT_NAME === 'workflow_dispatch' &&
        dispatchInputs?.run_mode === 'full')) {
    throw new Error('full cache transport requires the current main full run');
  }
}

export function resolveCandidateSource(sourceRef, workspace, environment) {
  if (typeof sourceRef !== 'string' || !sourceRef.trim()) throw new Error('candidate cache requires a source reference');
  const resolve = ref => {
    const result = spawnSync('/usr/bin/git', [
      '--no-replace-objects', '--no-pager',
      '-c', `safe.directory=${workspace}`, '-C', workspace,
      'rev-parse', '--verify', '--end-of-options', `${ref}^{commit}`,
    ], {env:cacheGitEnvironment(environment), encoding:'utf8', timeout:10_000, maxBuffer:1024});
    if (result.error) throw result.error;
    return result.status === 0 && !result.stderr.trim() ? result.stdout.trim() : null;
  };
  const branch = sourceRef.startsWith('refs/heads/') ? sourceRef.slice(11) : sourceRef;
  const references = commit.test(sourceRef) || sourceRef.startsWith('refs/') && !sourceRef.startsWith('refs/heads/')
    ? [sourceRef] : [`refs/heads/${branch}`, `refs/remotes/origin/${branch}`];
  const commits = new Set(references.map(resolve).filter(Boolean));
  const tag = !sourceRef.startsWith('refs/') && !commit.test(sourceRef) ? resolve(`refs/tags/${sourceRef}`) : null;
  if (tag && commits.size) throw new Error('candidate cache source reference is ambiguous');
  if (tag) commits.add(tag);
  if (commits.size !== 1) throw new Error('candidate cache source reference is missing or ambiguous');
  return [...commits][0];
}

export function verifyCandidateReadAuthority(environment, identity, operation, dispatchInputs, role) {
  const sha = environment.GITHUB_SHA || '';
  if (operation !== 'restore' || role !== 'wasm-bindgen' ||
      environment.GITHUB_ACTIONS !== 'true' || environment.GITHUB_REPOSITORY !== repository ||
      environment.GITHUB_REF !== mainRef ||
      environment.GITHUB_WORKFLOW_REF !== `${repository}/.github/workflows/rust-full.yml@${mainRef}` ||
      environment.GITHUB_JOB !== 'candidate-full-regression' ||
      !commit.test(sha) || sha !== environment.GITHUB_WORKFLOW_SHA ||
      !commit.test(identity.head || '') || identity.head !== identity.selectedSource ||
      identity.head !== identity.resolvedSource || identity.head === sha ||
      !positiveId.test(environment.GITHUB_RUN_ID || '') ||
      !positiveId.test(environment.GITHUB_RUN_ATTEMPT || '') ||
      environment.GITHUB_EVENT_NAME !== 'workflow_dispatch' || dispatchInputs?.run_mode !== 'full' ||
      typeof dispatchInputs.source_ref !== 'string' || !dispatchInputs.source_ref.trim() ||
      environment.RUNNER_ENVIRONMENT !== 'github-hosted' ||
      environment.RUNNER_OS !== 'Linux' || environment.RUNNER_ARCH !== 'X64' ||
      identity.platform !== 'linux' || identity.uid !== 1001 || identity.gid !== 1001 ||
      !['true', 'True'].includes(environment.ACTIONS_CACHE_SERVICE_V2) ||
      environment.ACTIONS_CACHE_MODE !== 'read') {
    throw new Error('candidate full cache transport requires the exact read-only dispatched source');
  }
}

export async function restoreFullCache(sdk, role, metadata, inspect) {
  const layout = fullRegressionCacheLayout(role, metadata);
  if (!layout.restore) throw new Error('the trusted cache sentinel is write-only');
  let validated = false;
  const match = await sdk.restoreCache(layout.rawPaths, layout.key, [], {
    archiveWorkingDirectory: layout.archiveWorkingDirectory,
    beforeExtract: async (archive, compression, key) => {
      if (key !== layout.key || compression !== layout.compression || validated) {
        throw new Error('unexpected key, compression or duplicate archive inspection');
      }
      await inspect(archive, layout);
      validated = true;
    },
  });
  if (match !== undefined && (match !== layout.key || !validated)) {
    throw new Error('unexpected or unverified restored cache');
  }
  return match === layout.key;
}

export function shouldSaveFullCache(role, state) {
  const phase = ['npm', 'trunk'].includes(role) ? 'post' : 'before-full';
  return state.phase === phase && state.success === true &&
    (role === 'sentinel' || state.cacheHit === false) &&
    (role !== 'wasm-bindgen' || state.prepareOutcome === 'success');
}

export async function saveFullCache(sdk, role, metadata, state, admission) {
  const layout = fullRegressionCacheLayout(role, metadata);
  if (!shouldSaveFullCache(role, state)) return false;
  if (admission.allowed !== true || admission.key !== layout.key ||
      // rust-full.yml changes separately in the generated workflow release.
      ![20_000_000_000, budget].includes(admission.repositoryBudgetBytes) ||
      !Number.isSafeInteger(admission.uploadBoundBytes) || admission.uploadBoundBytes <= 0 ||
      admission.uploadBoundBytes > admission.repositoryBudgetBytes) {
    return false;
  }
  const id = await sdk.saveCache(layout.rawPaths, layout.key, {
    archiveWorkingDirectory: layout.archiveWorkingDirectory,
  });
  return Number.isSafeInteger(id) && id >= 0;
}
