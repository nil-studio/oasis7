const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

const zhDocsHub = read('site/doc/cn/index.html');
const enDocsHub = read('site/doc/en/index.html');
const zhManual = read('site/doc/cn/viewer-manual.html');
const enManual = read('site/doc/en/viewer-manual.html');
const zhOverview = read('site/doc/cn/project-overview.html');
const enOverview = read('site/doc/en/project-overview.html');
const zhDevlog = read('site/devlog/index.html');
const enDevlog = read('site/en/devlog/index.html');
const zhIron = read('site/devlog/first-iron-batch/index.html');
const enIron = read('site/en/devlog/first-iron-batch/index.html');
const zhDiscovery = read('site/devlog/discovery-first/index.html');
const enDiscovery = read('site/en/devlog/discovery-first/index.html');
const zhObservations = read('site/observations/index.html');
const enObservations = read('site/en/observations/index.html');
const stylesLayout = read('site/assets/styles_layout.css');
const stylesCss = read('site/assets/styles.css');
const appJs = read('site/assets/app.js');

// S25: Docs Hub removes redundant .doc-entry-note disclaimers, trims duplicate #paths cards from 6 to 4, keeps same-site project-overview.html in-tab, and fixes Chinese spacing
for (const [label, html] of [
  ['site/doc/cn/index.html', zhDocsHub],
  ['site/doc/en/index.html', enDocsHub],
]) {
  assert.ok(
    !html.includes('class="doc-entry-note"'),
    `S25: ${label} removes stacked .doc-entry-note disclaimers in favor of concise hero framing`,
  );
  assert.ok(
    html.includes('<a href="#paths">'),
    `S25: ${label} exposes #paths in primary section navigation`,
  );
  const pathsSection = html.match(/<section id="paths"[\s\S]*?<\/section>/);
  assert.ok(pathsSection, `S25: ${label} retains #paths section`);
  const pathCards = (pathsSection[0].match(/<article class="doc-card">/g) || []).length;
  assert.equal(
    pathCards,
    4,
    `S25: ${label} deduplicates #paths from 6 cards down to 4 focused goal paths`,
  );
  assert.ok(
    !/href="project-overview\.html"[^>]*target="_blank"/.test(html),
    `S25: ${label} opens same-site project-overview.html in the current tab across both #paths and #catalog`,
  );
}
assert.ok(
  !zhDocsHub.includes('受限可玩技术预览 阶段') &&
    !zhDocsHub.includes('当前为 受限可玩技术预览') &&
    !zhDocsHub.includes('正式公开发布 或赛季上线'),
  'S25: site/doc/cn/index.html removes stray spaces inside Chinese phrases',
);

// S26: Viewer Manual folds 51-line agent-browser capture script into default-collapsed <details>, adds #scope nav anchor, fixes Chinese spacing, and adds footer navigation
for (const [label, html, scopeLabel] of [
  ['site/doc/cn/viewer-manual.html', zhManual, '<a href="#scope">能力边界</a>'],
  ['site/doc/en/viewer-manual.html', enManual, '<a href="#scope">Scope</a>'],
]) {
  assert.ok(
    html.includes('<details class="doc-script-details" data-doc-script-disclosure>') &&
      !html.includes('<details class="doc-script-details" data-doc-script-disclosure open'),
    `S26: ${label} folds 51-line agent-browser script into a default-collapsed <details> disclosure`,
  );
  assert.ok(
    html.includes('<section id="scope" class="section" data-reveal>') && html.includes(scopeLabel),
    `S26: ${label} wires id="scope" to topbar section navigation`,
  );
  assert.ok(
    html.includes('<footer class="footer">') && html.includes('class="footer-links"'),
    `S26: ${label} provides bottom footer navigation back to Docs Hub and Main Site`,
  );
}
assert.ok(
  !zhManual.includes('Launcher 会话 是否运行') && zhManual.includes('Launcher 会话是否运行'),
  'S26: site/doc/cn/viewer-manual.html fixes Chinese spacing in troubleshooting item',
);

// S27: styles_layout.css scopes .docs-main .docs-hero h1 measure/scale; project-overview.html wires #architecture nav anchor and footer links
assert.ok(
  stylesLayout.includes('.docs-main .docs-hero h1 {\n  max-width: 24ch;\n  font-size: clamp(1.9rem, 3.6vw, 2.85rem);'),
  'S27: styles_layout.css scopes .docs-main .docs-hero h1 to normal 24ch document measure instead of homepage 9ch/5rem poster h1',
);
for (const [label, html, archNav] of [
  ['site/doc/cn/project-overview.html', zhOverview, '<a href="#architecture">技术底座</a>'],
  ['site/doc/en/project-overview.html', enOverview, '<a href="#architecture">Architecture</a>'],
]) {
  assert.ok(
    html.includes('<section id="architecture" class="section" data-reveal>') && html.includes(archNav),
    `S27: ${label} wires id="architecture" to topbar section navigation`,
  );
  assert.ok(
    html.includes('<div class="footer-links">') && html.includes('<a href="index.html">'),
    `S27: ${label} includes bottom footer return links`,
  );
}
assert.ok(
  !zhOverview.includes('正式公开发布 或赛季上线') && zhOverview.includes('正式公开发布或赛季上线'),
  'S27: site/doc/cn/project-overview.html fixes Chinese spacing in status timeline',
);

// S28: Devlog nav active/aria-current markers & >=44px touch targets on .docs-main details > summary, .content-page .text-link, and .footer-links a
assert.ok(
  zhDevlog.includes('<a class="active" aria-current="page" href="../devlog/">开发进展</a>'),
  'S28: site/devlog/index.html marks active Devlog nav item with class="active" and aria-current="page"',
);
assert.ok(
  enDevlog.includes('<a class="active" aria-current="page" href="../../en/devlog/">Development</a>'),
  'S28: site/en/devlog/index.html marks active Devlog nav item with class="active" and aria-current="page"',
);
for (const [label, html] of [
  ['site/devlog/first-iron-batch/index.html', zhIron],
  ['site/en/devlog/first-iron-batch/index.html', enIron],
  ['site/devlog/discovery-first/index.html', zhDiscovery],
  ['site/en/devlog/discovery-first/index.html', enDiscovery],
]) {
  assert.ok(
    /<a class="active"(?:\s+aria-current="true")?\s+href="[^"]*devlog\/">/.test(html),
    `S28: ${label} highlights parent Devlog nav section`,
  );
}
assert.ok(
  stylesLayout.includes('.docs-main details > summary {\n  display: flex;\n  align-items: center;\n  min-height: 44px;') &&
    stylesLayout.includes('.content-page .text-link,\n.footer-links a {\n  display: inline-flex;\n  align-items: center;\n  min-height: 44px;\n}'),
  'S28: styles_layout.css enforces >=44px touch height on .docs-main details > summary, .content-page .text-link, and .footer-links a',
);

// S29: English devlog colon spacing & ISO date normalization + Chinese observations truthfulness copy alignment
assert.ok(
  !enIron.includes('</strong>12') &&
    !enIron.includes('</strong>four') &&
    !enIron.includes('</strong>three') &&
    !enIron.includes('</strong>the') &&
    enIron.includes('<li><strong>Construction inputs:</strong> 12 structural frames'),
  'S29: site/en/devlog/first-iron-batch/index.html restores space after colon in reconciliation list',
);
assert.ok(
  enDiscovery.includes('<time datetime="2026-10-14">2026-10-14</time>') &&
    !enDiscovery.includes('14 October 2026'),
  'S29: site/en/devlog/discovery-first/index.html normalizes date display to ISO YYYY-MM-DD',
);
assert.ok(
  zhObservations.includes('我们不会用虚构事件填充本列表。') &&
    enObservations.includes('We do not fill this list with invented events.'),
  'S29: site/observations/index.html aligns empty-state truthfulness statement with English page',
);

// Line budgets
assert.ok(
  stylesCss.split('\n').length <= 1000,
  `site/assets/styles.css stays <= 1000 lines (got ${stylesCss.split('\n').length})`,
);
assert.ok(
  appJs.split('\n').length <= 800,
  `site/assets/app.js stays <= 800 lines (got ${appJs.split('\n').length})`,
);

// S30: Runtime VM verification of hash-initialized bindActiveNav() and unique heading-scoped aria-labels in bindDocCodeBlocks()
class FakeEl {
  constructor(tagName = 'div', attrs = {}, textContent = '') {
    this.tagName = tagName.toUpperCase();
    this.attrs = { ...attrs };
    this.textContent = textContent;
    this.children = [];
    this.parentNode = null;
    this.listeners = {};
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
  insertBefore(node, ref) {
    node.parentNode = this;
    const idx = this.children.indexOf(ref);
    if (idx >= 0) this.children.splice(idx, 0, node);
    else this.children.push(node);
    return node;
  }
  addEventListener(type, fn) {
    (this.listeners[type] ||= []).push(fn);
  }
  click() {
    for (const fn of this.listeners.click || []) fn({ button: 0 });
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
  docRoot.lang = 'en';
  const mainEl = new FakeEl('main', { id: 'top', class: 'docs-main' });
  const secQuick = new FakeEl('section', { id: 'quickstart' });
  const h2Quick = new FakeEl('h2', {}, 'Local Real LLM Game Test');
  const pre1 = new FakeEl('pre');
  pre1.appendChild(new FakeEl('code', {}, './scripts/run-launcher-stack.sh'));
  secQuick.appendChild(h2Quick);
  secQuick.appendChild(pre1);

  const secLoop = new FakeEl('section', { id: 'web-loop' });
  const h2Loop = new FakeEl('h2', {}, 'Web Loop');
  const detailsScript = new FakeEl('details', { class: 'doc-script-details' });
  const summaryScript = new FakeEl('summary', {}, 'Expand full agent-browser capture script');
  const pre2 = new FakeEl('pre');
  pre2.appendChild(new FakeEl('code', {}, 'agent-browser --version'));
  detailsScript.appendChild(summaryScript);
  detailsScript.appendChild(pre2);
  secLoop.appendChild(h2Loop);
  secLoop.appendChild(detailsScript);

  const secScope = new FakeEl('section', { id: 'scope' });
  const secTrouble = new FakeEl('section', { id: 'troubleshooting' });
  mainEl.appendChild(secQuick);
  mainEl.appendChild(secLoop);
  mainEl.appendChild(secScope);
  mainEl.appendChild(secTrouble);

  const linkQuick = new FakeEl('a', { href: '#quickstart' }, 'Local Real Test');
  const linkLoop = new FakeEl('a', { href: '#web-loop' }, 'Web Loop');
  const linkScope = new FakeEl('a', { href: '#scope' }, 'Scope');
  const linkTrouble = new FakeEl('a', { href: '#troubleshooting' }, 'Troubleshooting');
  const nav = new FakeEl('nav', { 'data-section-nav': '' });
  nav.querySelectorAll = () => [linkQuick, linkLoop, linkScope, linkTrouble];

  const winListeners = {};
  const pendingTimers = [];
  const appWin = {
    location: {
      href: 'https://oasis7.tech/doc/en/viewer-manual.html#scope',
      pathname: '/doc/en/viewer-manual.html',
      search: '',
      hash: '#scope',
      origin: 'https://oasis7.tech',
    },
    navigator: {
      language: 'en-US',
      languages: ['en-US'],
      clipboard: { writeText: async () => {} },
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
    addEventListener(type, fn) {
      (winListeners[type] ||= []).push(fn);
    },
    oasis7Release: { releaseApi: () => '', assetUrl: (_c, u) => u, fromRelease: () => ({}) },
  };
  const sectionsById = {
    quickstart: secQuick,
    'web-loop': secLoop,
    scope: secScope,
    troubleshooting: secTrouble,
  };
  const appDoc = {
    documentElement: docRoot,
    body: new FakeEl('body'),
    createElement: (tag) => new FakeEl(tag),
    getElementById: (id) => sectionsById[id] || null,
    querySelector: (sel) => (sel === '[data-section-nav]' ? nav : null),
    querySelectorAll: (sel) => (sel === '.docs-main pre' ? [pre1, pre2] : []),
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

  // 1. bindActiveNav initializes from location.hash (#scope) instead of hardcoding links[0] (#quickstart)
  assert.equal(
    linkScope.getAttribute('aria-current'),
    'location',
    'S30: bindActiveNav highlights link matching initial window.location.hash (#scope)',
  );
  assert.equal(
    linkQuick.getAttribute('aria-current'),
    null,
    'S30: first link is not falsely marked active when location.hash targets #scope',
  );

  // 2. hashchange updates active nav link to #troubleshooting
  appWin.location.hash = '#troubleshooting';
  for (const fn of winListeners.hashchange || []) fn();
  assert.equal(
    linkTrouble.getAttribute('aria-current'),
    'location',
    'S30: hashchange synchronizes aria-current="location" to #troubleshooting',
  );
  assert.equal(linkScope.getAttribute('aria-current'), null, 'S30: previous #scope active link is cleared');

  // 3. Each focusable <pre> and copy <button> receives a unique, context-specific aria-label
  assert.equal(pre1.getAttribute('role'), 'region', 'S30: focusable <pre> declares role="region" for valid aria-label');
  assert.equal(
    pre1.getAttribute('aria-label'),
    'Code block 1: Local Real LLM Game Test',
    'S30: first code block derives aria-label from nearest H2 and index',
  );
  assert.equal(
    pre2.getAttribute('aria-label'),
    'Code block 2: Expand full agent-browser capture script',
    'S30: second code block inside <details> derives unique aria-label from <summary> and index',
  );
  assert.notEqual(
    pre1.getAttribute('aria-label'),
    pre2.getAttribute('aria-label'),
    'S30: multiple focusable code blocks carry distinct accessible names',
  );

  const btn1 = secQuick.children[1].children[0];
  const btn2 = detailsScript.children[1].children[0];
  assert.equal(
    btn1.getAttribute('aria-label'),
    'Copy Code block 1: Local Real LLM Game Test',
    'S30: first copy button carries unique context-aware aria-label',
  );
  assert.equal(
    btn2.getAttribute('aria-label'),
    'Copy Code block 2: Expand full agent-browser capture script',
    'S30: second copy button carries unique context-aware aria-label',
  );
  btn1.click();
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(
    btn1.getAttribute('aria-label'),
    'Copied (Code block 1: Local Real LLM Game Test)',
    'S30: copied state updates aria-label while preserving block identity',
  );
  while (pendingTimers.length) pendingTimers.shift()();
  assert.equal(
    btn1.getAttribute('aria-label'),
    'Copy Code block 1: Local Real LLM Game Test',
    'S30: timeout restores idle context-aware aria-label',
  );

  console.log('ok: site Slice UX-21 (S25-S30) tests passed');
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
