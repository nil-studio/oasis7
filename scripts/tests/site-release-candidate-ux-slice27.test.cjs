const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

// S37: All 14 docs, devlog, observations, and deck subpages carry absolute https og:image, matching og:url, and twitter:card
const ogExpectations = [
  ['site/doc/cn/index.html', 'https://oasis7.tech/doc/cn/'],
  ['site/doc/cn/project-overview.html', 'https://oasis7.tech/doc/cn/project-overview.html'],
  ['site/doc/cn/viewer-manual.html', 'https://oasis7.tech/doc/cn/viewer-manual.html'],
  ['site/doc/en/index.html', 'https://oasis7.tech/doc/en/'],
  ['site/doc/en/project-overview.html', 'https://oasis7.tech/doc/en/project-overview.html'],
  ['site/doc/en/viewer-manual.html', 'https://oasis7.tech/doc/en/viewer-manual.html'],
  ['site/devlog/index.html', 'https://oasis7.tech/devlog/'],
  ['site/devlog/discovery-first/index.html', 'https://oasis7.tech/devlog/discovery-first/'],
  ['site/en/devlog/index.html', 'https://oasis7.tech/en/devlog/'],
  ['site/en/devlog/discovery-first/index.html', 'https://oasis7.tech/en/devlog/discovery-first/'],
  ['site/observations/index.html', 'https://oasis7.tech/observations/'],
  ['site/en/observations/index.html', 'https://oasis7.tech/en/observations/'],
  ['site/deck/index.html', 'https://oasis7.tech/deck/'],
  ['site/deck/en/index.html', 'https://oasis7.tech/deck/en/'],
];

for (const [rel, canonicalUrl] of ogExpectations) {
  const html = read(rel);
  assert.ok(
    html.includes(`<meta property="og:url" content="${canonicalUrl}" />`),
    `S37: ${rel} has canonical og:url ${canonicalUrl}`,
  );
  assert.ok(
    html.includes('<meta property="og:image" content="https://oasis7.tech/assets/images/og-cover.png" />') &&
      !html.includes('content="../../assets/images/og-cover.png"'),
    `S37: ${rel} uses absolute https og:image URL`,
  );
  assert.ok(
    html.includes('<meta name="twitter:card" content="summary_large_image" />'),
    `S37: ${rel} declares twitter:card summary_large_image`,
  );
  assert.ok(
    /<meta\s+property="og:title"\s+content="[^"]+"/i.test(html) &&
      /<meta\s+property="og:description"\s+content="[\s\S]*?"/i.test(html) &&
      /<meta\s+property="og:type"\s+content="(?:website|article)"/i.test(html),
    `S37: ${rel} includes og:title, og:description, and og:type`,
  );
}

// S38: styles_responsive.css enforces >=44px touch height, centered flex alignment, and full-width grid span on .story-page .docs-hero .hero-overview-link
const stylesResponsive = read('site/assets/styles_responsive.css');
assert.ok(
  /\.hero-overview-link\s*\{[^}]*justify-content:\s*center;[^}]*min-height:\s*44px;/s.test(stylesResponsive),
  'S38: styles_responsive.css centers .hero-overview-link and enforces min-height: 44px at <=900px',
);
assert.ok(
  /\.story-page\s+\.docs-hero\s+\.button\.primary,\s*\.story-page\s+\.docs-hero\s+\.hero-overview-link\s*\{[^}]*grid-column:\s*1\s*\/\s*-1;/s.test(
    stylesResponsive,
  ),
  'S38: .story-page .docs-hero .hero-overview-link spans full grid width (1 / -1) at <=900px',
);

// S40: Chinese discovery-first full-width colon + devlog/observations cross-navigation footer links
const zhDiscovery = read('site/devlog/discovery-first/index.html');
assert.ok(
  zhDiscovery.includes('来源与范围：<a') && !zhDiscovery.includes('来源与范围: '),
  'S40: site/devlog/discovery-first/index.html uses full-width Chinese colon 来源与范围：',
);

const zhDevlog = read('site/devlog/index.html');
const enDevlog = read('site/en/devlog/index.html');
const zhObs = read('site/observations/index.html');
const enObs = read('site/en/observations/index.html');
assert.ok(
  zhDevlog.includes('href="../observations/"') && zhDevlog.includes('href="../doc/cn/"'),
  'S40: site/devlog/index.html footer links to ../observations/ and ../doc/cn/',
);
assert.ok(
  enDevlog.includes('href="../observations/"') && enDevlog.includes('href="../../doc/en/"'),
  'S40: site/en/devlog/index.html footer links to ../observations/ and ../../doc/en/',
);
assert.ok(
  zhObs.includes('href="../devlog/"') && zhObs.includes('href="../doc/cn/"'),
  'S40: site/observations/index.html footer links to ../devlog/ and ../doc/cn/',
);
assert.ok(
  enObs.includes('href="../devlog/"') && enObs.includes('href="../../doc/en/"'),
  'S40: site/en/observations/index.html footer links to ../devlog/ and ../../doc/en/',
);

// S41: Chinese deck mobile nav aria-label and meta description localize slide -> 幻灯片 while preserving English Deck link
const zhDeck = read('site/deck/index.html');
assert.ok(
  zhDeck.includes('aria-label="移动端幻灯片导航"') &&
    zhDeck.includes('用固定幻灯片顺序讲清项目定位') &&
    !zhDeck.includes('移动端 slide 导航') &&
    zhDeck.includes('>English Deck</a>'),
  'S41: site/deck/index.html localizes 移动端幻灯片导航 and meta description while preserving >English Deck</a>',
);

// S42: deck.css <=520px minimum typography floor >=0.75rem (12px), nowrap nav pills, and <=1030 line budget
const deckCss = read('site/deck/deck.css');
const phoneBlock = deckCss.match(/@media\s*\(max-width:\s*520px\)\s*\{[\s\S]*?\n\}/)?.[0] || '';
assert.ok(phoneBlock.length > 0, 'S42: found @media (max-width: 520px) block in site/deck/deck.css');
assert.ok(
  /\.deck-actions a\s*\{[^}]*font-size:\s*0\.75rem;[^}]*white-space:\s*nowrap;/s.test(phoneBlock) &&
    !phoneBlock.includes('overflow-wrap: anywhere;'),
  'S42: <=520px .deck-actions a uses 0.75rem font-size and white-space: nowrap without mid-word wrapping',
);
assert.ok(
  /\.deck-status-chip\s*\{\s*font-size:\s*0\.75rem;\s*\}/s.test(phoneBlock) &&
    /\.proof-head\s*\{\s*font-size:\s*0\.75rem;\s*\}/s.test(phoneBlock) &&
    !/font-size:\s*0\.6[0-9]rem/.test(phoneBlock),
  'S42: <=520px deck typography eliminates sub-12px (0.62rem/0.66rem/0.68rem) rules',
);
assert.ok(
  deckCss.split('\n').length <= 1030,
  `S42: site/deck/deck.css stays within 1030-line budget (got ${deckCss.split('\n').length})`,
);

// S39: story-reader.js calls event.preventDefault() on unmodified left-click of [data-story-start], while leaving Ctrl/Meta modified clicks untouched
const storyReaderJs = read('site/assets/story-reader.js');
class FakeNode {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.listeners = {};
    this.focusCalls = 0;
    this.hidden = false;
    this.open = false;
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

(async () => {
  const btn1 = new FakeNode('button', { 'data-story-src': 'releases/v50/volume-01-chapter-01.md' }, '第一章');
  const status = new FakeNode('div', {});
  const heading = new FakeNode('h1', {}, '第一章');
  const content = new FakeNode('div', {});
  content.querySelector = (sel) => (sel === 'h1, h2, h3' ? heading : null);
  const panel = new FakeNode('article', { class: 'reader-panel', tabindex: '-1' });
  const startLink = new FakeNode('a', { 'data-story-start': '', href: '#story-first-chapter' }, '开始阅读第一章');
  const reader = new FakeNode('section', { 'data-story-reader': '', 'data-story-default': 'releases/v50/volume-01-chapter-01.md' });
  reader.querySelectorAll = (sel) => (sel === '[data-story-src]' ? [btn1] : []);
  reader.querySelector = (sel) =>
    ({
      '[data-story-status]': status,
      '[data-story-content]': content,
      '.reader-panel': panel,
    })[sel] || null;

  const doc = {
    querySelector: (sel) => (sel === '[data-story-reader]' ? reader : null),
    querySelectorAll: (sel) => (sel === '[data-story-start]' ? [startLink] : []),
    addEventListener() {},
  };
  const win = {
    location: { href: 'https://oasis7.tech/story/', search: '', hash: '', protocol: 'https:' },
    history: { replaceState() {}, pushState() {} },
    matchMedia: () => ({ matches: true }),
    addEventListener() {},
    fetch: async () => ({ ok: true, text: async () => '# 第一章\n\n正文内容。' }),
  };

  vm.runInNewContext(storyReaderJs, { document: doc, window: win, URL, URLSearchParams });
  await new Promise((r) => setImmediate(r));

  let prevented = false;
  heading.focusCalls = 0;
  startLink.dispatch('click', {
    button: 0,
    metaKey: false,
    ctrlKey: false,
    shiftKey: false,
    altKey: false,
    defaultPrevented: false,
    preventDefault() {
      prevented = true;
    },
  });
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
  assert.equal(prevented, true, 'S39: unmodified left-click on [data-story-start] calls event.preventDefault()');
  assert.equal(heading.focusCalls, 1, 'S39: loaded chapter heading receives clean focus after [data-story-start] click');

  let ctrlPrevented = false;
  startLink.dispatch('click', {
    button: 0,
    metaKey: false,
    ctrlKey: true,
    shiftKey: false,
    altKey: false,
    defaultPrevented: false,
    preventDefault() {
      ctrlPrevented = true;
    },
  });
  assert.equal(ctrlPrevented, false, 'S39: Ctrl+click on [data-story-start] preserves native browser new-tab behavior');

  console.log('ok: site Slice UX-27 (S37-S42) tests passed');
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
