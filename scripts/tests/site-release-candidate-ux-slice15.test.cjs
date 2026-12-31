const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

// S19: Story reader removes whole-article aria-live and places polite atomic live region on [data-story-status]
const storyHtml = read('site/story/index.html');
assert.ok(
  storyHtml.includes('<article id="story-first-chapter" class="reader-panel" tabindex="-1" aria-busy="false">'),
  'S19: #story-first-chapter removes whole-chapter aria-live="polite" while retaining aria-busy',
);
assert.ok(
  storyHtml.includes('<div class="reader-status" data-story-status aria-live="polite" aria-atomic="true">'),
  'S19: [data-story-status] carries aria-live="polite" and aria-atomic="true"',
);

// S20: Sticky topbar scroll-margin-top across section[id]/details[id]/.download-surface-main[id] and mobile #download/#package-download
const stylesBase = read('site/assets/styles_base.css');
assert.ok(
  stylesBase.includes('main section[id],\nmain details[id],\n.download-surface-main[id] {\n  scroll-margin-top: 5.5rem;\n}'),
  'S20: styles_base.css defines 5.5rem desktop scroll-margin-top for anchored sections/details',
);
assert.ok(
  stylesBase.includes('@media (max-width: 639px) {\n  main section[id],\n  main details[id],\n  .download-surface-main[id] {\n    scroll-margin-top: 4.5rem;\n  }\n}'),
  'S20: styles_base.css defines 4.5rem mobile scroll-margin-top for anchored sections/details',
);
const stylesCss = read('site/assets/styles.css');
assert.ok(
  stylesCss.includes('.observatory #download, .observatory #package-download { scroll-margin-top: 4.5rem; }'),
  'S20: styles.css raises mobile .observatory #download/#package-download scroll-margin-top to 4.5rem',
);

// S21: >=44px touch targets on mobile .nav a and .lang-popover a
const stylesLayout = read('site/assets/styles_layout.css');
assert.ok(
  stylesLayout.includes('html[data-js="true"] .nav a {\n    display: flex;\n    align-items: center;\n    min-height: 44px;'),
  'S21: styles_layout.css enforces min-height: 44px on mobile html[data-js="true"] .nav a',
);
assert.ok(
  stylesBase.includes('.lang-popover a {\n  display: flex;\n  align-items: center;\n  min-height: 44px;'),
  'S21: styles_base.css enforces min-height: 44px on .lang-popover a',
);

// S23 static check: both Deck pages preserve location.hash when clicking [data-lang-choice]
for (const deckRel of ['site/deck/index.html', 'site/deck/en/index.html']) {
  const deckHtml = read(deckRel);
  assert.ok(
    deckHtml.includes('const currentHash = String(window.location.hash || "");') &&
      deckHtml.includes('node.setAttribute("href", currentHash && currentHash !== "#" ? `${baseHref}${currentHash}` : baseHref);'),
    `S23: ${deckRel} preserves Reveal slide #hash on [data-lang-choice] click`,
  );
}

// Budget check on site/assets/app.js (<= 800 lines)
const appJs = read('site/assets/app.js');
assert.ok(appJs.split('\n').length <= 800, `site/assets/app.js stays <= 800 lines (got ${appJs.split('\n').length})`);

class FakeEl {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.id = attrs.id || '';
    this.hidden = Boolean(attrs.hidden);
    this.open = Boolean(attrs.open);
    this.children = [];
    this.parentNode = null;
    this.listeners = {};
    this.focusCalls = 0;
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
  contains(target) {
    if (!target) return false;
    if (target === this) return true;
    return this.children.some((c) => c === target || (typeof c.contains === 'function' && c.contains(target)));
  }
  addEventListener(type, fn) {
    (this.listeners[type] ||= []).push(fn);
  }
  click() {
    for (const fn of this.listeners.click || []) fn({ button: 0, target: this });
  }
  focus() {
    this.focusCalls += 1;
  }
  scrollIntoView() {}
  closest(sel) {
    const tokens = String(sel || '').split(',').map((s) => s.trim().toUpperCase());
    let cur = this;
    while (cur) {
      if (tokens.includes(cur.tagName)) return cur;
      cur = cur.parentNode;
    }
    return null;
  }
  querySelector(sel) {
    if (sel === 'summary') return this.children.find((c) => c.tagName === 'SUMMARY') || null;
    return null;
  }
  querySelectorAll() {
    return [];
  }
}

(async () => {
  // 1. S22 & S23 runtime verification in site/assets/app.js
  const docRoot = new FakeEl('html');
  docRoot.lang = 'zh-CN';
  const menu = new FakeEl('nav', { 'data-menu': '', 'data-open': 'false' });
  const menuToggle = new FakeEl('button', { 'data-menu-toggle': '', 'aria-expanded': 'false' });
  const langToggle = new FakeEl('button', { 'data-lang-toggle': '', 'aria-expanded': 'false' });
  const langPopover = new FakeEl('div', { 'data-lang-popover': '', 'data-open': 'false' });
  const langChoiceLink = new FakeEl('a', { href: '../en/viewer-manual.html', 'data-lang-choice': 'en', 'data-lang-item': '' }, 'English');
  const fixedHashLangLink = new FakeEl('a', { href: '../en/index.html#overview', 'data-lang-choice': 'en' }, 'EN Overview');
  langPopover.appendChild(langChoiceLink);

  const appDocListeners = {};
  const appWin = {
    location: {
      href: 'https://oasis7.tech/doc/cn/viewer-manual.html#troubleshooting',
      pathname: '/doc/cn/viewer-manual.html',
      search: '',
      hash: '#troubleshooting',
      origin: 'https://oasis7.tech',
    },
    navigator: { language: 'zh-CN', languages: ['zh-CN'] },
    localStorage: { getItem: () => 'zh', setItem() {} },
    innerHeight: 900,
    matchMedia: () => ({ matches: true }),
    requestAnimationFrame: (fn) => fn(),
    setTimeout: () => 1,
    clearTimeout() {},
    addEventListener() {},
    oasis7Release: { releaseApi: () => '', assetUrl: (_c, u) => u, fromRelease: () => ({}) },
  };
  const appDoc = {
    documentElement: docRoot,
    body: new FakeEl('body'),
    createElement: (tag) => new FakeEl(tag),
    getElementById: () => null,
    querySelector: (sel) =>
      ({
        '[data-menu]': menu,
        '[data-menu-toggle]': menuToggle,
        '[data-lang-toggle]': langToggle,
        '[data-lang-popover]': langPopover,
      })[sel] || null,
    querySelectorAll: (sel) => {
      if (sel === '[data-lang-choice]') return [langChoiceLink, fixedHashLangLink];
      if (sel === '[data-lang-item]') return [langChoiceLink];
      return [];
    },
    addEventListener(type, fn) {
      (appDocListeners[type] ||= []).push(fn);
    },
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

  // S22: opening menu then opening langPopover closes menu; Escape closes only langPopover and focuses langToggle
  menuToggle.click();
  assert.equal(menu.getAttribute('data-open'), 'true', 'S22: menu opens on toggle click');
  langToggle.click();
  assert.equal(langPopover.getAttribute('data-open'), 'true', 'S22: langPopover opens on langToggle click');
  assert.equal(menu.getAttribute('data-open'), 'false', 'S22: opening langPopover closes mobile menu');

  for (const fn of appDocListeners.keydown || []) {
    fn({ key: 'Escape', defaultPrevented: false, preventDefault() {} });
  }
  assert.equal(langPopover.getAttribute('data-open'), 'false', 'S22: Escape closes open langPopover');
  assert.equal(langToggle.focusCalls, 1, 'S22: Escape restores focus to langToggle');
  assert.equal(menuToggle.focusCalls, 0, 'S22: Escape does not steal focus to menuToggle');

  // Re-open langPopover, then open menu -> closes langPopover; Escape closes menu and focuses menuToggle
  langToggle.click();
  assert.equal(langPopover.getAttribute('data-open'), 'true');
  menuToggle.click();
  assert.equal(menu.getAttribute('data-open'), 'true');
  assert.equal(langPopover.getAttribute('data-open'), 'false', 'S22: opening mobile menu closes langPopover');
  for (const fn of appDocListeners.keydown || []) {
    fn({ key: 'Escape', defaultPrevented: false, preventDefault() {} });
  }
  assert.equal(menu.getAttribute('data-open'), 'false', 'S22: Escape closes open mobile menu');
  assert.equal(menuToggle.focusCalls, 1, 'S22: Escape restores focus to menuToggle');

  // S23: clicking [data-lang-choice] preserves current window.location.hash and updates dynamically if hash changes
  langChoiceLink.click();
  assert.equal(
    langChoiceLink.getAttribute('href'),
    '../en/viewer-manual.html#troubleshooting',
    'S23: [data-lang-choice] appends active #hash to target locale URL',
  );
  appWin.location.hash = '#web-loop';
  langChoiceLink.click();
  assert.equal(
    langChoiceLink.getAttribute('href'),
    '../en/viewer-manual.html#web-loop',
    'S23: subsequent [data-lang-choice] click reflects updated #hash without duplicating hashes',
  );
  fixedHashLangLink.click();
  assert.equal(
    fixedHashLangLink.getAttribute('href'),
    '../en/index.html#overview',
    'S23: explicit target #hash on link is preserved unchanged',
  );

  // 2. S19, S22 & S24 runtime verification in site/assets/story-reader.js
  const ch1 = new FakeEl('button', { 'data-story-src': 'releases/v50/ch-01.md' }, '第一章');
  const ch2 = new FakeEl('button', { 'data-story-src': 'releases/v50/ch-02.md' }, '第二章');
  const status = new FakeEl('div', { 'data-story-status': '' });
  const content = new FakeEl('div', { 'data-story-content': '' });
  const panel = new FakeEl('article', { class: 'reader-panel', 'aria-live': 'polite' });
  const navDetails = new FakeEl('details', { class: 'reader-nav-details', open: true });
  const navSummary = new FakeEl('summary', {}, '章节目录');
  navDetails.appendChild(navSummary);
  navDetails.appendChild(ch1);
  navDetails.appendChild(ch2);
  const reader = new FakeEl('section', { 'data-story-reader': '', 'data-story-default': 'releases/v50/ch-01.md' });
  reader.querySelector = (sel) =>
    ({
      '[data-story-status]': status,
      '[data-story-content]': content,
      '.reader-panel': panel,
      '.reader-nav-details': navDetails,
    })[sel] || null;
  reader.querySelectorAll = (sel) => (sel === '[data-story-src]' ? [ch1, ch2] : []);

  const historyCalls = [];
  const storyDocListeners = {};
  const storyWinListeners = {};
  const storyWin = {
    location: { href: 'https://oasis7.tech/story/', search: '', hash: '', protocol: 'https:' },
    history: {
      pushState(state, _title, url) {
        historyCalls.push(['pushState', url, state]);
        const parsed = new URL(url, 'https://oasis7.tech');
        storyWin.location.href = parsed.href;
        storyWin.location.search = parsed.search;
      },
      replaceState(state, _title, url) {
        historyCalls.push(['replaceState', url, state]);
        const parsed = new URL(url, 'https://oasis7.tech');
        storyWin.location.href = parsed.href;
        storyWin.location.search = parsed.search;
      },
    },
    matchMedia: () => ({ matches: true }),
    fetch: async (src) => ({ ok: true, status: 200, text: async () => `# ${src}\n\nBody.` }),
    addEventListener(type, fn) {
      (storyWinListeners[type] ||= []).push(fn);
    },
  };
  const storyDoc = {
    querySelector: (sel) => (sel === '[data-story-reader]' ? reader : null),
    querySelectorAll: () => [],
    addEventListener(type, fn) {
      (storyDocListeners[type] ||= []).push(fn);
    },
  };

  vm.runInNewContext(read('site/assets/story-reader.js'), {
    window: storyWin,
    document: storyDoc,
    URL,
    URLSearchParams,
  });
  await new Promise((r) => setTimeout(r, 15));

  // S19: panel stripped of aria-live; status carries aria-live="polite" and aria-atomic="true"
  assert.equal(panel.getAttribute('aria-live'), null, 'S19: story-reader strips aria-live from .reader-panel');
  assert.equal(status.getAttribute('aria-live'), 'polite', 'S19: status carries aria-live="polite"');
  assert.equal(status.getAttribute('aria-atomic'), 'true', 'S19: status carries aria-atomic="true"');
  assert.equal(historyCalls.length, 0, 'S24: initial default load does not push extra history entry');

  // S22: clicking outside .reader-nav-details closes open TOC
  assert.equal(navDetails.open, true);
  for (const fn of storyDocListeners.click || []) {
    fn({ target: panel, defaultPrevented: false });
  }
  assert.equal(navDetails.open, false, 'S22: outside click closes open .reader-nav-details');

  // S24: ArrowRight on pre, code, a, button, summary (or child inside pre) does NOT flip chapter
  const preEl = new FakeEl('pre');
  const spanInPre = new FakeEl('span');
  preEl.appendChild(spanInPre);
  for (const blockedTarget of [
    preEl,
    spanInPre,
    new FakeEl('code'),
    new FakeEl('a'),
    new FakeEl('button'),
    new FakeEl('summary'),
  ]) {
    for (const fn of storyDocListeners.keydown || []) {
      fn({ key: 'ArrowRight', target: blockedTarget, defaultPrevented: false });
    }
  }
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(ch1.getAttribute('aria-pressed'), 'true', 'S24: ArrowRight inside pre/code/a/button/summary is ignored');

  // S24: user-initiated ArrowRight on panel advances to chapter 2 and calls history.pushState
  for (const fn of storyDocListeners.keydown || []) {
    fn({ key: 'ArrowRight', target: panel, defaultPrevented: false });
  }
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(ch2.getAttribute('aria-pressed'), 'true', 'S24: ArrowRight on reader panel advances to chapter 2');
  assert.equal(historyCalls.length, 1, 'S24: user chapter transition records 1 history entry');
  assert.equal(historyCalls[0][0], 'pushState', 'S24: user chapter transition uses history.pushState');
  assert.ok(historyCalls[0][1].includes('chapter=ch-02'), 'S24: pushState records ?chapter=ch-02');

  // S24: browser Back (popstate to ?chapter=ch-01) restores chapter 1 without pushing duplicate history
  storyWin.location.href = 'https://oasis7.tech/story/?chapter=ch-01';
  storyWin.location.search = '?chapter=ch-01';
  for (const fn of storyWinListeners.popstate || []) fn({});
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(ch1.getAttribute('aria-pressed'), 'true', 'S24: popstate restores previous chapter');
  assert.equal(historyCalls.length, 1, 'S24: popstate does not push a duplicate history entry');

  console.log('ok: site Slice UX-15 (S19-S24) tests passed');
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
