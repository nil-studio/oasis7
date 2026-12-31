// Scoped component styles stay in the JS bundle; injected once into document.head.
export const modelConnectionStyles = `
.model-connection-panel { margin-block: .65rem; padding: .7rem .8rem; border: 1px solid var(--border, #777); border-radius: .5rem; min-width: 0; }
.model-connection-panel summary { cursor: pointer; font-weight: 600; display: flex; align-items: center; justify-content: space-between; gap: .5rem; flex-wrap: wrap; }
.model-connection-panel p { overflow-wrap: anywhere; line-height: 1.45; margin-block: .35rem; }
.model-connection-panel label { display: grid; gap: .35rem; margin-block: .45rem; min-width: 0; }
.model-connection-panel select, .model-connection-panel input[type=password], .model-connection-panel input[type=text] { box-sizing: border-box; width: 100%; min-width: 0; max-width: 100%; font: inherit; padding: .45rem .5rem; }
.model-connection-panel .model-connection-panel__check { display: flex; align-items: flex-start; gap: .5rem; }
.model-connection-panel__check input { flex: 0 0 auto; margin-top: .22rem; }
.model-connection-panel__actions { display: flex; flex-wrap: wrap; gap: .5rem; align-items: center; }
.model-connection-panel__hint { margin: .2rem 0 .35rem; font-size: 12px; line-height: 1.35; color: var(--muted-strong, #b8c8c0); }
.model-connection-panel__compact-strip { margin: .25rem 0; padding: .3rem .55rem; border-radius: 6px; border: 1px solid rgba(148, 163, 184, 0.22); background: rgba(15, 23, 20, 0.55); font-size: 12.5px; line-height: 1.4; color: var(--muted-strong, #cbd5e1); }
.model-connection-panel__meters { display: grid; grid-template-columns: repeat(auto-fit, minmax(140px, 1fr)); gap: .4rem; margin-block: .2rem .45rem; }
.model-connection-panel__meter { width: 100%; height: 6px; accent-color: var(--accent, #8dc7aa); }
.model-connection-panel button { white-space: normal; overflow-wrap: anywhere; min-height: 2.75rem; font: inherit; margin-block: .15rem; }
.model-connection-panel :focus-visible { outline: 2px solid currentColor; outline-offset: 3px; }
.first-session-pane { min-width: 0; }
.first-session-pane select, .first-session-pane input[type=number], .first-session-pane button { box-sizing: border-box; min-height: 2.75rem; font: inherit; }
.first-session-pane select, .first-session-pane input[type=number] { width: 100%; min-width: 0; max-width: 100%; padding: .45rem .6rem; }
.first-session-pane button { white-space: normal; overflow-wrap: anywhere; }
.first-session-pane__actions { display: flex; flex-wrap: wrap; gap: .6rem; align-items: center; }
.first-session-field-error { margin: .25rem 0; font-size: 12.5px; color: #fca5a5; overflow-wrap: anywhere; }
.first-session-steps { display: grid; grid-template-columns: repeat(auto-fit, minmax(132px, 1fr)); gap: 8px; list-style: none; padding: 0; margin: 4px 0 8px; }
.first-session-steps__item { display: flex; align-items: center; gap: 6px; padding: 6px 10px; border-radius: 8px; font-size: 12px; font-weight: 600; border: 1px solid rgba(148, 163, 184, 0.24); background: rgba(11, 18, 16, 0.66); color: var(--muted, #9ca89a); }
.first-session-steps__item[data-step-state="done"] { border-color: rgba(126, 211, 166, 0.48); background: rgba(16, 85, 58, 0.24); color: #d1fae5; }
.first-session-steps__item[data-step-state="current"] { border-color: rgba(244, 193, 93, 0.58); background: rgba(244, 193, 93, 0.14); color: #fff8e7; }
.first-session-workspace { display: grid; gap: 10px; padding: 12px; border-radius: 10px; border: 1px solid rgba(148, 163, 184, 0.28); background: rgba(11, 18, 16, 0.72); margin: 4px 0 8px; min-width: 0; }
.first-session-workspace[data-preparation-mode="true"] { border-style: dashed; border-color: rgba(148, 163, 184, 0.42); }
.first-session-workspace__header { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: 8px; min-width: 0; overflow-wrap: anywhere; }
.first-session-workspace__badge { font-size: 12px; font-weight: 600; padding: 2px 8px; border-radius: 999px; border: 1px solid rgba(244, 193, 93, 0.48); background: rgba(244, 193, 93, 0.12); color: #fff8e7; }
.first-session-workspace__grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(170px, 1fr)); gap: 8px; margin: 0; min-width: 0; }
.first-session-workspace__cell { padding: 8px 10px; border-radius: 8px; border: 1px solid rgba(148, 163, 184, 0.18); background: rgba(15, 23, 20, 0.65); font-size: 13px; line-height: 1.45; min-width: 0; overflow-wrap: anywhere; }
.first-session-workspace__focus { display: grid; gap: 6px; padding: 8px 10px; border-radius: 8px; border-left: 3px solid rgba(244, 193, 93, 0.72); background: rgba(244, 193, 93, 0.08); font-size: 13px; line-height: 1.45; min-width: 0; overflow-wrap: anywhere; }
.smelter-delegation-focus { display: grid; gap: 10px; padding: 12px; border-radius: 10px; border: 1px solid rgba(148, 163, 184, 0.28); background: rgba(11, 18, 16, 0.78); margin: 4px 0; }
.smelter-delegation-focus__header { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: 8px; }
.smelter-delegation-focus__badge { font-size: 12px; font-weight: 600; padding: 2px 8px; border-radius: 999px; border: 1px solid rgba(244, 193, 93, 0.48); background: rgba(244, 193, 93, 0.14); color: #fff8e7; }
.smelter-delegation-focus__badge[data-phase="settled"] { border-color: rgba(126, 211, 166, 0.54); background: rgba(16, 85, 58, 0.28); color: #d1fae5; }
.smelter-delegation-focus__badge[data-phase="unknown"], .smelter-delegation-focus__badge[data-phase="rejected"] { border-color: rgba(248, 113, 113, 0.54); background: rgba(127, 29, 29, 0.28); color: #fee2e2; }
.smelter-delegation-focus__grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 8px; }
.smelter-delegation-focus__cell { padding: 8px 10px; border-radius: 8px; border: 1px solid rgba(148, 163, 184, 0.18); background: rgba(15, 23, 20, 0.65); font-size: 13px; line-height: 1.45; }
.smelter-delegation-focus__actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
.smelter-delegation-focus button { min-height: 2.75rem; font: inherit; white-space: normal; overflow-wrap: anywhere; }
.smelter-delegation-focus__check { display: flex; align-items: flex-start; gap: 8px; font-size: 13px; line-height: 1.45; }
`;

export function ensureModelConnectionStyles(doc = globalThis.document) {
  if (!doc?.head) return;
  if (doc.head.querySelector('style[data-viewer-scoped-style="model-connection"]')) return;
  const styleEl = doc.createElement("style");
  styleEl.setAttribute("data-viewer-scoped-style", "model-connection");
  styleEl.textContent = modelConnectionStyles;
  doc.head.appendChild(styleEl);
}
