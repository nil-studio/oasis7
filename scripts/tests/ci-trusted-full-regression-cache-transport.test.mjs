import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import {execFileSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
import {
  physicalPath,
  restoreFullCache,
  saveFullCache,
  verifyFullCacheAuthority,
  verifyCandidateReadAuthority,
  resolveCandidateSource,
  candidatePolicyFiles,
  verifiedNpmLockDigest,
} from '../ci-trusted-full-regression-cache-transport.mjs';

const sha = 'a'.repeat(40);
const digest = 'b'.repeat(64);
const trunk = {
  actualRawPath: '/home/runner/work/_temp/ci-tools/trunk-x86_64-unknown-linux-gnu.tar.gz',
  actualKey: `trunk-archive-Linux-X64-0.21.14-${digest}`,
  trunkVersion: '0.21.14',
  installerHashFiles: digest,
};
const cwd = '/home/runner/work/oasis7/oasis7';

test('candidate cache identity is read-only and separate from the main writer', () => {
  const env = {
    GITHUB_ACTIONS:'true', GITHUB_REPOSITORY:'nil-studio/oasis7', GITHUB_REF:'refs/heads/main',
    GITHUB_WORKFLOW_REF:'nil-studio/oasis7/.github/workflows/rust-full.yml@refs/heads/main',
    GITHUB_JOB:'candidate-full-regression', GITHUB_SHA:sha, GITHUB_WORKFLOW_SHA:sha,
    GITHUB_RUN_ID:'1234', GITHUB_RUN_ATTEMPT:'1', GITHUB_EVENT_NAME:'workflow_dispatch',
    RUNNER_ENVIRONMENT:'github-hosted', RUNNER_OS:'Linux', RUNNER_ARCH:'X64',
    ACTIONS_CACHE_SERVICE_V2:'True', ACTIONS_CACHE_MODE:'read',
  };
  const source = 'c'.repeat(40);
  const identity = {head:source, selectedSource:source, resolvedSource:source, platform:'linux', uid:1001, gid:1001};
  const dispatch = {run_mode:'full', source_ref:'refs/tags/candidate'};
  for (const role of ['wasm-bindgen']) {
    verifyCandidateReadAuthority(env, identity, 'restore', dispatch, role);
    assert.throws(() => verifyCandidateReadAuthority(env, identity, 'save', dispatch, role));
  }
  for (const [key,value] of [
    ['GITHUB_ACTIONS','false'], ['GITHUB_REPOSITORY','fork/oasis7'],
    ['GITHUB_REF','refs/pull/1/merge'], ['GITHUB_WORKFLOW_REF','nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main'],
    ['GITHUB_JOB','full-regression'], ['GITHUB_SHA',source], ['GITHUB_WORKFLOW_SHA',source],
    ['GITHUB_RUN_ID','0'], ['GITHUB_RUN_ATTEMPT',''], ['GITHUB_EVENT_NAME','schedule'],
    ['RUNNER_ENVIRONMENT','self-hosted'], ['RUNNER_OS','Windows'], ['RUNNER_ARCH','ARM64'],
    ['ACTIONS_CACHE_SERVICE_V2','false'], ['ACTIONS_CACHE_MODE','write'],
  ]) assert.throws(() => verifyCandidateReadAuthority({...env,[key]:value}, identity, 'restore', dispatch, 'wasm-bindgen'),key);
  for (const change of [
    {head:sha}, {selectedSource:sha}, {resolvedSource:sha}, {head:'main'},
    {platform:'darwin'}, {uid:0}, {gid:0},
  ]) assert.throws(() => verifyCandidateReadAuthority(env, {...identity,...change}, 'restore', dispatch, 'wasm-bindgen'));
  for (const inputs of [undefined, {}, {...dispatch,run_mode:'fast'}, {...dispatch,source_ref:''}]) {
    assert.throws(() => verifyCandidateReadAuthority(env, identity, 'restore', inputs, 'wasm-bindgen'));
  }
  for (const role of ['npm','trunk','sentinel','unknown']) {
    assert.throws(() => verifyCandidateReadAuthority(env, identity, 'restore', dispatch, role));
  }
  assert.throws(() => verifyFullCacheAuthority(env, identity, 'restore', dispatch));
  assert.throws(() => verifyCandidateReadAuthority(env, {...identity,head:sha,selectedSource:sha,resolvedSource:sha}, 'restore', dispatch, 'wasm-bindgen'));
});

test('the actual candidate workflow restores finite roles with explicit archive geometry', async () => {
  const workflow = await fs.readFile(new URL('../../.github/workflows/rust-full.yml', import.meta.url), 'utf8');
  const candidate = workflow.split('\n  candidate-full-regression:\n')[1].split('\n  full-gate:\n')[0];
  assert.match(candidate, /cache-mode: read/);
  assert.equal((candidate.match(/INPUT_AUTHORITY: candidate-read/g) || []).length,1);
  for (const role of ['wasm-bindgen']) assert.match(candidate,new RegExp(`INPUT_ROLE: ${role}`));
  assert.match(candidate, /uses: actions\/cache\/restore@/);
  assert.match(candidate, /path: \$\{\{ runner.temp \}\}\/ci-tools\/trunk-x86_64-unknown-linux-gnu.tar.gz/);
  assert.match(candidate, /test -x "\$bindgen_bin"/);
  assert.match(candidate, /wasm-bindgen \$WASM_BINDGEN_LOCK_VERSION/);
  const action = await fs.readFile(new URL('../../.github/actions/full-regression-cache/run.mjs', import.meta.url), 'utf8');
  assert.match(action, /resolveCandidateSource\(inputs\?\.source_ref, workspace, inspectorEnvironment\)/);
  assert.match(action, /identity.resolvedSource/);
  assert.match(action, /authority === 'main' && !hit/);
  assert.match(action, /verifyCandidatePolicyTools\(toolRoot,workspace,environment.GITHUB_WORKFLOW_SHA\)/);
});

test('source references resolve actual commits without accepting missing or ambiguous names', async () => {
  const root = await fs.mkdtemp(path.join(await fs.realpath(os.tmpdir()),'candidate-ref-'));
  const git = (...args) => execFileSync('git',['-C',root,...args],{encoding:'utf8'}).trim();
  try {
    git('init','--quiet');
    git('-c','user.name=fixture','-c','user.email=fixture@example.test','commit','--quiet','--allow-empty','-m','fixture');
    const source = git('rev-parse','HEAD');
    git('branch','candidate'); git('tag','release');
    git('update-ref','refs/remotes/origin/remote-only',source);
    for (const ref of [source,'candidate','refs/heads/candidate','release','refs/tags/release','remote-only','refs/heads/remote-only']) {
      assert.equal(resolveCandidateSource(ref,root,process.env),source);
    }
    git('tag','candidate');
    git('tag','remote-only');
    git('branch','divergent',source);
    git('-c','user.name=fixture','-c','user.email=fixture@example.test','commit','--quiet','--allow-empty','-m','next');
    git('update-ref','refs/remotes/origin/divergent',git('rev-parse','HEAD'));
    for (const ref of ['candidate','remote-only','divergent','missing','--help','',null]) {
      assert.throws(() => resolveCandidateSource(ref,root,process.env));
    }
  } finally { await fs.rm(root,{recursive:true,force:true}); }
});

test('workflow tools authorize a historical checkout independently of its old action', async () => {
  const root = await fs.mkdtemp(path.join(await fs.realpath(os.tmpdir()),'candidate-policy-'));
  const repositoryRoot = path.join(root,'repo');
  const current = path.resolve(import.meta.dirname,'../..');
  const git = (...args) => execFileSync('git',['-C',repositoryRoot,...args],{encoding:'utf8'}).trim();
  const commit = message => git('-c','user.name=fixture','-c','user.email=fixture@example.test','commit','--quiet','-am',message);
  try {
    await fs.mkdir(repositoryRoot); git('init','--quiet');
    for (const name of candidatePolicyFiles) {
      await fs.mkdir(path.dirname(path.join(repositoryRoot,name)),{recursive:true});
      await fs.writeFile(path.join(repositoryRoot,name),execFileSync('git',[
        '-C',current,'show',`aa77b4b1935438e071230e81894d45da69cec129:${name}`,
      ],{maxBuffer:8 * 1024 * 1024}));
    }
    git('add','.'); commit('historical candidate'); const source = git('rev-parse','HEAD');
    for (const name of candidatePolicyFiles) await fs.copyFile(path.join(current,name),path.join(repositoryRoot,name));
    commit('workflow policy'); const policy = git('rev-parse','HEAD'); git('checkout','--quiet',source);
    git('replace',policy,source);
    assert.equal(git('show',`${policy}:.github/actions/full-regression-cache/run.mjs`),
      git('show',`${source}:.github/actions/full-regression-cache/run.mjs`));
    const fakeBin = path.join(root,'fake-bin'); await fs.mkdir(fakeBin);
    for (const name of ['git','python3','node']) await fs.writeFile(path.join(fakeBin,name),'#!/bin/sh\nexit 77\n',{mode:0o755});
    const poisoned = {...process.env,PATH:`${fakeBin}:${process.env.PATH}`,
      GIT_DIR:path.join(root,'missing-git'),GIT_WORK_TREE:path.join(root,'missing-tree'),GIT_CONFIG_COUNT:'1'};
    const workflow = await fs.readFile(path.join(current,'.github/workflows/rust-full.yml'),'utf8');
    const script = workflow.split("/usr/bin/python3 -I - <<'PY_CACHE_POLICY'\n")[1].split('\n          PY_CACHE_POLICY')[0]
      .split('\n').map(line => line.slice(10)).join('\n');
    const output = path.join(root,'environment');
    execFileSync('/usr/bin/python3',['-I','-c',script],{cwd:repositoryRoot,env:{...poisoned,
      GITHUB_WORKFLOW_SHA:policy,RUNNER_TEMP:root,GITHUB_ENV:output}});
    const directory = (await fs.readFile(output,'utf8')).trim().split('=')[1];
    assert.equal(directory,path.join(repositoryRoot,'target/ci-candidate-cache-policy'));
    const manifest = await fs.readFile(path.join(directory,'action.yml'),'utf8');
    assert.equal(manifest,'name: Workflow-owned candidate cache restore\ndescription: Read-only policy consumer\nruns:\n  using: node24\n  main: .github/actions/full-regression-cache/run.mjs\n');
    const step = workflow.split('      - name: Export workflow-owned candidate cache tools')[1]
      .split('      - name: Prepare exact wasm-bindgen tool directory')[0];
    assert.match(step,/uses: \.\/target\/ci-candidate-cache-policy/);
    assert.doesNotMatch(step,/run: \/opt\/oasis7-node|ACTIONS_RUNTIME_TOKEN:|ACTIONS_CACHE_MODE:/);
    const exportAgain = () => execFileSync('/usr/bin/python3',['-I','-c',script],{cwd:repositoryRoot,
      env:{...poisoned,GITHUB_WORKFLOW_SHA:policy,RUNNER_TEMP:root,GITHUB_ENV:output},stdio:'pipe'});
    assert.throws(exportAgain,/FileExistsError/);
    for (const kind of ['file','symlink','target-symlink']) {
      const saved = directory + '-saved'; await fs.rename(directory,saved);
      if (kind === 'file') await fs.writeFile(directory,'occupied');
      else if (kind === 'symlink') await fs.symlink(saved,directory);
      else {
        await fs.rename(path.dirname(directory),path.dirname(directory) + '-saved');
        await fs.symlink(path.dirname(directory) + '-saved',path.dirname(directory));
      }
      assert.throws(exportAgain);
      if (kind === 'target-symlink') {
        await fs.unlink(path.dirname(directory));
        await fs.rename(path.dirname(directory) + '-saved',path.dirname(directory));
      } else await fs.unlink(directory);
      await fs.rename(saved,directory);
    }
    const tools = await import(pathToFileURL(path.join(directory,'scripts/ci-trusted-full-regression-cache-transport.mjs')));
    await tools.verifyCandidatePolicyTools(directory,repositoryRoot,policy,poisoned);
    assert.match(execFileSync('/usr/bin/python3',['-s',path.join(directory,'scripts/ci-trusted-full-regression-cache.py'),'--help'],
      {cwd:repositoryRoot,encoding:'utf8'}),/Archive inspection/);
    const sdk = await import(pathToFileURL(path.join(directory,'vendor/actions-cache-explicit-context/index.mjs')));
    const sandbox = path.join(root,'home/runner/work/oasis7/oasis7');
    const cache = path.join(root,'home/runner/.cache/oasis7/wasm-bindgen-cli/0.2.130');
    const archive = path.join(root,'archive');
    await fs.mkdir(sandbox,{recursive:true}); await fs.mkdir(cache,{recursive:true}); await fs.mkdir(archive);
    await fs.writeFile(path.join(cache,'payload'),'original');
    await sdk.tar.createTar(archive,[path.relative(sandbox,cache)],'zstd-without-long',sandbox);
    const packed = path.join(archive,sdk.utils.getCacheFileName('zstd-without-long'));
    const marker = path.join(root,'user-site-ran');
    const inspectorEnv = {PATH:process.env.PATH,HOME:path.join(root,'user-home')};
    const site = execFileSync('/usr/bin/python3',['-s','-c','import site; print(site.getusersitepackages())'],{env:inspectorEnv,encoding:'utf8'}).trim();
    assert.ok(site.startsWith(inspectorEnv.HOME + path.sep));
    await fs.mkdir(site,{recursive:true});
    await fs.writeFile(path.join(site,'usercustomize.py'),`import pathlib; pathlib.Path(${JSON.stringify(marker)}).write_text('ran')\n`);
    const bindHelper = text => new Function('execFileSync','inspectorRoot','metadata','workspace',
      'return (' + text.slice(text.indexOf('function helper('),text.indexOf('async function save(')).trim() + ')')(
      execFileSync,directory,{bindgenLockVersion:'0.2.130'},repositoryRoot);
    const checkInspect = async helper => {
      const inspect = () => helper('inspect','wasm-bindgen',['--archive',packed],inspectorEnv,70_000);
      if (process.platform === 'darwin' && (await fs.lstat('/home')).isSymbolicLink()) {
        assert.throws(inspect,/archive destination uses a symlink/);
      } else {
        const inspected = inspect();
        assert.equal(inspected.files,1); assert.equal(inspected.payload_bytes,8);
      }
    };
    await checkInspect(bindHelper(execFileSync('/usr/bin/git',['--no-replace-objects','-C',current,'show','aa77b4b1935438e071230e81894d45da69cec129:.github/actions/full-regression-cache/run.mjs'],{encoding:'utf8'})));
    assert.equal(await fs.readFile(marker,'utf8'),'ran'); await fs.unlink(marker);
    await checkInspect(bindHelper(await fs.readFile(path.join(directory,'.github/actions/full-regression-cache/run.mjs'),'utf8')));
    await assert.rejects(fs.stat(marker),{code:'ENOENT'});
    await fs.rm(cache,{recursive:true});
    await sdk.tar.extractTar(packed,'zstd-without-long',sandbox);
    assert.equal(await fs.readFile(path.join(cache,'payload'),'utf8'),'original');
    assert.doesNotMatch(await fs.readFile(path.join(repositoryRoot,'scripts/ci-trusted-full-regression-cache-transport.mjs'),'utf8'),/verifyCandidateReadAuthority/);
    const identity = {head:git('rev-parse','HEAD'),selectedSource:source,
      resolvedSource:tools.resolveCandidateSource(source,repositoryRoot,poisoned),platform:'linux',uid:1001,gid:1001};
    const environment = {GITHUB_ACTIONS:'true',GITHUB_REPOSITORY:'nil-studio/oasis7',
      GITHUB_REF:'refs/heads/main',GITHUB_WORKFLOW_REF:'nil-studio/oasis7/.github/workflows/rust-full.yml@refs/heads/main',
      GITHUB_SHA:policy,GITHUB_WORKFLOW_SHA:policy,GITHUB_JOB:'candidate-full-regression',
      GITHUB_RUN_ID:'123',GITHUB_RUN_ATTEMPT:'1',GITHUB_EVENT_NAME:'workflow_dispatch',
      RUNNER_ENVIRONMENT:'github-hosted',RUNNER_OS:'Linux',RUNNER_ARCH:'X64',
      ACTIONS_CACHE_SERVICE_V2:'True',ACTIONS_CACHE_MODE:'read'};
    const dispatch = {run_mode:'full',source_ref:source};
    const historical = await import(pathToFileURL(path.join(repositoryRoot,'scripts/ci-trusted-full-regression-cache-transport.mjs')));
    assert.throws(() => historical.verifyFullCacheAuthority(environment,identity,'restore',dispatch));
    tools.verifyCandidateReadAuthority(environment,identity,'restore',dispatch,'wasm-bindgen');
    await assert.rejects(tools.verifyCandidatePolicyTools(directory,repositoryRoot,source),/differs/);
    const dependency = path.join(directory,'scripts/ci_process_runner.py');
    await fs.appendFile(dependency,'\n# changed\n');
    await assert.rejects(tools.verifyCandidatePolicyTools(directory,repositoryRoot,policy),/differs/);
    await fs.unlink(dependency);
    await assert.rejects(tools.verifyCandidatePolicyTools(directory,repositoryRoot,policy),{code:'ENOENT'});
    for (const name of candidatePolicyFiles) await fs.copyFile(path.join(repositoryRoot,name),path.join(directory,name));
    await assert.rejects(tools.verifyCandidatePolicyTools(directory,repositoryRoot,policy,poisoned),/differs/);
  } finally { await fs.rm(root,{recursive:true,force:true}); }
});

test('only the dedicated trusted main full workflow and exact source are authorized', () => {
  const env = {
    GITHUB_ACTIONS: 'true',
    GITHUB_REPOSITORY: 'nil-studio/oasis7',
    GITHUB_REF: 'refs/heads/main',
    GITHUB_WORKFLOW_REF: 'nil-studio/oasis7/.github/workflows/rust-full.yml@refs/heads/main',
    GITHUB_JOB: 'full-regression',
    GITHUB_SHA: sha,
    GITHUB_WORKFLOW_SHA: sha,
    GITHUB_RUN_ID: '1234',
    GITHUB_RUN_ATTEMPT: '1',
    GITHUB_EVENT_NAME: 'schedule',
    RUNNER_ENVIRONMENT: 'github-hosted',
    RUNNER_OS: 'Linux',
    RUNNER_ARCH: 'X64',
    ACTIONS_CACHE_SERVICE_V2: 'True',
    ACTIONS_CACHE_MODE: 'write',
  };
  const identity = {head: sha, selectedSource: sha, platform: 'linux', uid: 1001, gid: 1001};
  verifyFullCacheAuthority(env, identity, 'save');
  verifyFullCacheAuthority({...env, ACTIONS_CACHE_MODE:'read'}, identity, 'restore');
  for (const [key, value] of [
    ['GITHUB_REF', 'refs/pull/1/merge'],
    ['GITHUB_REPOSITORY', 'fork/oasis7'],
    ['GITHUB_WORKFLOW_REF', 'nil-studio/oasis7/.github/workflows/rust-full.yml@refs/heads/fake'],
    ['GITHUB_WORKFLOW_REF', 'nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main'],
    ['GITHUB_JOB', 'candidate-full-regression'],
    ['GITHUB_WORKFLOW_SHA', digest.slice(0, 40)],
    ['RUNNER_ARCH', 'ARM64'],
    ['RUNNER_ENVIRONMENT', 'self-hosted'],
    ['ACTIONS_CACHE_SERVICE_V2', 'false'],
    ['ACTIONS_CACHE_MODE', 'read'],
  ]) {
    assert.throws(() => verifyFullCacheAuthority({...env, [key]:value}, identity, 'save'));
  }
  assert.throws(() => verifyFullCacheAuthority(env, {...identity, uid:0}, 'save'));
  const dispatch = {...env, GITHUB_EVENT_NAME:'workflow_dispatch'};
  verifyFullCacheAuthority(dispatch, identity, 'save', {run_mode:'full', source_ref:''});
  verifyFullCacheAuthority({...dispatch, ACTIONS_CACHE_MODE:'read'}, identity, 'restore', {run_mode:'full', source_ref:sha});
  assert.throws(() => verifyFullCacheAuthority({...dispatch, GITHUB_WORKFLOW_REF:'nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main'}, identity, 'restore', {run_mode:'full', source_ref:sha}));
  for (const source_ref of [sha, 'main']) {
    verifyFullCacheAuthority(dispatch, identity, 'save', {run_mode:'full', source_ref});
    assert.throws(() => verifyFullCacheAuthority(
      dispatch, {...identity, selectedSource:digest.slice(0, 40)}, 'save', {run_mode:'full', source_ref}));
  }
  assert.throws(() => verifyFullCacheAuthority(dispatch, identity, 'save', {run_mode:'fast'}));
});

test('SDK restores only the exact validated role archive before reporting hit', async () => {
  const inspect = async (archive, layout) => {
    assert.equal(archive, '/archive');
    assert.equal(layout.member, '../../_temp/ci-tools/trunk-x86_64-unknown-linux-gnu.tar.gz');
  };
  const restoreCache = async (paths, key, aliases, options) => {
    assert.deepEqual(paths, [trunk.actualRawPath]);
    assert.deepEqual(aliases, []);
    assert.equal(options.archiveWorkingDirectory, cwd);
    await options.beforeExtract('/archive','zstd-without-long',key);
    return key;
  };
  assert.equal(await restoreFullCache({restoreCache}, 'trunk', trunk, inspect), true);
  await assert.rejects(restoreFullCache({restoreCache}, 'trunk', trunk, async () => {throw Error('archive rejected');}), /archive rejected/);
  await assert.rejects(restoreFullCache({restoreCache: async () => trunk.actualKey}, 'trunk', trunk, inspect), /unverified/);
  await assert.rejects(restoreFullCache({
    restoreCache: async (_paths, key, _aliases, options) => options.beforeExtract('/archive','zstd-without-long',key+'bad'),
  }, 'trunk', trunk, inspect), /unexpected key/);
  assert.equal(await restoreFullCache({restoreCache: async () => undefined}, 'trunk', trunk, inspect), false);
});

test('save requires the original step phase, miss, success and measured repository admission', async () => {
  let saves = 0;
  const saveCache = async (paths,key,options) => {
    assert.deepEqual(paths, [trunk.actualRawPath]);
    assert.equal(key,trunk.actualKey);
    assert.equal(options.archiveWorkingDirectory,cwd);
    saves += 1;
    return 22;
  };
  const state = {phase:'post', success:true, cacheHit:false};
  const admission = {allowed:true, key:trunk.actualKey, repositoryBudgetBytes:30_000_000_000, uploadBoundBytes:8_000_000};
  assert.equal(await saveFullCache({saveCache}, 'trunk', trunk, state, admission), true);
  for (const change of [{phase:'before-full'}, {cacheHit:true}, {success:false}]) {
    assert.equal(await saveFullCache({saveCache}, 'trunk', trunk, {...state,...change}, admission), false);
  }
  for (const change of [{allowed:false}, {key:'wrong'}, {uploadBoundBytes:0}, {repositoryBudgetBytes:1}, {repositoryBudgetBytes:20_000_000_000, uploadBoundBytes:20_000_000_001}, {uploadBoundBytes:30_000_000_001}]) {
    assert.equal(await saveFullCache({saveCache}, 'trunk', trunk, state, {...admission,...change}), false);
  }
  assert.equal(saves,1);
  assert.equal(await saveFullCache({saveCache}, 'trunk', trunk, state,
    {...admission, repositoryBudgetBytes:20_000_000_000}), true);
  assert.equal(saves,2);
});

test('bindgen and sentinel keep their original in-job save gates', async () => {
  const bindgen = {
    actualRawPath:'/home/runner/.cache/oasis7/wasm-bindgen-cli/0.2.127',
    actualKey:`wasm-bindgen-cli-v1-Linux-X64-1.96.0-0.2.127-${digest}`,
    rustToolchain:'1.96.0', bindgenLockVersion:'0.2.127', helpersHashFiles:digest,
  };
  const sentinel = {
    actualRawPath:'/home/runner/work/_temp/cache-permission-sentinel',
    actualKey:'oasis7-cache-permission-sentinel-trusted-v2',
  };
  const saves = [];
  const sdk = {saveCache: async (paths,key) => { saves.push({paths,key}); return 5; }};
  const state = {phase:'before-full', success:true, cacheHit:false, prepareOutcome:'success'};
  const admission = metadata => ({
    allowed:true, key:metadata.actualKey, repositoryBudgetBytes:30_000_000_000, uploadBoundBytes:1,
  });
  for (const change of [{phase:'post'}, {cacheHit:true}, {prepareOutcome:'failure'}]) {
    assert.equal(await saveFullCache(sdk, 'wasm-bindgen', bindgen, {...state,...change}, admission(bindgen)), false);
  }
  assert.equal(await saveFullCache(sdk, 'wasm-bindgen', bindgen, state, admission(bindgen)), true);
  assert.equal(await saveFullCache(sdk, 'sentinel', sentinel, {phase:'before-full',success:true}, admission(sentinel)), true);
  await assert.rejects(restoreFullCache({}, 'sentinel', sentinel), /write-only/);
  assert.deepEqual(saves, [bindgen,sentinel].map(m => ({paths:[m.actualRawPath],key:m.actualKey})));
});


test('only a regular checked-in Viewer lock is handed to upstream hashing', async () => {
  const workspace = await fs.mkdtemp(path.join(await fs.realpath(os.tmpdir()), 'full-cache-lock-'));
  const directory = path.join(workspace, 'crates/oasis7_viewer');
  const lock = path.join(directory, 'package-lock.json');
  try {
    await fs.mkdir(directory, {recursive:true});
    let checks = 0;
    const hashFiles = async (filename, root) => {
      assert.equal(filename, lock);
      assert.equal(root, workspace);
      checks += 1;
      return digest;
    };
    await assert.rejects(verifiedNpmLockDigest(workspace, hashFiles), {code:'ENOENT'});
    await fs.writeFile(lock, '{}');
    assert.equal(await verifiedNpmLockDigest(workspace, hashFiles),digest);
    await fs.unlink(lock);
    await fs.symlink('/does-not-exist',lock);
    await assert.rejects(verifiedNpmLockDigest(workspace, hashFiles),/symlink/);
    await fs.unlink(lock);
    await fs.rmdir(directory);
    await fs.symlink('/does-not-exist',directory);
    await assert.rejects(verifiedNpmLockDigest(workspace, hashFiles),/ancestor/);
    assert.equal(checks,1);
  } finally {
    await fs.rm(workspace,{force:true,recursive:true});
  }
});

test('cold destination permits absent directories but rejects unsafe existing ancestors', async () => {
  const root = await fs.mkdtemp(path.join(await fs.realpath(os.tmpdir()), 'full-cache-cold-'));
  const directory = path.join(root, 'tools');
  const payload = path.join(directory, 'nested', 'archive.tar.gz');
  try {
    assert.equal(await physicalPath(payload, true), null);
    await assert.rejects(physicalPath(payload), {code:'ENOENT'});
    await fs.symlink('/does-not-exist',directory);
    await assert.rejects(physicalPath(payload, true), /ancestor/);
    await fs.unlink(directory);
    await fs.writeFile(directory, 'not a directory');
    await assert.rejects(physicalPath(payload, true), /ancestor/);
  } finally {
    await fs.rm(root,{force:true,recursive:true});
  }
});
