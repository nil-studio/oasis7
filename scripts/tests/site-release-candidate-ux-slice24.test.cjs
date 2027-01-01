const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

const zhHome = read('site/index.html');
const enHome = read('site/en/index.html');
const zhDocsHub = read('site/doc/cn/index.html');
const zhOverview = read('site/doc/cn/project-overview.html');
const zhManual = read('site/doc/cn/viewer-manual.html');
const zhDiscovery = read('site/devlog/discovery-first/index.html');
const zhIron = read('site/devlog/first-iron-batch/index.html');
const zhDeck = read('site/deck/index.html');
const storyHtml = read('site/story/index.html');
const stylesSections = read('site/assets/styles_sections.css');
const stylesLayout = read('site/assets/styles_layout.css');
const deckCss = read('site/deck/deck.css');
const appJs = read('site/assets/app.js');
const storyReaderJs = read('site/assets/story-reader.js');

// S31: Simplified Chinese docs, devlog articles, and roadshow deck localize residual English eyebrows & kickers
assert.ok(
  zhDocsHub.includes('<p class="eyebrow">游戏与引擎文档中心</p>') &&
    !zhDocsHub.includes('Game + Engine Docs Hub') &&
    !zhDocsHub.includes('Built for static hosting') &&
    !/<span class="doc-kicker">[A-Za-z0-9 +/-]+<\/span>/.test(zhDocsHub),
  'S31: site/doc/cn/index.html localizes hero eyebrow, all 11 .doc-kicker labels, and footer static-hosting note',
);
assert.ok(
  zhOverview.includes('<p class="eyebrow">项目总览</p>') &&
    zhOverview.includes('文档类型：项目说明与总览') &&
    !zhOverview.includes('Project Overview') &&
    !zhOverview.includes('Explanation / Overview'),
  'S31: site/doc/cn/project-overview.html localizes hero eyebrow and document type chip',
);
assert.ok(
  zhManual.includes('<p class="eyebrow">Viewer 使用手册</p>') && !zhManual.includes('Viewer Manual'),
  'S31: site/doc/cn/viewer-manual.html localizes hero eyebrow',
);
assert.ok(
  zhDiscovery.includes('<p class="eyebrow">开发日志</p>') && !zhDiscovery.includes('>DEVLOG<'),
  'S31: site/devlog/discovery-first/index.html localizes DEVLOG eyebrow to 开发日志',
);
assert.ok(
  zhIron.includes('<p class="eyebrow">开发日志</p>') && !zhIron.includes('>DEVLOG<'),
  'S31: site/devlog/first-iron-batch/index.html localizes DEVLOG eyebrow to 开发日志',
);
assert.ok(
  zhDeck.includes('<span class="deck-status-chip is-live">HTML 路演演示</span>') &&
    zhDeck.includes('>English Deck</a>') &&
    zhDeck.includes('oasis7 / 项目路演演示') &&
    zhDeck.includes('01 / 品类价值') &&
    zhDeck.includes('11 / 收口与入口') &&
    !/<(?:p|span) class="(?:slide-kicker|panel-tag|value-label|phase-label)">[^<]*[A-Za-z]{7,}[^<]*<\/(?:p|span)>/.test(zhDeck),
  'S31: site/deck/index.html localizes Chinese slide kickers, panel tags, value labels, and phase labels while keeping English Deck language link',
);

// S32: styles_sections.css enforces >=44px touch targets on download disclosures and .release-meta a
assert.ok(
  stylesSections.includes('.release-meta a {') &&
    /\.release-meta a\s*\{[^}]*min-height:\s*44px;/s.test(stylesSections),
  'S32: styles_sections.css enforces min-height: 44px on .release-meta a',
);
assert.ok(
  /\.landing-download \.download-support-card summary,\s*\.landing-download \.download-advanced summary\s*\{[^}]*min-height:\s*44px;/s.test(
    stylesSections,
  ),
  'S32: styles_sections.css enforces min-height: 44px on .download-support-card summary and .download-advanced summary',
);

// S34: deck.css resets .stack-layer:nth-child(n) transform at <= 1200px and stays <= 1030 lines
assert.ok(
  /@media\s*\(max-width:\s*1200px\)\s*\{[\s\S]*?\.stack-layer:nth-child\(n\)\s*\{\s*transform:\s*none;\s*\}/m.test(
    deckCss,
  ),
  'S34: site/deck/deck.css resets .stack-layer:nth-child(n) { transform: none; } at <= 1200px',
);
assert.ok(
  deckCss.split('\n').length <= 1030,
  `S34: site/deck/deck.css stays within 1030-line budget (got ${deckCss.split('\n').length})`,
);

// S35: #contribute opens same-site project-overview.html in current tab, removes 3rd duplicate Docs Hub link, and aligns .cta-row button hierarchy
for (const [label, html, overviewHref] of [
  ['site/index.html', zhHome, 'doc/cn/project-overview.html'],
  ['site/en/index.html', enHome, '../doc/en/project-overview.html'],
]) {
  const contributeMatch = html.match(/<section id="contribute"[\s\S]*?<\/section>/);
  assert.ok(contributeMatch, `S35: ${label} retains #contribute section`);
  const block = contributeMatch[0];
  assert.ok(
    block.includes(`href="${overviewHref}"`) &&
      !new RegExp(`href="${overviewHref.replace(/\./g, '\\.')}"[^>]*target="_blank"`).test(block),
    `S35: ${label} opens same-site ${overviewHref} in the current tab`,
  );
  const docItems = (block.match(/<ul class="doc-links">([\s\S]*?)<\/ul>/)?.[1].match(/<li>/g) || []).length;
  assert.equal(docItems, 4, `S35: ${label} keeps 4 deep-read items without a redundant 3rd Docs Hub link inside .doc-links`);
}
const extractFollowButtons = (html) => {
  const contribute = html.match(/<section id="contribute"[\s\S]*?<\/section>/)?.[0] || '';
  const firstCta = contribute.match(/<div class="cta-row">([\s\S]*?)<\/div>/)?.[1] || '';
  return Array.from(firstCta.matchAll(/class="(button [^"]+)"/g), (m) => m[1]);
};
assert.deepEqual(
  extractFollowButtons(zhHome),
  ['button ghost', 'button secondary', 'button primary'],
  'S35: ZH homepage Follow-Without-Installing CTA hierarchy matches ghost -> secondary -> primary',
);
assert.deepEqual(
  extractFollowButtons(zhHome),
  extractFollowButtons(enHome),
  'S35: ZH and EN homepages use identical Follow-Without-Installing CTA button hierarchy',
);

// S36 static checks: /story/ removes duplicate .reader-nav-header + ⌕, localizes English 首页, adds bottom footer, and enforces 44px touch targets
assert.ok(
  !storyHtml.includes('reader-nav-header') && !storyHtml.includes('⌕'),
  'S36: site/story/index.html removes redundant .reader-nav-header title and non-interactive ⌕ glyph inside TOC disclosure',
);
assert.ok(
  storyHtml.includes('>English 首页</a>') && storyHtml.includes('<footer class="footer">'),
  'S36: site/story/index.html localizes English 首页 nav link and adds bottom <footer class="footer"> return links',
);
assert.ok(
  /\.reader-recovery a,\s*\.reader-recovery button,\s*\.story-page \.reference-details a\s*\{[^}]*min-height:\s*44px;/s.test(
    stylesLayout,
  ) && stylesLayout.includes('.story-reader[data-reader-state="ready"] .reader-recovery {\n  display: none;\n}'),
  'S36: styles_layout.css enforces >=44px touch height on .reader-recovery and .story-page .reference-details links while preserving ready-state hide rule',
);

// S33 + S36 runtime VM checks
assert.ok(
  appJs.split('\n').length <= 800,
  `S33: site/assets/app.js stays within 800-line budget (got ${appJs.split('\n').length})`,
);

class FakeNode {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.listeners = {};
    this.children = [];
    this.focusCalls = 0;
    this.hidden = Boolean(attrs.hidden);
    this.open = Boolean(attrs.open);
    this.innerHTML = '';
    this.classList = { add() {}, remove() {}, toggle() {} };
  }
  getAttribute(k) {
    return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null;
  }
  setAttribute(k, v) {
    this.attrs[k] = String(v);
  }
  hasAttribute(k) {
    return Object.prototype.hasOwnProperty.call(this.attrs, k);
  }
  removeAttribute(k) {
    delete this.attrs[k];
  }
  addEventListener(type, fn) {
    (this.listeners[type] ||= []).push(fn);
  }
  dispatch(type, event = {}) {
    for (const fn of this.listeners[type] || []) fn(event);
  }
  focus() {
    this.focusCalls += 1;
  }
  scrollIntoView() {}
  querySelector() {
    return null;
  }
  querySelectorAll() {
    return [];
  }
}

const runReleaseCheck = async (lang, prefixText) => {
  const root = new FakeNode('html');
  root.lang = lang;
  const marker = new FakeNode('section', { 'data-historical-release-tag': '2026-06-03_v2' });
  const tagNode = new FakeNode('strong', {}, '2026-06-03_v2');
  const dateNode = new FakeNode('span', { 'data-release-date-prefix': prefixText }, '');
  const statusNode = new FakeNode('p', {}, 'static');
  let resolveFetch;
  const fetchPromise = new Promise((resolve) => {
    resolveFetch = resolve;
  });
  const doc = {
    documentElement: root,
    addEventListener() {},
    querySelector: (sel) => (sel === '[data-historical-release-tag]' ? marker : null),
    querySelectorAll: (sel) =>
      ({
        '[data-release-tag]': [tagNode],
        '[data-release-date]': [dateNode],
        '[data-release-status]': [statusNode],
      })[sel] || [],
  };
  const win = {
    oasis7Release: require('../../site/assets/release-candidate.js'),
    localStorage: { getItem: () => '1', setItem() {} },
    navigator: { platform: 'Linux x86_64' },
    setTimeout: () => 1,
    clearTimeout() {},
    fetch: () => fetchPromise,
  };
  vm.runInNewContext(appJs, { document: doc, window: win, Node: FakeNode, Intl });
  const checkingText = statusNode.textContent;
  assert.equal(statusNode.getAttribute('data-release-state'), 'checking');
  resolveFetch({
    ok: true,
    json: async () => ({
      tag_name: '2026-06-03_v2',
      published_at: '2026-06-03T12:00:00Z',
      html_url: 'https://github.com/nil-studio/oasis7/releases/tag/2026-06-03_v2',
      assets: [],
    }),
  });
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
  return { checkingText, dateText: dateNode.textContent, loadedState: statusNode.getAttribute('data-release-state') };
};

(async () => {
  // S33: Chinese page shows localized checking text and preserves full-width Chinese colon "："
  const zhRes = await runReleaseCheck('zh-CN', '发布时间');
  assert.equal(zhRes.checkingText, '正在核对历史版本发行元数据…', 'S33: ZH checking state updates visible status copy');
  assert.equal(zhRes.loadedState, 'loaded');
  assert.ok(
    zhRes.dateText.startsWith('发布时间：') && !zhRes.dateText.startsWith('发布时间: '),
    `S33: ZH release date preserves full-width Chinese colon (got "${zhRes.dateText}")`,
  );

  // S33: English page shows English checking text and ASCII ": "
  const enRes = await runReleaseCheck('en', 'Published');
  assert.equal(enRes.checkingText, 'Checking historical release metadata…', 'S33: EN checking state updates visible status copy');
  assert.ok(
    enRes.dateText.startsWith('Published: '),
    `S33: EN release date keeps ASCII colon + space (got "${enRes.dateText}")`,
  );

  // S36: Story reader performs a single focus call on user chapter switch (no pre-fetch panel bounce) and focuses [data-story-retry] on load failure
  const btn1 = new FakeNode('button', { 'data-story-src': 'releases/v50/volume-01-chapter-01.md' }, '第一章');
  const btn2 = new FakeNode('button', { 'data-story-src': 'releases/v50/volume-01-chapter-02.md' }, '第二章');
  const btnErr = new FakeNode('button', { 'data-story-src': 'releases/v50/missing.md' }, '第三章');
  const status = new FakeNode('div', {});
  const heading = new FakeNode('h1', {}, '第二章');
  const content = new FakeNode('div', {});
  content.querySelector = (sel) => (sel === 'h1, h2, h3' ? heading : null);
  const panel = new FakeNode('article', { class: 'reader-panel', tabindex: '-1' });
  const navSummary = new FakeNode('summary', {}, '章节目录');
  const navDetails = new FakeNode('details', { class: 'reader-nav-details', open: true });
  navDetails.querySelector = (sel) => (sel === 'summary' ? navSummary : null);
  const retryBtn = new FakeNode('button', { 'data-story-retry': '' }, '重试当前章节');
  const originalLink = new FakeNode('a', { 'data-story-original': '' });
  const reader = new FakeNode('section', { 'data-story-reader': '', 'data-story-default': 'releases/v50/volume-01-chapter-01.md' });
  reader.querySelectorAll = (sel) => (sel === '[data-story-src]' ? [btn1, btn2, btnErr] : []);
  reader.querySelector = (sel) =>
    ({
      '[data-story-status]': status,
      '[data-story-content]': content,
      '.reader-panel': panel,
      '.reader-nav-details': navDetails,
      '[data-story-retry]': retryBtn,
      '[data-story-original]': originalLink,
    })[sel] || null;

  const storyDoc = {
    querySelector: (sel) => (sel === '[data-story-reader]' ? reader : null),
    querySelectorAll: () => [],
    addEventListener() {},
  };
  const storyWin = {
    location: { href: 'https://oasis7.tech/story/', search: '', protocol: 'https:' },
    history: { replaceState() {}, pushState() {} },
    matchMedia: () => ({ matches: true }),
    addEventListener() {},
    fetch: async (src) => {
      if (src.includes('missing')) throw new Error('network error');
      return { ok: true, text: async () => `# ${src}\n\n正文段落。` };
    },
  };
  vm.runInNewContext(storyReaderJs, { document: storyDoc, window: storyWin, URL, URLSearchParams });
  await new Promise((r) => setImmediate(r));

  panel.focusCalls = 0;
  heading.focusCalls = 0;
  btn2.dispatch('click');
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
  assert.equal(panel.focusCalls, 0, 'S36: panel is not pre-focused before fetch when chapter heading receives focus');
  assert.equal(heading.focusCalls, 1, 'S36: loaded chapter heading receives focus exactly once');

  retryBtn.focusCalls = 0;
  btnErr.dispatch('click');
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
  assert.equal(reader.getAttribute('data-reader-state'), 'error');
  assert.equal(retryBtn.focusCalls, 1, 'S36: failed user-initiated chapter load moves keyboard focus to [data-story-retry]');

  console.log('ok: site Slice UX-24 (S31-S36) tests passed');
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
