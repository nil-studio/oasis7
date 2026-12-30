const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const siteRoot = path.join(repoRoot, 'site');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

// S1: Responsive topbar flex flow & un-clamped mobile subtitle
const stylesLayout = read('site/assets/styles_layout.css');
const stylesResponsive = read('site/assets/styles_responsive.css');
const stylesEntry = read('site/assets/styles.css');
assert.ok(!stylesLayout.includes('margin-right: 2.1rem'), 'S1: removed hardcoded 2.1rem menu-button margin');
assert.ok(stylesLayout.includes('html:not([data-js="true"]) .lang-switch'), 'S1: no-JS lang-switch keeps right alignment');
assert.ok(!stylesResponsive.includes('margin-right: 2.3rem'), 'S1: removed hardcoded 2.3rem menu-button margin');
assert.ok(!stylesResponsive.includes('-webkit-line-clamp'), 'S1: removed mobile subtitle line clamp');
assert.ok(!stylesEntry.includes('margin-right: 64px'), 'S1: removed 64px mobile menu-button margin override');

// S2 & S3: Full-width disclosures, visible portal-rules lead copy, secondary preview summary pill
assert.ok(
  stylesEntry.includes('.observatory.discovery-page:not(.content-page) :is(#world-laws, #contribute) { display: block; width: 100%;'),
  'S2: #world-laws and #contribute remain full-width collapsed and open',
);
assert.ok(
  stylesEntry.includes('.observatory.discovery-page:not(.content-page) .portal-rules > p:not(.eyebrow)'),
  'S2: portal-rules lead sentence stays visible above #world-laws link',
);
assert.ok(
  stylesEntry.includes('.observatory.discovery-page:not(.content-page) .preview-installation > summary { display: inline-flex;'),
  'S3: preview-installation summary uses secondary outlined disclosure pill',
);

// S4: Language choice persistence on devlog/observations, Story English Home label, Deck reduced-motion
for (const [rel, attr] of [
  ['site/devlog/index.html', 'data-lang-choice="en"'],
  ['site/devlog/first-iron-batch/index.html', 'data-lang-choice="en"'],
  ['site/devlog/discovery-first/index.html', 'data-lang-choice="en"'],
  ['site/observations/index.html', 'data-lang-choice="en"'],
  ['site/en/devlog/index.html', 'data-lang-choice="zh"'],
  ['site/en/devlog/first-iron-batch/index.html', 'data-lang-choice="zh"'],
  ['site/en/devlog/discovery-first/index.html', 'data-lang-choice="zh"'],
  ['site/en/observations/index.html', 'data-lang-choice="zh"'],
]) {
  assert.ok(read(rel).includes(attr), `S4: ${rel} persists ${attr}`);
}
const storyHtml = read('site/story/index.html');
assert.ok(storyHtml.includes('>English Home</a>') && storyHtml.includes('小说正文当前仅提供中文版'), 'S4: story language link clarifies English Home target');
for (const deckRel of ['site/deck/index.html', 'site/deck/en/index.html']) {
  const deckHtml = read(deckRel);
  assert.ok(deckHtml.includes('transition: prefersReducedMotion ? "none" : "slide"'), `S4: ${deckRel} disables slide transition under reduced motion`);
  assert.ok(deckHtml.includes('backgroundTransition: prefersReducedMotion ? "none" : "fade"'), `S4: ${deckRel} disables background fade under reduced motion`);
}
assert.ok(read('site/deck/deck.css').includes('@media (prefers-reduced-motion: reduce)'), 'S4: deck.css honors prefers-reduced-motion');

// S5 & S6: Unified asset version stamp, canonical oasis7.tech domain, and ZH terminology localization
const walkHtml = (dir) => {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'vendor' || entry.name === 'social') continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walkHtml(full));
    else if (entry.isFile() && entry.name.endsWith('.html')) out.push(full);
  }
  return out;
};
const assetAttrRe = /(?:href|src)="([^"]*?(?:assets\/(?:styles\.css|app\.js|release-candidate\.js)|deck\.css)[^"]*)"/g;
for (const htmlFile of walkHtml(siteRoot)) {
  const rel = path.relative(repoRoot, htmlFile);
  const content = fs.readFileSync(htmlFile, 'utf8');
  assert.ok(!content.includes('eng-cc.github.io/oasis7/'), `S5: ${rel} migrated off eng-cc.github.io`);
  for (const match of content.matchAll(assetAttrRe)) {
    assert.ok(match[1].endsWith('?v=20261230-ux-convergence'), `S5: ${rel} asset ${match[1]} carries unified ?v=20261230-ux-convergence`);
  }
  const isEnglishRoute = rel.startsWith('site/en/') || rel.startsWith('site/doc/en/') || rel.startsWith('site/deck/en/');
  if (!isEnglishRoute) {
    for (const rawEn of ['limited playable technical preview', 'closed beta', 'public launch', 'SCROLL TO DISCOVER']) {
      assert.ok(!content.includes(rawEn), `S6: Chinese page ${rel} must localize "${rawEn}"`);
    }
  }
}
assert.ok(read('site/index.html').includes('content="20261016-observatory"'), 'S5: preserved oasis7-site-build meta on ZH homepage');
assert.ok(read('site/en/index.html').includes('content="20261016-observatory"'), 'S5: preserved oasis7-site-build meta on EN homepage');
assert.ok(read('site/index.html').includes('向下滚动探索 ↓'), 'S6: localized scroll cue on ZH homepage');
assert.ok(read('site/en/index.html').includes('SCROLL TO DISCOVER ↓'), 'S6: retained English scroll cue on EN homepage');
const firstIronZh = read('site/devlog/first-iron-batch/index.html');
for (const expectedTerm of ['允许的一型冶炼炉', '4 份加热线圈', '2 份碳燃料', '1 份碳燃料']) {
  assert.ok(firstIronZh.includes(expectedTerm), `S6: first-iron-batch uses aligned term "${expectedTerm}"`);
}
for (const staleTerm of ['允许的冶炼炉', '热力线圈']) {
  assert.ok(!firstIronZh.includes(staleTerm), `S6: first-iron-batch removed drifted term "${staleTerm}"`);
}

// S3 & S4 runtime behavior in app.js: release status fallback state + menu outside-click & Escape focus restore
const appSource = read('site/assets/app.js');
class FakeNode {
  constructor(attrs = {}, textContent = '') {
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.listeners = {};
    this.children = [];
    this.focused = false;
    this.id = attrs.id || '';
    this.classList = { add() {}, remove() {}, toggle() {} };
  }
  getAttribute(k) { return this.attrs[k] ?? null; }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  hasAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k); }
  removeAttribute(k) { delete this.attrs[k]; }
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
  dispatch(type, event = {}) { for (const fn of this.listeners[type] || []) fn(event); }
  contains(target) { return target === this || this.children.includes(target); }
  focus() { this.focused = true; }
  querySelectorAll() { return []; }
}

(async () => {
  const root = new FakeNode();
  root.lang = 'zh-CN';
  const marker = new FakeNode({ 'data-historical-release-tag': '2026-06-03_v2' });
  const tag = new FakeNode({}, '2026-06-03_v2');
  const status = new FakeNode({}, '历史版本记录；尚未实时核对该版本资产。');
  const menu = new FakeNode({ id: 'site-nav-menu', 'data-open': 'false' });
  const toggle = new FakeNode({});
  const langToggle = new FakeNode({});
  const langPopover = new FakeNode({ 'data-open': 'false' });
  const outsideTarget = new FakeNode({});
  const docListeners = {};
  const document = {
    documentElement: root,
    addEventListener(type, fn) { (docListeners[type] ||= []).push(fn); },
    querySelector(sel) {
      return ({
        '[data-historical-release-tag]': marker,
        '[data-menu]': menu,
        '[data-menu-toggle]': toggle,
        '[data-lang-toggle]': langToggle,
        '[data-lang-popover]': langPopover,
      })[sel] || null;
    },
    querySelectorAll(sel) {
      return ({
        '[data-release-tag]': [tag],
        '[data-release-status]': [status],
      })[sel] || [];
    },
  };
  const window = {
    oasis7Release: require('../../site/assets/release-candidate.js'),
    localStorage: { getItem: () => '1', setItem() {} },
    navigator: { platform: 'Linux x86_64' },
    fetch: async () => { throw new Error('network blocked'); },
  };
  vm.runInNewContext(appSource, { document, window, Node: FakeNode });
  assert.equal(status.getAttribute('data-release-state'), 'checking');
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(status.getAttribute('data-release-state'), 'fallback');
  assert.ok(status.textContent.includes('在线核对暂不可用'), 'S3: explicit localized fallback message on release API failure');
  assert.equal(tag.textContent, '2026-06-03_v2', 'S3: static historical release tag preserved on failure');

  // Menu outside-click close & Escape focus restore
  toggle.dispatch('click');
  assert.equal(menu.getAttribute('data-open'), 'true');
  for (const fn of docListeners.click || []) fn({ target: outsideTarget });
  assert.equal(menu.getAttribute('data-open'), 'false', 'S4: outside click closes mobile nav menu');

  toggle.focused = false;
  toggle.dispatch('click');
  assert.equal(menu.getAttribute('data-open'), 'true');
  for (const fn of docListeners.keydown || []) fn({ key: 'Escape' });
  assert.equal(menu.getAttribute('data-open'), 'false');
  assert.equal(toggle.focused, true, 'S4: Escape closes mobile nav menu and restores focus to toggle');

  // Language popover Escape focus restore
  langToggle.focused = false;
  langToggle.dispatch('click');
  assert.equal(langPopover.getAttribute('data-open'), 'true');
  for (const fn of docListeners.keydown || []) fn({ key: 'Escape' });
  assert.equal(langPopover.getAttribute('data-open'), 'false');
  assert.equal(langToggle.focused, true, 'S4: Escape closes language popover and restores focus to langToggle');

  console.log('site-release-candidate-ux-slice3.test: OK (S1-S6 responsive topbar, layout stability, fallback status, focus/dismiss a11y, asset version parity & bilingual terminology)');
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
