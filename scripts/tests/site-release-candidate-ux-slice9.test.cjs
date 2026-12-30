const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

// S13: Pitch Deck skip-link, <main id="deck-main" class="reveal" tabindex="-1">, mobile group/live counter, 44px & vertical overflow guard
for (const [rel, skipText, groupLabel] of [
  ['site/deck/index.html', '跳到幻灯片正文', '移动端 slide 导航'],
  ['site/deck/en/index.html', 'Skip to slides', 'Mobile slide navigation'],
]) {
  const html = read(rel);
  assert.ok(
    html.includes(`<a class="skip-link" href="#deck-main">${skipText}</a>`),
    `S13: ${rel} includes localized .skip-link targeting #deck-main`,
  );
  assert.ok(
    html.includes('<main id="deck-main" class="reveal" tabindex="-1">') && html.includes('</main>'),
    `S13: ${rel} promotes .reveal container to <main id="deck-main" tabindex="-1">`,
  );
  assert.ok(
    html.includes(`<div class="deck-mobile-nav" role="group" aria-label="${groupLabel}">`),
    `S13: ${rel} adds role="group" on .deck-mobile-nav so screen readers expose aria-label`,
  );
  assert.ok(
    html.includes('<span data-deck-count aria-live="polite" aria-atomic="true">1 / 12</span>'),
    `S13: ${rel} announces mobile slide index updates politely`,
  );
  assert.ok(
    html.includes('document.getElementById("deck-main")?.focus()'),
    `S13: ${rel} moves focus to #deck-main on skip-link click without breaking Reveal hash routing`,
  );
}

const deckCss = read('site/deck/deck.css');
assert.ok(
  deckCss.includes('.skip-link {') &&
    deckCss.includes('background: #f0fff8;') &&
    deckCss.includes('color: #062117;') &&
    deckCss.includes('.skip-link:focus-visible'),
  'S13: deck.css styles high-contrast offscreen/focusable .skip-link',
);
assert.ok(
  deckCss.includes('min-width: 44px;\n    min-height: 44px;') &&
    deckCss.includes('.reveal .slides section {\n    overflow-y: auto;'),
  'S13: deck.css enforces >=44x44px mobile .deck-actions links and scrollable slide overflow at <=900px',
);

// S14: Story Reader toolbar progress badge
const storyHtml = read('site/story/index.html');
assert.ok(
  storyHtml.includes('<span data-story-progress>第 1 / 17 章</span>'),
  'S14: site/story/index.html renders initial chapter progress indicator',
);

// S15: Code copy button feedback styles & app.js line budget
const appJs = read('site/assets/app.js');
assert.ok(appJs.split('\n').length <= 800, 'S15: site/assets/app.js stays within <=800-line budget');
const stylesBase = read('site/assets/styles_base.css');
assert.ok(
  stylesBase.includes('.doc-code-copy[data-copied="true"]') &&
    stylesBase.includes('.doc-code-copy[data-copy-error="true"]') &&
    stylesBase.includes('.sr-only {') &&
    stylesBase.includes('clip-path: inset(50%);'),
  'S15: styles_base.css provides copied/copy-error styles and visually hidden .sr-only utility for live announcements',
);

// S16: All 8 bilingual devlog & observations pages include zh-CN, en, and x-default hreflang links
const hreflangPairs = [
  ['site/devlog/index.html', 'https://oasis7.tech/devlog/', 'https://oasis7.tech/en/devlog/'],
  ['site/en/devlog/index.html', 'https://oasis7.tech/devlog/', 'https://oasis7.tech/en/devlog/'],
  [
    'site/devlog/first-iron-batch/index.html',
    'https://oasis7.tech/devlog/first-iron-batch/',
    'https://oasis7.tech/en/devlog/first-iron-batch/',
  ],
  [
    'site/en/devlog/first-iron-batch/index.html',
    'https://oasis7.tech/devlog/first-iron-batch/',
    'https://oasis7.tech/en/devlog/first-iron-batch/',
  ],
  [
    'site/devlog/discovery-first/index.html',
    'https://oasis7.tech/devlog/discovery-first/',
    'https://oasis7.tech/en/devlog/discovery-first/',
  ],
  [
    'site/en/devlog/discovery-first/index.html',
    'https://oasis7.tech/devlog/discovery-first/',
    'https://oasis7.tech/en/devlog/discovery-first/',
  ],
  ['site/observations/index.html', 'https://oasis7.tech/observations/', 'https://oasis7.tech/en/observations/'],
  ['site/en/observations/index.html', 'https://oasis7.tech/observations/', 'https://oasis7.tech/en/observations/'],
];
for (const [rel, zhUrl, enUrl] of hreflangPairs) {
  const html = read(rel);
  assert.ok(
    html.includes(`<link rel="alternate" hreflang="zh-CN" href="${zhUrl}" />`),
    `S16: ${rel} includes zh-CN hreflang`,
  );
  assert.ok(
    html.includes(`<link rel="alternate" hreflang="en" href="${enUrl}" />`),
    `S16: ${rel} includes en hreflang`,
  );
  assert.ok(
    html.includes(`<link rel="alternate" hreflang="x-default" href="${zhUrl}" />`),
    `S16: ${rel} includes x-default hreflang`,
  );
}

// S17: Story page mobile secondary/ghost hero buttons meet >=44px touch target floor
const stylesResponsive = read('site/assets/styles_responsive.css');
assert.ok(
  stylesResponsive.includes(
    '.story-page .docs-hero .button.secondary,\n  .story-page .docs-hero .button.ghost {\n    width: 100%;\n    min-height: 44px;',
  ),
  'S17: styles_responsive.css enforces min-height: 44px on .story-page .docs-hero secondary/ghost buttons',
);

// Runtime VM tests for S14 & S18 (story-reader.js) and S15 (app.js)
class FakeEl {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.value = '';
    this.style = {};
    this._innerHTML = '';
    this.hidden = Boolean(attrs.hidden);
    this.open = Boolean(attrs.open);
    this.children = [];
    this.parentNode = null;
    this.listeners = {};
    this.scrollCalls = 0;
    this.focusCalls = 0;
    this.selectCalls = 0;
    this.headingNode = null;
    this.classes = new Set(String(attrs.class || '').split(/\s+/).filter(Boolean));
    this.classList = {
      add: (c) => this.classes.add(c),
      remove: (c) => this.classes.delete(c),
      toggle: (c, force) => {
        const on = force === undefined ? !this.classes.has(c) : Boolean(force);
        if (on) this.classes.add(c);
        else this.classes.delete(c);
        return on;
      },
      contains: (c) => this.classes.has(c),
    };
  }
  get innerHTML() {
    return this._innerHTML;
  }
  set innerHTML(val) {
    this._innerHTML = String(val);
    this.headingNode = this._innerHTML.includes('<h1') ? new FakeEl('h1') : null;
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
  appendChild(child) {
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  removeChild(child) {
    const idx = this.children.indexOf(child);
    if (idx >= 0) this.children.splice(idx, 1);
    child.parentNode = null;
    return child;
  }
  remove() {
    if (this.parentNode) this.parentNode.removeChild(this);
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
    if (target === this) return true;
    return this.children.some((c) => c === target || (typeof c.contains === 'function' && c.contains(target)));
  }
  addEventListener(type, fn) {
    (this.listeners[type] ||= []).push(fn);
  }
  click() {
    for (const fn of this.listeners.click || []) fn({ button: 0 });
  }
  scrollIntoView() {
    this.scrollCalls += 1;
  }
  select() {
    this.selectCalls += 1;
  }
  closest() {
    return null;
  }
  matches() {
    return false;
  }
  getBoundingClientRect() {
    return { top: 600 };
  }
  focus() {
    this.focusCalls += 1;
  }
  querySelector(sel) {
    if (sel === 'code') return this.children.find((c) => c.tagName === 'CODE') || null;
    if (sel === 'summary') return this.children.find((c) => c.tagName === 'SUMMARY') || null;
    if (sel === 'h1, h2, h3') return this.headingNode;
    return null;
  }
  querySelectorAll() {
    return [];
  }
}

(async () => {
  // 1. S14 & S18 runtime verification in story-reader.js
  const btn1 = new FakeEl('button', { 'data-story-src': 'releases/v50/ch-01.md' }, '第一章 · 绿洲');
  const btn2 = new FakeEl('button', { 'data-story-src': 'releases/v50/ch-02.md' }, '第二章 · 门口');
  const btn3 = new FakeEl('button', { 'data-story-src': 'releases/v50/ch-03.md' }, '第三章 · 轮班');
  const status = new FakeEl('div', { 'data-story-status': '' });
  const progress = new FakeEl('span', { 'data-story-progress': '' }, '第 1 / 17 章');
  const content = new FakeEl('div', { 'data-story-content': '' });
  const panel = new FakeEl('article', { class: 'reader-panel' });
  const navDetails = new FakeEl('details', { class: 'reader-nav-details', open: true });
  const navSummary = new FakeEl('summary', {}, '章节目录 · 四卷十五章、间章与尾声');
  navDetails.appendChild(navSummary);
  navDetails.appendChild(btn1);
  navDetails.appendChild(btn2);
  navDetails.appendChild(btn3);
  const original = new FakeEl('a', { 'data-story-original': '' });
  const retry = new FakeEl('button', { 'data-story-retry': '' });
  const pager = new FakeEl('nav', { 'data-story-pager': '', hidden: true });
  const prevBtn = new FakeEl('button', { 'data-story-prev': '', hidden: true });
  const nextBtn = new FakeEl('button', { 'data-story-next': '', hidden: true });
  const reader = new FakeEl('section', { 'data-story-reader': '', 'data-story-default': 'releases/v50/ch-02.md' });
  reader.querySelector = (sel) =>
    ({
      '[data-story-status]': status,
      '[data-story-progress]': progress,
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

  let shouldFailFetch = false;
  const docListeners = {};
  const storyWin = {
    location: { href: 'https://oasis7.tech/story/', search: '', hash: '', protocol: 'https:' },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: true }),
    fetch: async (src) => {
      if (shouldFailFetch) return { ok: false, status: 503, text: async () => '' };
      return { ok: true, status: 200, text: async () => `# Heading for ${src}\n\nParagraph.` };
    },
    addEventListener() {},
  };
  const storyDoc = {
    querySelector: (sel) => (sel === '[data-story-reader]' ? reader : null),
    querySelectorAll: () => [],
    addEventListener(type, fn) {
      (docListeners[type] ||= []).push(fn);
    },
  };
  const dispatchKey = (key, extra = {}) => {
    for (const fn of docListeners.keydown || []) {
      fn({ key, defaultPrevented: false, target: panel, ...extra });
    }
  };

  vm.runInNewContext(read('site/assets/story-reader.js'), {
    window: storyWin,
    document: storyDoc,
    URL,
    URLSearchParams,
  });
  await new Promise((r) => setTimeout(r, 15));

  assert.equal(
    navSummary.textContent,
    '章节目录 · 当前：第二章 · 门口 (2/3)',
    'S14: <summary> displays active chapter title and X/N index',
  );
  assert.equal(progress.textContent, '第 2 / 3 章', 'S14: [data-story-progress] updates to active chapter index');
  assert.equal(status.getAttribute('role'), null, 'S18: ready status does not carry role="alert"');

  // Escape closes open TOC drawer and restores focus to <summary>
  assert.equal(navDetails.open, true);
  dispatchKey('Escape', { target: btn2 });
  assert.equal(navDetails.open, false, 'S14: Escape closes open TOC <details>');
  assert.equal(navSummary.focusCalls, 1, 'S14: Escape returns keyboard focus to <summary>');

  // ArrowRight inside an input is ignored; ArrowRight on reader advances to chapter 3; ArrowLeft returns to chapter 2
  dispatchKey('ArrowRight', { target: new FakeEl('input') });
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(btn2.getAttribute('aria-pressed'), 'true', 'S14: ArrowRight inside <input> does not flip chapters');

  dispatchKey('ArrowRight');
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(btn3.getAttribute('aria-pressed'), 'true', 'S14: ArrowRight advances to next chapter');
  assert.equal(progress.textContent, '第 3 / 3 章', 'S14: progress updates after ArrowRight');

  // S18: simulate error on chapter 1, verify role="alert", then recover via retry and verify scroll + heading focus
  shouldFailFetch = true;
  btn1.click();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(reader.getAttribute('data-reader-state'), 'error', 'S18: failed fetch enters error state');
  assert.equal(status.getAttribute('role'), 'alert', 'S18: failed fetch upgrades [data-story-status] to role="alert"');

  const scrollBeforeRetry = panel.scrollCalls;
  shouldFailFetch = false;
  retry.click();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(reader.getAttribute('data-reader-state'), 'ready', 'S18: retry recovers chapter to ready state');
  assert.equal(status.getAttribute('role'), null, 'S18: recovery clears role="alert" from status');
  assert.equal(panel.scrollCalls, scrollBeforeRetry + 1, 'S18: retry scrolls reader panel into view');
  assert.ok(content.headingNode && content.headingNode.focusCalls === 1, 'S18: retry focuses rendered chapter heading');
  assert.equal(content.headingNode.getAttribute('tabindex'), '-1', 'S18: chapter heading receives tabindex="-1"');

  // 2. S15 runtime verification in app.js: clipboard failure -> execCommand('copy') fallback -> total failure error state
  const docRoot = new FakeEl('html');
  docRoot.lang = 'en';
  const bodyEl = new FakeEl('body');
  const codeSection = new FakeEl('section');
  const preBlock = new FakeEl('pre');
  const codeNode = new FakeEl('code', {}, 'oasis7 viewer --open');
  preBlock.appendChild(codeNode);
  codeSection.appendChild(preBlock);

  let execCopyResult = true;
  let lastCopiedViaFallback = '';
  const pendingTimers = [];
  const appWin = {
    location: { href: 'https://oasis7.tech/doc/en/viewer-manual.html', pathname: '/doc/en/viewer-manual.html', search: '', hash: '', origin: 'https://oasis7.tech' },
    navigator: {
      language: 'en-US',
      languages: ['en-US'],
      clipboard: {
        writeText: async () => {
          throw new Error('NotAllowedError');
        },
      },
    },
    localStorage: { getItem: () => 'en', setItem() {} },
    innerHeight: 900,
    matchMedia: () => ({ matches: true }),
    requestAnimationFrame: (fn) => fn(),
    setTimeout: (fn) => {
      pendingTimers.push(fn);
      return pendingTimers.length;
    },
    clearTimeout() {},
    addEventListener() {},
    oasis7Release: { releaseApi: () => '', assetUrl: (_c, u) => u, fromRelease: () => ({}) },
  };
  const appDoc = {
    documentElement: docRoot,
    body: bodyEl,
    createElement: (tag) => new FakeEl(tag),
    execCommand: (cmd) => {
      if (cmd === 'copy' && execCopyResult) {
        const helper = bodyEl.children[bodyEl.children.length - 1];
        lastCopiedViaFallback = helper ? helper.value : '';
        return true;
      }
      return false;
    },
    getElementById: () => null,
    querySelector: () => null,
    querySelectorAll: (sel) => (sel === '.docs-main pre' ? [preBlock] : []),
    addEventListener() {},
  };
  class NoopIO {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  vm.runInNewContext(appJs, {
    window: appWin,
    document: appDoc,
    IntersectionObserver: NoopIO,
    requestAnimationFrame: appWin.requestAnimationFrame,
    Node: FakeEl,
    URL,
  });

  const toolbar = codeSection.children[0];
  const copyBtn = toolbar.children[0];
  const liveSpan = toolbar.children[1];
  assert.equal(liveSpan.getAttribute('aria-live'), 'polite', 'S15: toolbar mounts polite live region for screen readers');

  // Case A: clipboard API rejects, execCommand("copy") fallback succeeds
  copyBtn.click();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(lastCopiedViaFallback, 'oasis7 viewer --open', 'S15: fallback textarea copies exact code text');
  assert.equal(bodyEl.children.length, 0, 'S15: temporary fallback textarea is cleaned up from document.body');
  assert.equal(copyBtn.getAttribute('data-copied'), 'true', 'S15: fallback copy sets data-copied="true"');
  assert.equal(copyBtn.textContent, 'Copied', 'S15: fallback copy sets localized Copied label');
  assert.equal(liveSpan.textContent, 'Code copied to clipboard', 'S15: live region announces copy confirmation');

  while (pendingTimers.length) pendingTimers.shift()();
  assert.equal(copyBtn.textContent, 'Copy code', 'S15: button label resets after timeout');
  assert.equal(copyBtn.getAttribute('data-copied'), null, 'S15: data-copied clears after timeout');

  // Case B: both clipboard API and execCommand("copy") fail -> surfaces explicit copy-error feedback
  execCopyResult = false;
  copyBtn.click();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(copyBtn.getAttribute('data-copy-error'), 'true', 'S15: total failure sets data-copy-error="true"');
  assert.equal(copyBtn.textContent, 'Copy failed, select manually', 'S15: total failure shows manual-select hint');
  assert.equal(liveSpan.textContent, 'Copy failed, select manually', 'S15: live region announces copy failure');

  while (pendingTimers.length) pendingTimers.shift()();
  assert.equal(copyBtn.getAttribute('data-copy-error'), null, 'S15: data-copy-error clears after timeout');

  console.log('ok: site Slice UX-9 (S13-S18) tests passed');
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
