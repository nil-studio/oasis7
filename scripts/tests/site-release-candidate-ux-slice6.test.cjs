const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

// S7: Story Reader script extraction, ?chapter= deep-link, TOC auto-close, scroll-to-top & bottom prev/next navigation
const storyHtml = read('site/story/index.html');
assert.ok(
  storyHtml.includes('../assets/story-reader.js?v=20261230-ux-convergence'),
  'S7: story/index.html loads extracted story-reader.js with unified version stamp',
);
assert.ok(storyHtml.includes('data-story-pager'), 'S7: story/index.html provides bottom chapter pager landmark');
assert.ok(storyHtml.includes('data-story-prev') && storyHtml.includes('data-story-next'), 'S7: story/index.html provides prev/next chapter controls');

const appJs = read('site/assets/app.js');
assert.ok(appJs.split('\n').length <= 800, 'S7: app.js dropped well below 950-line soft ratchet after Story Reader extraction');

// S8: All 6 docs pages have .skip-link, <main id="top" class="docs-main" tabindex="-1">, and styles_base.css provides global :focus-visible
const docPages = [
  ['site/doc/cn/index.html', '跳到正文', '主导航'],
  ['site/doc/en/index.html', 'Skip to content', 'Primary navigation'],
  ['site/doc/cn/project-overview.html', '跳到正文', '主导航'],
  ['site/doc/en/project-overview.html', 'Skip to content', 'Primary navigation'],
  ['site/doc/cn/viewer-manual.html', '跳到正文', '主导航'],
  ['site/doc/en/viewer-manual.html', 'Skip to content', 'Primary navigation'],
];
for (const [rel, skipText, navLabel] of docPages) {
  const html = read(rel);
  assert.ok(html.includes(`<a class="skip-link" href="#top">${skipText}</a>`), `S8: ${rel} includes localized skip-link`);
  assert.ok(html.includes('<main id="top" class="docs-main" tabindex="-1">'), `S8: ${rel} sets tabindex="-1" on main#top`);
  assert.ok(html.includes('hreflang="x-default"'), `S12: ${rel} includes hreflang="x-default"`);
  assert.ok(html.includes(`<nav class="nav" aria-label="${navLabel}"`), `S12: ${rel} labels primary <nav>`);
}
const stylesBase = read('site/assets/styles_base.css');
assert.ok(
  stylesBase.includes('a:focus-visible') && stylesBase.includes('button:focus-visible') && stylesBase.includes('[tabindex="0"]:focus-visible'),
  'S8 & S11: styles_base.css defines cross-page :focus-visible ring including focusable code blocks',
);
assert.ok(
  stylesBase.includes('.reader-pager-button') && stylesBase.includes('.doc-code-copy') && stylesBase.includes('min-height: 44px'),
  'S7 & S11: reader pager and doc code copy buttons enforce >=44px touch targets',
);

// S9: #contribute hash auto-open & aria-current="location" in bindActiveNav
assert.ok(
  appJs.includes('["#contribute", "#contribute > details"]'),
  'S9: app.js registers #contribute disclosure for URL hash auto-open',
);
assert.ok(
  appJs.includes('node.setAttribute("aria-current", "location")') && appJs.includes('node.removeAttribute("aria-current")'),
  'S9: bindActiveNav synchronizes aria-current="location" with active class',
);

// S10: Deck navigation landmark, removal of false is-active on Homepage link, hreflang="x-default", and >=44px touch targets
for (const [rel, navLabel, homeHref] of [
  ['site/deck/index.html', '路演页面导航', '../index.html'],
  ['site/deck/en/index.html', 'Deck navigation', '../../en/index.html'],
]) {
  const html = read(rel);
  assert.ok(html.includes(`<nav class="deck-actions" aria-label="${navLabel}">`), `S10: ${rel} uses <nav> landmark with aria-label`);
  assert.ok(!html.includes(`class="is-active" href="${homeHref}"`), `S10: ${rel} removes false is-active from Homepage link`);
  assert.ok(html.includes('hreflang="x-default" href="https://oasis7.tech/deck/"'), `S12: ${rel} includes hreflang="x-default"`);
}
const deckCss = read('site/deck/deck.css');
assert.ok(
  deckCss.includes('.deck-actions a {\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  min-height: 44px;'),
  'S10: deck.css enforces >=44px touch height on .deck-actions a',
);
assert.ok(
  deckCss.includes('.deck-mobile-nav button {\n    min-width: 44px;\n    min-height: 44px;\n    width: 2.75rem;\n    height: 2.75rem;'),
  'S10: deck.css enforces >=44px touch target on .deck-mobile-nav button',
);

// S12: Same-origin project-overview.html links in docs hub open in same tab, and all public <nav class="nav"> carry aria-label
for (const rel of ['site/doc/cn/index.html', 'site/doc/en/index.html']) {
  const html = read(rel);
  assert.ok(
    html.includes('<a class="button secondary" href="project-overview.html">'),
    `S12: ${rel} opens same-origin project-overview.html without target="_blank"`,
  );
}
for (const [rel, navLabel] of [
  ['site/index.html', '主导航'],
  ['site/en/index.html', 'Primary navigation'],
  ['site/story/index.html', '主导航'],
  ['site/devlog/index.html', '主导航'],
  ['site/devlog/discovery-first/index.html', '主导航'],
  ['site/devlog/first-iron-batch/index.html', '主导航'],
  ['site/observations/index.html', '主导航'],
  ['site/en/devlog/index.html', 'Primary navigation'],
  ['site/en/devlog/discovery-first/index.html', 'Primary navigation'],
  ['site/en/devlog/first-iron-batch/index.html', 'Primary navigation'],
  ['site/en/observations/index.html', 'Primary navigation'],
]) {
  assert.ok(read(rel).includes(`aria-label="${navLabel}"`), `S12: ${rel} <nav> includes aria-label="${navLabel}"`);
}

// Runtime VM verification for S7 (story-reader.js) and S9/S11 (app.js)
class FakeEl {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.innerHTML = '';
    this.hidden = Boolean(attrs.hidden);
    this.open = Boolean(attrs.open);
    this.children = [];
    this.parentNode = null;
    this.listeners = {};
    this.scrollCalls = 0;
    this.focusCalls = 0;
    this.classes = new Set(String(attrs.class || '').split(/\s+/).filter(Boolean));
    this.classList = {
      add: (c) => this.classes.add(c),
      remove: (c) => this.classes.delete(c),
      toggle: (c, force) => {
        const on = force === undefined ? !this.classes.has(c) : Boolean(force);
        if (on) this.classes.add(c); else this.classes.delete(c);
        return on;
      },
      contains: (c) => this.classes.has(c),
    };
  }
  getAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; }
  setAttribute(k, v) { this.attrs[k] = String(v); }
  hasAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k); }
  removeAttribute(k) { delete this.attrs[k]; }
  appendChild(child) { child.parentNode = this; this.children.push(child); return child; }
  insertBefore(node, ref) {
    node.parentNode = this;
    const idx = this.children.indexOf(ref);
    if (idx >= 0) this.children.splice(idx, 0, node);
    else this.children.push(node);
    return node;
  }
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
  click() { for (const fn of this.listeners.click || []) fn({ button: 0 }); }
  scrollIntoView() { this.scrollCalls += 1; }
  closest() { return null; }
  matches() { return false; }
  getBoundingClientRect() { return { top: 600 }; }
  focus() { this.focusCalls += 1; }
  querySelector(sel) {
    if (sel === 'code') return this.children.find((c) => c.tagName === 'CODE') || null;
    return null;
  }
  querySelectorAll() { return []; }
}

(async () => {
  // 1. Verify S7 story-reader.js deep-link (?chapter=volume-01-chapter-02), TOC close, scroll, and prev/next buttons
  const btn1 = new FakeEl('button', { 'data-story-src': 'releases/v50/volume-01-chapter-01.md' }, '第一章 · 第一次把手伸进绿洲');
  const btn2 = new FakeEl('button', { 'data-story-src': 'releases/v50/volume-01-chapter-02.md' }, '第二章 · 门口等一会儿');
  const btn3 = new FakeEl('button', { 'data-story-src': 'releases/v50/volume-01-chapter-03.md' }, '第三章 · 少了一个人的轮班');
  const status = new FakeEl('div', { 'data-story-status': '' });
  const content = new FakeEl('div', { 'data-story-content': '' });
  const panel = new FakeEl('article', { class: 'reader-panel' });
  const navDetails = new FakeEl('details', { class: 'reader-nav-details', open: true });
  const original = new FakeEl('a', { 'data-story-original': '' });
  const retry = new FakeEl('button', { 'data-story-retry': '' });
  const pager = new FakeEl('nav', { 'data-story-pager': '', hidden: true });
  const prevBtn = new FakeEl('button', { 'data-story-prev': '', hidden: true });
  const nextBtn = new FakeEl('button', { 'data-story-next': '', hidden: true });
  const reader = new FakeEl('section', { 'data-story-reader': '', 'data-story-default': 'releases/v50/volume-01-chapter-01.md' });
  reader.querySelector = (sel) => ({
    '[data-story-status]': status,
    '[data-story-content]': content,
    '.reader-panel': panel,
    '.reader-nav-details': navDetails,
    '[data-story-original]': original,
    '[data-story-retry]': retry,
    '[data-story-pager]': pager,
    '[data-story-prev]': prevBtn,
    '[data-story-next]': nextBtn,
  })[sel] || null;
  reader.querySelectorAll = (sel) => (sel === '[data-story-src]' ? [btn1, btn2, btn3] : []);

  let replacedUrl = '';
  const storyWin = {
    location: {
      href: 'https://oasis7.tech/story/?chapter=volume-01-chapter-02#reader',
      search: '?chapter=volume-01-chapter-02',
      hash: '#reader',
      protocol: 'https:',
    },
    history: {
      replaceState(_s, _t, url) {
        replacedUrl = url;
        const parsed = new URL(url, 'https://oasis7.tech');
        storyWin.location.href = parsed.href;
        storyWin.location.search = parsed.search;
      },
    },
    matchMedia: () => ({ matches: true }),
    fetch: async (src) => ({ ok: true, status: 200, text: async () => `# Heading for ${src}\n\nBody text.` }),
    addEventListener() {},
  };
  const storyDoc = {
    querySelector: (sel) => (sel === '[data-story-reader]' ? reader : null),
    querySelectorAll: () => [],
  };
  vm.runInNewContext(read('site/assets/story-reader.js'), { window: storyWin, document: storyDoc, URL, URLSearchParams });
  await new Promise((r) => setTimeout(r, 15));

  assert.equal(btn2.getAttribute('aria-pressed'), 'true', 'S7: ?chapter= deep-link activates matching chapter on initial load');
  assert.equal(pager.hidden, false, 'S7: pager becomes visible when chapter is ready');
  assert.equal(prevBtn.hidden, false, 'S7: chapter 2 shows previous chapter button');
  assert.equal(nextBtn.hidden, false, 'S7: chapter 2 shows next chapter button');
  assert.ok(prevBtn.textContent.includes('第一章'), 'S7: previous button shows chapter 1 title');
  assert.ok(nextBtn.textContent.includes('第三章'), 'S7: next button shows chapter 3 title');

  // Clicking nextBtn advances to chapter 3, updates URL query, closes open TOC drawer, and scrolls panel to top
  nextBtn.click();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(btn3.getAttribute('aria-pressed'), 'true', 'S7: clicking next advances to chapter 3');
  assert.ok(replacedUrl.includes('chapter=volume-01-chapter-03'), 'S7: URL query updates to chapter 3 slug');
  assert.equal(navDetails.open, false, 'S7: open TOC drawer auto-closes on user chapter change');
  assert.equal(panel.scrollCalls, 1, 'S7: reader panel scrolls to top on user chapter change');
  assert.equal(panel.focusCalls, 1, 'S7: reader panel receives programmatic focus when TOC/pager buttons hide');
  assert.equal(nextBtn.hidden, true, 'S7: final chapter hides next button');

  // 2. Verify S9 & S11 in app.js: #contribute hash auto-open, aria-current="location", and progressive doc code copy + tabindex="0"
  const docRoot = new FakeEl('html');
  docRoot.lang = 'zh-CN';
  const sec1 = new FakeEl('section', { id: 'quickstart' });
  const sec2 = new FakeEl('section', { id: 'troubleshooting' });
  const link1 = new FakeEl('a', { href: '#quickstart' });
  const link2 = new FakeEl('a', { href: '#troubleshooting' });
  const nav = new FakeEl('nav', { 'data-section-nav': '' });
  nav.querySelectorAll = () => [link1, link2];
  const contributeSection = new FakeEl('section', { id: 'contribute' });
  const contributeDetails = new FakeEl('details', { open: false });
  const codeSection = new FakeEl('section');
  const preBlock = new FakeEl('pre');
  const codeNode = new FakeEl('code', {}, 'cargo test -p oasis7_viewer');
  preBlock.appendChild(codeNode);
  codeSection.appendChild(preBlock);

  let copiedText = '';
  let ioCallback = null;
  class FakeIO {
    constructor(cb) { ioCallback = cb; }
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  const appWin = {
    location: { href: 'https://oasis7.tech/#contribute', pathname: '/', search: '', hash: '#contribute', origin: 'https://oasis7.tech' },
    navigator: { language: 'zh-CN', languages: ['zh-CN'], clipboard: { writeText: async (t) => { copiedText = t; } } },
    localStorage: { getItem: () => 'zh', setItem() {} },
    innerHeight: 900,
    matchMedia: () => ({ matches: true }),
    requestAnimationFrame: (fn) => fn(),
    setTimeout: () => 0,
    clearTimeout() {},
    addEventListener() {},
    oasis7Release: { releaseApi: () => '', assetUrl: (_c, u) => u, fromRelease: () => ({}) },
  };
  const appDoc = {
    documentElement: docRoot,
    createElement: (tag) => new FakeEl(tag),
    getElementById: (id) => (id === 'quickstart' ? sec1 : id === 'troubleshooting' ? sec2 : null),
    querySelector: (sel) => ({
      '[data-section-nav]': nav,
      '#contribute > details': contributeDetails,
      '#contribute': contributeSection,
    })[sel] || null,
    querySelectorAll: (sel) => (sel === '.docs-main pre' ? [preBlock] : []),
    addEventListener() {},
  };
  vm.runInNewContext(appJs, {
    window: appWin,
    document: appDoc,
    IntersectionObserver: FakeIO,
    requestAnimationFrame: appWin.requestAnimationFrame,
    Node: FakeEl,
    URL,
  });

  assert.equal(contributeDetails.open, true, 'S9: #contribute hash auto-opens #contribute > details on page load');
  assert.equal(link1.getAttribute('aria-current'), 'location', 'S9: initial active nav link receives aria-current="location"');
  assert.equal(link2.getAttribute('aria-current'), null, 'S9: inactive nav link has no aria-current');
  ioCallback([{ isIntersecting: true, intersectionRatio: 0.5, target: sec2 }]);
  assert.equal(link2.getAttribute('aria-current'), 'location', 'S9: scrolled section updates aria-current="location"');
  assert.equal(link1.getAttribute('aria-current'), null, 'S9: previous active link clears aria-current');

  assert.equal(preBlock.getAttribute('tabindex'), '0', 'S11: .docs-main pre receives tabindex="0" progressively');
  const injectedToolbar = codeSection.children[0];
  assert.equal(injectedToolbar.className, 'doc-code-toolbar', 'S11: toolbar inserted before <pre> without altering <pre><code>');
  const copyButton = injectedToolbar.children[0];
  assert.equal(copyButton.textContent, '复制代码', 'S11: Chinese doc page renders localized copy label');
  copyButton.click();
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(copiedText, 'cargo test -p oasis7_viewer', 'S11: clicking copy writes exact <code> text to clipboard');
  assert.equal(copyButton.textContent, '已复制', 'S11: copy button displays copied confirmation');

  console.log('ok: site Slice UX-6 (S7-S12) tests passed');
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
