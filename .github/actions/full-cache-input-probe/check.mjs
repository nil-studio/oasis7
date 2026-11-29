import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {statSync} from 'node:fs';
import {core} from '../../../vendor/actions-cache-explicit-context/index.mjs';
import {
  decodeFullCacheActionPath,
  fullRegressionCacheLayout,
} from '../../../scripts/ci-trusted-full-regression-cache-roles.mjs';

const role = core.getInput('role', {required: true});
const leaf = {
  trunk: 'ci-tools/trunk-x86_64-unknown-linux-gnu.tar.gz',
  sentinel: 'cache-permission-sentinel',
}[role];
assert.ok(leaf);
assert.equal(process.getuid(), 1001);
const oldInput = core.getInput('old-path', {required: true});
const marker = core.getInput('marker', {required: true});
const legacyPath = '/home/runner/work/_temp/' + leaf;
assert.equal(oldInput, '/__w/_temp/' + leaf);
assert.equal(marker, 'runner-temp:' + leaf);
assert.throws(() => decodeFullCacheActionPath(role, oldInput), /invalid runner-temp cache input/);
const canonical = statSync('/home/runner/work/_temp');
const mapped = statSync('/__w/_temp');
assert.deepEqual([mapped.dev, mapped.ino], [canonical.dev, canonical.ino]);

const trunkVersion = core.getInput('version');
const installerHashFiles = core.getInput('installer-digest');
const key = role === 'trunk'
  ? `trunk-archive-Linux-X64-${trunkVersion}-${installerHashFiles}`
  : 'oasis7-cache-permission-sentinel-trusted-v2';
const layout = fullRegressionCacheLayout(role, {
  actualRawPath: decodeFullCacheActionPath(role, marker), actualKey: key, trunkVersion, installerHashFiles,
});
assert.deepEqual(layout.rawPaths, [legacyPath]);
assert.equal(layout.archiveWorkingDirectory, '/home/runner/work/oasis7/oasis7');
assert.equal(layout.member, '../../_temp/' + leaf);
assert.equal(layout.key, key);
assert.equal(layout.version, createHash('sha256')
  .update([legacyPath, 'zstd-without-long', '1.0'].join('|')).digest('hex'));
assert.equal(layout.restore, role === 'trunk');
console.log(JSON.stringify({role, oldInput, marker, layout, cacheApiUsed: false}));
