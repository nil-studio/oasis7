const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

const appJs = read('site/assets/app.js');
const stylesCss = read('site/assets/styles.css');
const deckCss = read('site/deck/deck.css');

// Line-budget invariants
assert.ok(
  appJs.split('\n').length <= 800,
  `S43/S44: site/assets/app.js stays within 800-line budget (got ${appJs.split('\n').length})`,
);
assert.ok(
  stylesCss.split('\n').length <= 1000,
  `S45: site/assets/styles.css stays within 1000-line budget (got ${stylesCss.split('\n').length})`,
);
assert.ok(
  deckCss.split('\n').length <= 1030,
  `S47: site/deck/deck.css stays within 1030-line budget (got ${deckCss.split('\n').length})`,
);

// S45: @media (pointer: coarse) enforces >= 44px touch targets on .topbar .nav a
assert.ok(
  /@media\s*\(pointer:\s*coarse\)\s*\{[^}]*\.topbar\s+\.nav\s+a[^}]*min-height:\s*44px;/s.test(stylesCss),
  'S45: site/assets/styles.css enforces min-height: 44px on .topbar .nav a under @media (pointer: coarse)',
);

// S46: All 4 devlog article pages mark their active parent-section nav link with aria-current="true"
const devlogArticleExpectations = [
  ['site/devlog/discovery-first/index.html', '<a class="active" aria-current="true" href="../../devlog/">开发进展</a>'],
  ['site/en/devlog/discovery-first/index.html', '<a class="active" aria-current="true" href="../../../en/devlog/">Development</a>'],
  ['site/devlog/first-iron-batch/index.html', '<a class="active" aria-current="true" href="../../devlog/">开发进展</a>'],
  ['site/en/devlog/first-iron-batch/index.html', '<a class="active" aria-current="true" href="../../../en/devlog/">Development</a>'],
];
for (const [rel, expectedLink] of devlogArticleExpectations) {
  const html = read(rel);
  assert.ok(html.includes(expectedLink), `S46: ${rel} marks active section nav link with aria-current="true"`);
}

// S47: deck.css @media (max-width: 900px) uses >= 0.75rem (12px) on .deck-actions a and .deck-mobile-nav span
const tabletBlock = deckCss.match(/@media\s*\(max-width:\s*900px\)\s*\{[\s\S]*?\n\}/)?.[0] || '';
assert.ok(tabletBlock.length > 0, 'S47: found @media (max-width: 900px) block in site/deck/deck.css');
assert.ok(
  /\.deck-actions a\s*\{[^}]*font-size:\s*0\.75rem;/s.test(tabletBlock) &&
    /\.deck-mobile-nav span\s*\{[^}]*font-size:\s*0\.75rem;/s.test(tabletBlock) &&
    !tabletBlock.includes('font-size: 0.72rem;') &&
    !tabletBlock.includes('font-size: 0.74rem;'),
  'S47: <=900px deck typography raises .deck-actions a and .deck-mobile-nav span to 0.75rem (12px)',
);

// S48: RSS autodiscovery across all 9 docs/deck/story subpages, hreflang on /story/, and deck updateMobileNav pre-init guard
const rssExpectations = [
  ['site/story/index.html', '../feed.xml'],
  ['site/doc/cn/index.html', '../../feed.xml'],
  ['site/doc/cn/project-overview.html', '../../feed.xml'],
  ['site/doc/cn/viewer-manual.html', '../../feed.xml'],
  ['site/doc/en/index.html', '../../en/feed.xml'],
  ['site/doc/en/project-overview.html', '../../en/feed.xml'],
  ['site/doc/en/viewer-manual.html', '../../en/feed.xml'],
  ['site/deck/index.html', '../feed.xml'],
  ['site/deck/en/index.html', '../../en/feed.xml'],
];
for (const [rel, expectedFeed] of rssExpectations) {
  const html = read(rel);
  assert.ok(
    html.includes(`<link rel="alternate" type="application/rss+xml" title="oasis7" href="${expectedFeed}" />`),
    `S48: ${rel} includes locale-matched RSS autodiscovery link (${expectedFeed})`,
  );
}

const storyHtml = read('site/story/index.html');
assert.ok(
  storyHtml.includes('<link rel="alternate" hreflang="zh-CN" href="https://oasis7.tech/story/" />') &&
    storyHtml.includes('<link rel="alternate" hreflang="x-default" href="https://oasis7.tech/story/" />'),
  'S48: site/story/index.html declares zh-CN and x-default hreflang links',
);

for (const rel of ['site/deck/index.html', 'site/deck/en/index.html']) {
  const html = read(rel);
  assert.ok(
    html.includes('Number.isInteger(indices.h)') && html.includes('!Number.isInteger(total) || total <= 0'),
    `S48: ${rel} guards updateMobileNav() against uninitialized Reveal slide indices/totals`,
  );
}

// S43 & S44: Runtime VM verification of code-copy rapid-click timer cancellation and disclosure focusout closing
class FakeNodeBase {}
class FakeEl extends FakeNodeBase {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    super();
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.id = attrs.id || '';
    this.textContent = textContent;
    this.children = [];
    this.parentNode = null;
    this.listeners = {};
    this.focusCalls = 0;
    this.classList = { add() {}, remove() {}, toggle() {}, contains: () => false };
  }
  getAttribute(k) {
    return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null;
  }
  setAttribute(k, v) {
    this.attrs[k] = String(v);
    if (k === 'id') this.id = String(v);
  }
  hasAttribute(k) {
    return Object.prototype.hasOwnProperty.call(this.attrs, k);
  }
  removeAttribute(k) {
    delete this.attrs[k];
  }
  appendChild(child) {
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  insertBefore(node, ref) {
    node.parentNode = this;
    const idx = this.children.indexOf(ref);
    if (idx >= 0) this.children.splice(idx, 0, node);
    else this.children.push(node);
    return node;
  }
  contains(target) {
    if (!target) return false;
    let cur = target;
    while (cur) {
      if (cur === this) return true;
      cur = cur.parentNode || null;
    }
    return false;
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
  closest() {
    return null;
  }
  querySelector(sel) {
    if (sel === 'code') return this.children.find((c) => c.tagName === 'CODE') || null;
    return null;
  }
  querySelectorAll() {
    return [];
  }
}

(async () => {
  const docRoot = new FakeEl('html');
  docRoot.lang = 'zh-CN';

  const mainEl = new FakeEl('main', { id: 'top', class: 'docs-main' });
  const sec = new FakeEl('section', { id: 'quickstart' });
  const pre = new FakeEl('pre');
  pre.appendChild(new FakeEl('code', {}, 'cargo test'));
  sec.appendChild(pre);
  mainEl.appendChild(sec);

  const menuToggle = new FakeEl('button', { 'data-menu-toggle': '', 'aria-expanded': 'false' }, '☰');
  const menuLink = new FakeEl('a', { href: '#quickstart' }, '快速开始');
  const menu = new FakeEl('nav', { 'data-menu': '', 'data-open': 'false' });
  menu.appendChild(menuLink);
  menu.querySelectorAll = (sel) => (sel === 'a' ? [menuLink] : []);

  const langToggle = new FakeEl('button', { 'data-lang-toggle': '', 'aria-expanded': 'false' });
  const langItemZh = new FakeEl('a', { href: 'index.html', 'data-lang-item': '' }, '中文');
  const langItemEn = new FakeEl('a', { href: '../en/index.html', 'data-lang-item': '' }, 'English');
  const langPopover = new FakeEl('div', { 'data-lang-popover': '', 'data-open': 'false' });
  langPopover.appendChild(langItemZh);
  langPopover.appendChild(langItemEn);
  langPopover.querySelectorAll = (sel) => (sel === 'a' ? [langItemZh, langItemEn] : []);

  const outsideFocusTarget = new FakeEl('a', { href: '#catalog' }, '文档目录');

  const timers = new Map();
  let nextTimerId = 1;
  let clearedCount = 0;

  const appWin = {
    location: {
      href: 'https://oasis7.tech/doc/cn/viewer-manual.html',
      pathname: '/doc/cn/viewer-manual.html',
      search: '',
      hash: '',
      origin: 'https://oasis7.tech',
    },
    navigator: {
      language: 'zh-CN',
      languages: ['zh-CN'],
      clipboard: { writeText: async () => {} },
    },
    localStorage: { getItem: () => 'zh', setItem() {} },
    innerHeight: 900,
    matchMedia: () => ({ matches: true }),
    requestAnimationFrame: (fn) => fn(),
    setTimeout: (fn) => {
      const id = nextTimerId++;
      timers.set(id, fn);
      return id;
    },
    clearTimeout: (id) => {
      if (timers.delete(id)) clearedCount += 1;
    },
    addEventListener() {},
    oasis7Release: { releaseApi: () => '', assetUrl: (_c, u) => u, fromRelease: () => ({}) },
  };

  const appDoc = {
    documentElement: docRoot,
    createElement: (tag) => new FakeEl(tag),
    querySelector: (sel) =>
      ({
        '[data-menu]': menu,
        '[data-menu-toggle]': menuToggle,
        '[data-lang-toggle]': langToggle,
        '[data-lang-popover]': langPopover,
        '.docs-main': mainEl,
      })[sel] || null,
    querySelectorAll: (sel) => {
      if (sel === '[data-lang-item]') return [langItemZh, langItemEn];
      if (sel === '.docs-main pre') return [pre];
      return [];
    },
    addEventListener() {},
  };

  vm.runInNewContext(appJs, { Node: FakeNodeBase, document: appDoc, window: appWin, URL, URLSearchParams });

  // S43: Rapid second copy cancels the first reset timer so early firing cannot wipe copied state
  const toolbar = sec.children.find((c) => c.attrs.class === undefined && c.className === 'doc-code-toolbar') ||
    sec.children[0];
  const copyBtn = toolbar.children.find((c) => c.getAttribute('data-doc-code-copy') === 'true');
  assert.ok(copyBtn, 'S43: doc code copy button created');

  copyBtn.dispatch('click', {});
  await new Promise((r) => setImmediate(r));
  assert.equal(copyBtn.getAttribute('data-copied'), 'true');
  assert.equal(timers.size, 1, 'S43: first copy schedules one reset timer');
  const firstTimerId = [...timers.keys()][0];

  copyBtn.dispatch('click', {});
  await new Promise((r) => setImmediate(r));
  assert.equal(clearedCount, 1, 'S43: second rapid copy clears the prior reset timer');
  assert.equal(timers.has(firstTimerId), false, 'S43: stale first timer was cancelled');
  assert.equal(timers.size, 1, 'S43: only the fresh reset timer remains active');
  assert.equal(copyBtn.getAttribute('data-copied'), 'true');

  const secondTimerFn = [...timers.values()][0];
  secondTimerFn();
  assert.equal(copyBtn.getAttribute('data-copied'), null, 'S43: fresh timer cleanly resets copied state');

  // S44: Mobile menu and langPopover remain open on internal focus move, and close when focus tabs outside
  menuToggle.dispatch('click', {});
  assert.equal(menu.getAttribute('data-open'), 'true');
  assert.equal(menuToggle.getAttribute('aria-expanded'), 'true');

  menuToggle.dispatch('focusout', { relatedTarget: menuLink });
  assert.equal(menu.getAttribute('data-open'), 'true', 'S44: focus moving into menu link keeps menu open');

  menu.dispatch('focusout', { relatedTarget: outsideFocusTarget });
  assert.equal(menu.getAttribute('data-open'), 'false', 'S44: focus tabbing outside menu & toggle closes menu');
  assert.equal(menuToggle.getAttribute('aria-expanded'), 'false');

  langToggle.dispatch('click', {});
  assert.equal(langPopover.getAttribute('data-open'), 'true');
  langPopover.dispatch('focusout', { relatedTarget: langItemEn });
  assert.equal(langPopover.getAttribute('data-open'), 'true', 'S44: focus moving within langPopover keeps it open');

  langPopover.dispatch('focusout', { relatedTarget: outsideFocusTarget });
  assert.equal(langPopover.getAttribute('data-open'), 'false', 'S44: focus tabbing outside langPopover & toggle closes popover');
  assert.equal(langToggle.getAttribute('aria-expanded'), 'false');

  console.log('ok: site Slice UX-30 (S43-S48) tests passed');
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
