const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

const storyReaderJs = read('site/assets/story-reader.js');
const stylesCss = read('site/assets/styles.css');
const stylesLayoutCss = read('site/assets/styles_layout.css');
const deckCss = read('site/deck/deck.css');

// Line-budget invariants
const newlineCount = (s) => (s.match(/\n/g) || []).length;
assert.ok(
  newlineCount(storyReaderJs) <= 950,
  `S49/S50: site/assets/story-reader.js stays <= 950 lines (got ${newlineCount(storyReaderJs)})`,
);
assert.ok(
  newlineCount(stylesLayoutCss) <= 950,
  `S53: site/assets/styles_layout.css stays <= 950 lines (got ${newlineCount(stylesLayoutCss)})`,
);
assert.ok(
  newlineCount(deckCss) <= 1027,
  `S51: site/deck/deck.css stays within 1027-line soft ratchet (got ${newlineCount(deckCss)})`,
);

// S51: .deck-link-card:focus-visible and #deck-main:focus-visible share visible 2px accent outline
assert.ok(
  /\.deck-link-card:focus-visible[\s\S]*?#deck-main:focus-visible[\s\S]*?outline:\s*2px\s+solid\s+var\(--deck-accent\)/m.test(deckCss),
  'S51: site/deck/deck.css defines visible focus outline for .deck-link-card:focus-visible and #deck-main:focus-visible',
);

// S52: Both roadshow deck pages use <header class="deck-chrome">...</header> landmark
for (const rel of ['site/deck/index.html', 'site/deck/en/index.html']) {
  const html = read(rel);
  assert.ok(
    html.includes('<header class="deck-chrome">') && !html.includes('<div class="deck-chrome">'),
    `S52: ${rel} upgrades .deck-chrome wrapper to semantic <header> landmark`,
  );
}

// S53: .doc-links a enforces >= 44px touch target in styles_layout.css imported by styles.css
assert.ok(
  stylesCss.includes('@import url("./styles_layout.css");'),
  'S53: site/assets/styles.css imports ./styles_layout.css',
);
assert.ok(
  /\.doc-links\s+a\s*\{[^}]*display:\s*inline-flex;[^}]*align-items:\s*center;[^}]*min-height:\s*44px;/s.test(stylesLayoutCss),
  'S53: site/assets/styles_layout.css enforces display: inline-flex; align-items: center; min-height: 44px on .doc-links a',
);

// S54: All 15 dark-theme subpages declare <meta name="theme-color" content="#060b11" /> inside <head>
const darkThemeSubpages = [
  'site/story/index.html',
  'site/doc/cn/index.html',
  'site/doc/cn/project-overview.html',
  'site/doc/cn/viewer-manual.html',
  'site/doc/en/index.html',
  'site/doc/en/project-overview.html',
  'site/doc/en/viewer-manual.html',
  'site/devlog/index.html',
  'site/devlog/discovery-first/index.html',
  'site/devlog/first-iron-batch/index.html',
  'site/en/devlog/index.html',
  'site/en/devlog/discovery-first/index.html',
  'site/en/devlog/first-iron-batch/index.html',
  'site/observations/index.html',
  'site/en/observations/index.html',
];
for (const rel of darkThemeSubpages) {
  const html = read(rel);
  const head = html.match(/<head>[\s\S]*?<\/head>/i)?.[0] || '';
  assert.ok(
    head.includes('<meta name="theme-color" content="#060b11" />'),
    `S54: ${rel} includes <meta name="theme-color" content="#060b11" /> inside <head>`,
  );
}

// S49 & S50: Runtime VM verification of story-reader.js AbortController cancellation and navDetails focusout closing
class FakeStoryEl {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.innerHTML = '';
    this.hidden = false;
    this.open = false;
    this.children = [];
    this.parentNode = null;
    this.listeners = {};
    this.classList = {
      set: new Set(),
      add(c) { this.set.add(c); },
      remove(c) { this.set.delete(c); },
      toggle(c, force) {
        const on = force === undefined ? !this.set.has(c) : Boolean(force);
        if (on) this.set.add(c);
        else this.set.delete(c);
      },
      contains(c) { return this.set.has(c); },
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
  focus() {}
  scrollIntoView() {}
  querySelector(sel) {
    if (sel === 'summary') return this.children.find((c) => c.tagName === 'SUMMARY') || null;
    return null;
  }
}

(async () => {
  const reader = new FakeStoryEl('section', { 'data-story-reader': '', 'data-story-default': 'chapters/ch1.md' });
  const navDetails = new FakeStoryEl('details');
  const navSummary = new FakeStoryEl('summary', {}, '章节目录');
  const btn1 = new FakeStoryEl('button', { 'data-story-src': 'chapters/ch1.md' }, '第一章');
  const btn2 = new FakeStoryEl('button', { 'data-story-src': 'chapters/ch2.md' }, '第二章');
  navDetails.appendChild(navSummary);
  navDetails.appendChild(btn1);
  navDetails.appendChild(btn2);

  const status = new FakeStoryEl('p', { 'data-story-status': '' });
  const content = new FakeStoryEl('article', { 'data-story-content': '' });
  const panel = new FakeStoryEl('div');
  const pager = new FakeStoryEl('div', { 'data-story-pager': '' });
  const prevBtn = new FakeStoryEl('button', { 'data-story-prev': '' });
  const nextBtn = new FakeStoryEl('button', { 'data-story-next': '' });
  const outsideFocusTarget = new FakeStoryEl('a');

  reader.querySelector = (sel) => {
    const map = {
      '[data-story-status]': status,
      '[data-story-content]': content,
      '.reader-panel': panel,
      '.reader-nav-details': navDetails,
      '[data-story-pager]': pager,
      '[data-story-prev]': prevBtn,
      '[data-story-next]': nextBtn,
    };
    return map[sel] || null;
  };
  reader.querySelectorAll = (sel) => (sel === '[data-story-src]' ? [btn1, btn2] : []);

  const fetchCalls = [];
  const fakeWindow = {
    location: { href: 'https://oasis7.tech/story/', search: '', protocol: 'https:' },
    history: { replaceState() {}, pushState() {} },
    matchMedia: () => ({ matches: true }),
    addEventListener() {},
    fetch(src, init = {}) {
      return new Promise((resolve, reject) => {
        const entry = { src, signal: init.signal || null, resolve, reject };
        fetchCalls.push(entry);
        if (init.signal) {
          init.signal.addEventListener('abort', () => {
            reject(Object.assign(new Error('The operation was aborted.'), { name: 'AbortError' }));
          });
        }
      });
    },
  };

  const fakeDocument = {
    querySelector: (sel) => (sel === '[data-story-reader]' ? reader : null),
    querySelectorAll: () => [],
    addEventListener() {},
  };

  vm.runInNewContext(storyReaderJs, {
    window: fakeWindow,
    document: fakeDocument,
    AbortController,
    URL,
    URLSearchParams,
  });

  // Initial loadChapter('chapters/ch1.md') is now in flight
  assert.equal(fetchCalls.length, 1, 'S49: initial chapter fetch started');
  assert.ok(fetchCalls[0].signal, 'S49: fetch receives an AbortSignal');
  assert.equal(fetchCalls[0].signal.aborted, false);

  // Rapidly click chapter 2 before chapter 1 finishes -> chapter 1 AbortSignal must abort immediately
  btn2.dispatch('click');
  assert.equal(fetchCalls.length, 2, 'S49: second chapter fetch started');
  assert.equal(fetchCalls[0].signal.aborted, true, 'S49: superseded chapter fetch is aborted via AbortController');
  assert.equal(fetchCalls[1].signal.aborted, false, 'S49: active chapter fetch remains live');

  // Resolve chapter 2 and flush microtasks
  fetchCalls[1].resolve({
    ok: true,
    status: 200,
    text: async () => '# 第二章标题\n\n灯亮起来了。',
  });
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(reader.getAttribute('data-reader-state'), 'ready', 'S49: aborted ch1 rejection never clobbers ch2 ready state');
  assert.ok(content.innerHTML.includes('第二章标题'), 'S49: active chapter markdown renders cleanly');

  // S50: focusout inside navDetails keeps disclosure open; focusout to outside element closes it
  navDetails.open = true;
  navDetails.dispatch('focusout', { relatedTarget: btn2 });
  assert.equal(navDetails.open, true, 'S50: moving focus inside .reader-nav-details keeps disclosure open');

  navDetails.dispatch('focusout', { relatedTarget: outsideFocusTarget });
  assert.equal(navDetails.open, false, 'S50: tabbing focus outside .reader-nav-details auto-closes disclosure');

  console.log('Slice UX-33 (S49-S54) static & VM runtime checks passed.');
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
