const assert = require('node:assert/strict');
const {fromRelease, assetUrl, filenames, latestApi, releaseApi} = require('../../site/assets/release-candidate.js');
const base = 'https://github.com/nil-studio/oasis7/releases/download';
const release = (names = Object.values(filenames), tag = 'candidate-2') => ({tag_name: tag, published_at: '2026-10-14T00:00:00Z', assets: names.map(name => ({name, browser_download_url: `${base}/${tag}/${name}`}))});
assert.equal(latestApi, 'https://api.github.com/repos/nil-studio/oasis7/releases/latest');
const history = '2026-06-03_v2';
assert.equal(releaseApi(), latestApi);
assert.equal(releaseApi(history), 'https://api.github.com/repos/nil-studio/oasis7/releases/tags/2026-06-03_v2');
assert.equal(releaseApi('tag/with slash'), 'https://api.github.com/repos/nil-studio/oasis7/releases/tags/tag%2Fwith%20slash');
assert.throws(() => fromRelease(release(), history), /Unexpected release tag/);
assert.equal(fromRelease(release(Object.values(filenames), history), history).tag, history);

// GitHub's canonical release response after the repository transfer.
const transferred = fromRelease(release([
  'oasis7-checksums.txt', 'oasis7-linux-x64.deb', 'oasis7-linux-x86_64.AppImage',
  'oasis7-macos-x64.dmg', 'oasis7-windows-x64.exe',
], '2026-06-03_v2'));
for (const name of Object.values(filenames)) {
  assert.equal(assetUrl(transferred, `${base}/old/${name}`), `${base}/2026-06-03_v2/${name}`);
}
assert.equal(assetUrl(transferred, `${base}/old/oasis7-linux-x86_64.AppImage`), '');
assert.equal(transferred.notes, 'https://github.com/nil-studio/oasis7/releases/tag/2026-06-03_v2');

const fallback = `${base}/old/${filenames.windows}`;
assert.equal(assetUrl(null, fallback), fallback);
assert.equal(assetUrl(fromRelease(release()), fallback), `${base}/candidate-2/${filenames.windows}`);
for (const names of [[filenames.checksum], [filenames.windows], []]) {
  assert.equal(assetUrl(fromRelease(release(names)), fallback), '');
}
for (const bad of [{}, {...release(), tag_name: ''}, {...release(), published_at:'invalid'}, {...release(), draft:true}, {...release(), prerelease:true}, {...release(), assets:null}]) assert.throws(() => fromRelease(bad));
for (const url of ['javascript:alert(1)', `https://github.com/eng-cc/oasis7/releases/download/candidate-2/${filenames.windows}`, `${base}/old/${filenames.windows}`, `https://evil.test/${filenames.windows}`, `${base}/candidate-2/${filenames.windows}?redirect=x`]) {
  const data = release(); data.assets[0].browser_download_url = url;
  assert.equal(assetUrl(fromRelease(data), fallback), '');
}
const wrongChecksum = release();
wrongChecksum.assets.find(asset => asset.name === filenames.checksum).browser_download_url =
  `https://github.com/eng-cc/oasis7/releases/download/candidate-2/${filenames.checksum}`;
assert.equal(assetUrl(fromRelease(wrongChecksum), fallback), '');

const duplicate = release(); duplicate.assets.push(duplicate.assets[0]);
assert.equal(assetUrl(fromRelease(duplicate), fallback), '');
assert.equal(assetUrl(fromRelease(release([filenames.windows,filenames.checksum], 'new')), `${base}/old/${filenames.macos}`), '');
assert.equal(fromRelease({...release(),html_url:'https://evil.test'}).notes, 'https://github.com/nil-studio/oasis7/releases/tag/candidate-2');
// Execute the actual homepage app in a minimal DOM harness; keep the static
// bilingual marker and source URL checks in site-download-check.sh.
const vm = require('node:vm');
const fs = require('node:fs');
const path = require('node:path');
const app = fs.readFileSync(path.join(__dirname, '../../site/assets/app.js'), 'utf8');
const node = (attrs = {}, textContent = '') => ({
  attrs: {...attrs}, textContent, listeners: {},
  getAttribute(key) { return this.attrs[key] ?? null; },
  setAttribute(key, value) { this.attrs[key] = value; },
  removeAttribute(key) { delete this.attrs[key]; },
  addEventListener(key, fn) { this.listeners[key] = fn; },
  classList: {toggle() {}, remove() {}},
});
async function homepage(lang, response, pinned = history) {
  const marker = node({'data-historical-release-tag': pinned});
  const root = node(); root.lang = lang;
  const tag = node({}, history);
  const date = node({}, '2026-06-03');
  const notes = node({href: transferred.notes});
  const checksum = node({href: `${base}/${history}/${filenames.checksum}`});
  const status = node();
  const link = node({href: `${base}/${history}/${filenames.windows}`});
  const badge = node(), footnote = node();
  const buttons = ['windows', 'macos', 'linux'].map(platform => node({'data-download-platform-button': platform}));
  const sources = buttons.map(button => {
    const platform = button.getAttribute('data-download-platform-button');
    const source = node({'data-download-platform-source': platform, 'data-download-source-url': `${base}/${history}/${filenames[platform]}`});
    source.querySelector = selector => ({
      '[data-download-source-badge]': node({}, 'historical badge'),
      '[data-download-source-footnote]': node({}, 'historical footnote'),
    })[selector] || null;
    return source;
  });
  const surface = node();
  surface.querySelectorAll = selector => ({
    '[data-download-platform-button]': buttons, '[data-download-platform-source]': sources,
  })[selector] || [];
  surface.querySelector = selector => ({
    '[data-download-primary-link]': link, '[data-download-primary-badge]': badge,
    '[data-download-primary-footnote]': footnote,
  })[selector] || null;
  const document = {
    documentElement: root,
    querySelector: selector => selector === '[data-historical-release-tag]' && pinned ? marker : null,
    querySelectorAll: selector => ({
      '[data-download-surface]': [surface], '[data-release-tag]': [tag],
      '[data-release-date]': [date], '[data-release-notes-link]': [notes],
      'a[href*="oasis7-checksums.txt"]': [checksum], '[data-release-status]': [status],
    })[selector] || [],
  };
  const requests = [];
  const window = {
    oasis7Release: require('../../site/assets/release-candidate.js'),
    localStorage: {getItem: () => '1'},
    navigator: {platform: 'Win32'},
    fetch: async url => { requests.push(url); return {ok: true, json: async () => response}; },
  };
  vm.runInNewContext(app, {document, window});
  await new Promise(resolve => setImmediate(resolve));
  return {requests, tag, notes, checksum, link, badge, footnote, buttons};
}
(async () => {
  for (const lang of ['zh-CN', 'en']) {
    // A valid response must retain the historical tag and matching links for
    // every platform; an unexpected newer response may never replace them.
    for (const response of [release(Object.values(filenames), history), release()]) {
      const h = await homepage(lang, response);
      assert.deepEqual(h.requests, [releaseApi(history)]);
      assert.equal(h.tag.textContent, history);
      assert.equal(h.notes.getAttribute('href'), transferred.notes);
      assert.equal(h.checksum.getAttribute('href'), `${base}/${history}/${filenames.checksum}`);
      for (const [i, platform] of ['windows', 'macos', 'linux'].entries()) {
        h.buttons[i].listeners.click();
        assert.equal(h.link.getAttribute('href'), `${base}/${history}/${filenames[platform]}`);
        assert.equal(h.badge.textContent, 'historical badge');
        assert.equal(h.footnote.textContent, 'historical footnote');
      }
    }
    const missing = await homepage(lang, release([filenames.windows], history));
    assert.equal(missing.link.getAttribute('href'), null);
    assert.equal(missing.checksum.getAttribute('href'), null);
    assert.equal(missing.link.getAttribute('aria-disabled'), 'true');
    const latest = await homepage(lang, release(), '');
    assert.deepEqual(latest.requests, [latestApi]);
    assert.equal(latest.tag.textContent, 'candidate-2');
    assert.equal(latest.link.getAttribute('href'), `${base}/candidate-2/${filenames.windows}`);
  }
  console.log('site-release-candidate.test: OK (complete, missing, invalid, mismatched and duplicate assets; historical homepage pinned in both languages)');
})().catch(error => { console.error(error); process.exitCode = 1; });
