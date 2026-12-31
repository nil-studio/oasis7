const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const repoRoot = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(repoRoot, rel), 'utf8');

const zhHome = read('site/index.html');
const enHome = read('site/en/index.html');
const storyHtml = read('site/story/index.html');
const zhDeck = read('site/deck/index.html');
const enDeck = read('site/deck/en/index.html');
const deckCss = read('site/deck/deck.css');
const stylesLayout = read('site/assets/styles_layout.css');
const stylesResponsive = read('site/assets/styles_responsive.css');
const stylesCss = read('site/assets/styles.css');

// M1: #download removes duplicate .download-candidate-warning, folds .preview-first-steps into default-collapsed <details>, and deduplicates trust-chain <dd>
for (const [label, html] of [
  ['site/index.html', zhHome],
  ['site/en/index.html', enHome],
]) {
  assert.ok(
    !html.includes('class="download-candidate-warning"'),
    `M1: ${label} removes redundant .download-candidate-warning wall inside #package-download`,
  );
  assert.ok(
    html.includes('<details class="preview-first-steps"><summary>'),
    `M1: ${label} folds .preview-first-steps into a default-collapsed <details> disclosure`,
  );
  assert.ok(
    !html.includes('<details class="preview-first-steps" open'),
    `M1: ${label} keeps details.preview-first-steps collapsed by default`,
  );
  assert.ok(
    !html.includes('<dt>信任链状态</dt>') && !html.includes('<dt>Trust-chain status</dt>'),
    `M1: ${label} deduplicates repeated trust-chain <dd> inside .download-support-card`,
  );
  const advancedMatch = html.match(/<ul class="download-advanced-list">([\s\S]*?)<\/ul>/);
  assert.ok(advancedMatch, `M1: ${label} retains .download-advanced-list`);
  const advancedLiCount = (advancedMatch[1].match(/<li>/g) || []).length;
  assert.equal(
    advancedLiCount,
    3,
    `M1: ${label} condenses .download-advanced-list from 5 verbose bullets to 3 concise bullets`,
  );
}
assert.ok(
  stylesCss.includes('.preview-first-steps > summary { min-height: 44px;'),
  'M1: styles.css enforces >=44px touch target on details.preview-first-steps > summary',
);

// M2: #proof merges 3-paragraph .player-role into 1 concise single-line callout and trims .case-meaning
for (const [label, html] of [
  ['site/index.html', zhHome],
  ['site/en/index.html', enHome],
]) {
  const roleMatch = html.match(/<div class="player-role">([\s\S]*?)<\/div>/);
  assert.ok(roleMatch, `M2: ${label} retains .player-role callout`);
  const roleParagraphs = (roleMatch[1].match(/<p>/g) || []).length;
  assert.equal(
    roleParagraphs,
    1,
    `M2: ${label} merges .player-role from 3 separate <p> lines into 1 concise callout`,
  );
  const meaningMatch = html.match(/<p class="case-meaning">([\s\S]*?)<\/p>/);
  assert.ok(meaningMatch, `M2: ${label} retains .case-meaning`);
  assert.ok(
    meaningMatch[1].length <= 165,
    `M2: ${label} trims .case-meaning to <= 165 chars (got ${meaningMatch[1].length})`,
  );
}

// M3: /story/ compacts .docs-hero, removes duplicate .reader-heading preamble, and hides .reader-recovery when ready
assert.ok(
  !storyHtml.includes('class="reader-heading"'),
  'M3: site/story/index.html removes redundant .reader-heading 3-line preamble above .reader-shell',
);
assert.ok(
  storyHtml.includes('class="subtitle">退休者通过远端具身在小行星带点亮绿洲（虚构叙事，不代表当前游戏操作能力）。</p>'),
  'M3: site/story/index.html condenses .docs-hero .subtitle + disclaimer into one crisp line',
);
assert.ok(
  stylesLayout.includes('.story-page .docs-hero {\n  min-height: auto;') &&
    stylesLayout.includes('.story-page .docs-hero::after {\n  display: none;\n}') &&
    stylesLayout.includes('font-size: clamp(1.65rem, 3.2vw, 2.35rem);'),
  'M3: styles_layout.css compacts .story-page .docs-hero height/h1 and suppresses decorative ::after pseudo-code block',
);
assert.ok(
  stylesLayout.includes('.story-reader[data-reader-state="ready"] .reader-recovery {\n  display: none;\n}'),
  'M3: styles_layout.css hides .reader-recovery bar when chapter prose is ready',
);
assert.ok(
  stylesResponsive.includes('.story-page .docs-hero {\n    min-height: auto;\n    padding: 1.15rem 1rem 0.95rem;\n  }') &&
    stylesResponsive.includes('font-size: clamp(1.45rem, 6.2vw, 1.95rem);'),
  'M3: styles_responsive.css compacts mobile .story-page .docs-hero padding and h1 scale',
);

// M4: Deck Slide 09 (.proof-slide) condenses legalistic bullets and merges two stacked .footer-note blocks into one
for (const [label, html] of [
  ['site/deck/index.html', zhDeck],
  ['site/deck/en/index.html', enDeck],
]) {
  const slideCount = (html.match(/<section class="slide /g) || []).length;
  assert.equal(slideCount, 12, `M4: ${label} preserves all 12 slides`);
  const proofSlideMatch = html.match(/<section class="slide proof-slide">([\s\S]*?)<\/section>/);
  assert.ok(proofSlideMatch, `M4: ${label} retains .proof-slide`);
  const footerNoteCount = (proofSlideMatch[1].match(/class="footer-note"/g) || []).length;
  assert.equal(
    footerNoteCount,
    1,
    `M4: ${label} merges stacked .footer-note blocks on .proof-slide into a single concise note`,
  );
  assert.ok(
    proofSlideMatch[1].includes('<code>minimal / twin_region / triad_region</code>'),
    `M4: ${label} preserves controlled replay slice code tokens in merged .footer-note`,
  );
}

// M5: #contribute removes duplicate .doc-links list inside second card that repeated the 3 .cta-row buttons right below
for (const [label, html] of [
  ['site/index.html', zhHome],
  ['site/en/index.html', enHome],
]) {
  const contributeMatch = html.match(/<section id="contribute"[\s\S]*?<\/section>/);
  assert.ok(contributeMatch, `M5: ${label} retains #contribute section`);
  const docLinksCount = (contributeMatch[0].match(/class="doc-links"/g) || []).length;
  assert.equal(
    docLinksCount,
    1,
    `M5: ${label} keeps only the primary 'Read Deeper' .doc-links list in #contribute and removes the duplicate link list above .cta-row`,
  );
}

// M6: Deck Cover/Thesis/Feel copy condensed and mobile top chrome spacing tightened in deck.css
for (const [label, html] of [
  ['site/deck/index.html', zhDeck],
  ['site/deck/en/index.html', enDeck],
]) {
  const coverBoundaryMatch = html.match(/<aside class="cover-boundary-card"[\s\S]*?<span>([\s\S]*?)<\/span>/);
  assert.ok(coverBoundaryMatch, `M6: ${label} retains .cover-boundary-card`);
  assert.ok(
    coverBoundaryMatch[1].trim().length <= 185,
    `M6: ${label} trims .cover-boundary-card span to <= 185 chars (got ${coverBoundaryMatch[1].trim().length})`,
  );
}
assert.ok(
  deckCss.includes('--deck-mobile-top-safe: 7.5rem;'),
  'M6: deck.css tightens --deck-mobile-top-safe from 9.6rem to 7.5rem',
);
assert.ok(
  deckCss.includes('top: 5.35rem;') && deckCss.includes('padding: 7.2rem 1rem 4.2rem;'),
  'M6: deck.css tightens mobile .deck-status top offset and <=520px .slide-shell top padding',
);

// CSS line-budget ratchets
assert.ok(
  stylesCss.split('\n').length <= 1000,
  `site/assets/styles.css stays within <=1000-line budget (got ${stylesCss.split('\n').length})`,
);
assert.ok(
  deckCss.split('\n').length <= 1030,
  `site/deck/deck.css stays within <=1030-line budget (got ${deckCss.split('\n').length})`,
);

console.log('ok: site Slice UX-18 (M1-M6) verbosity & vertical-space convergence tests passed');
