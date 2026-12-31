export const safeAlternativeStyles = `
.safe-alternative-panel {
  min-width: 0;
  margin-block: 0.5rem 0.75rem;
  border: 1px solid rgba(152, 177, 150, 0.24);
  border-radius: 10px;
  background: rgba(11, 18, 15, 0.78);
  overflow: hidden;
}
.safe-alternative-panel > summary {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 9px 12px;
  cursor: pointer;
  list-style: none;
  color: var(--text, #eef4ef);
  font-size: 12.5px;
  font-weight: 700;
  background: rgba(141, 199, 170, 0.06);
  user-select: none;
}
.safe-alternative-panel > summary::-webkit-details-marker {
  display: none;
}
.safe-alternative-panel > summary::after {
  content: "▾";
  color: var(--muted-strong, #b8c9bc);
  font-size: 12px;
  transition: transform 0.15s ease;
}
.safe-alternative-panel[open] > summary {
  border-bottom: 1px solid rgba(152, 177, 150, 0.16);
}
.safe-alternative-panel[open] > summary::after {
  transform: rotate(180deg);
}
.safe-alternative-panel__body {
  display: grid;
  gap: 8px;
  padding: 9px 12px 11px;
  min-width: 0;
}
.safe-alternative-panel p {
  margin: 0;
  overflow-wrap: anywhere;
  line-height: 1.4;
  font-size: 12px;
  color: var(--muted-strong, #b8c9bc);
}
.safe-alternative-panel label {
  display: grid;
  gap: 4px;
  margin: 0;
  min-width: 0;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--muted-strong, #b8c9bc);
}
.safe-alternative-panel input,
.safe-alternative-panel textarea {
  box-sizing: border-box;
  width: 100%;
  min-width: 0;
  max-width: 100%;
  font: inherit;
  font-size: 12px;
  padding: 7px 9px;
  border-radius: 7px;
  border: 1px solid rgba(152, 177, 150, 0.26);
  background: rgba(7, 11, 9, 0.88);
  color: var(--text, #eef4ef);
}
.safe-alternative-panel textarea {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: 11.5px;
  min-height: 50px;
  resize: vertical;
}
.safe-alternative-panel__actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.safe-alternative-panel button {
  max-width: 100%;
  white-space: normal;
  overflow-wrap: anywhere;
  min-height: 32px;
  padding: 5px 11px;
  border-radius: 8px;
  border: 1px solid rgba(152, 177, 150, 0.28);
  background: rgba(152, 177, 150, 0.09);
  color: var(--text, #eef4ef);
  font: inherit;
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}
.safe-alternative-panel button.safe-alternative-panel__btn--primary {
  border-color: rgba(244, 193, 93, 0.54);
  background: rgba(244, 193, 93, 0.16);
  color: #fff8e7;
}
.safe-alternative-panel button:disabled {
  opacity: 0.48;
  cursor: not-allowed;
}
.safe-alternative-panel__status {
  display: inline-flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  padding: 5px 9px;
  border-radius: 7px;
  border: 1px solid rgba(141, 199, 170, 0.24);
  background: rgba(141, 199, 170, 0.08);
  color: #d8efe3 !important;
  font-size: 11.5px !important;
  font-weight: 600;
}
.safe-alternative-panel__request-strip {
  display: flex;
  flex-wrap: wrap;
  gap: 5px 10px;
  padding: 6px 9px;
  border-radius: 7px;
  border: 1px solid rgba(152, 177, 150, 0.18);
  background: rgba(7, 12, 10, 0.55);
  font-size: 11.5px;
  color: var(--muted-strong, #b8c9bc);
}
.safe-alternative-panel article {
  display: grid;
  gap: 6px;
  border: 1px solid rgba(152, 177, 150, 0.24);
  border-radius: 8px;
  background: rgba(7, 12, 10, 0.72);
  padding: 8px 10px;
  margin-block: 3px;
  min-width: 0;
}
.safe-alternative-panel article h4 {
  margin: 0;
  font-size: 12.5px;
  color: var(--text, #eef4ef);
}
.safe-alternative-panel__candidate-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 155px), 1fr));
  gap: 4px 10px;
  min-width: 0;
}
.safe-alternative-panel__candidate-details {
  border-top: 1px solid rgba(152, 177, 150, 0.14);
  padding-top: 4px;
  font-size: 11.5px;
  color: var(--muted-strong, #b8c9bc);
}
.safe-alternative-panel__candidate-details > summary {
  cursor: pointer;
  font-weight: 600;
  user-select: none;
}
.safe-alternative-panel__candidate-details-body {
  display: grid;
  gap: 3px;
  padding-top: 4px;
}
.safe-alternative-panel :focus-visible {
  outline: 2px solid rgba(244, 193, 93, 0.85);
  outline-offset: 2px;
}
.safe-alternative-panel__field { display: grid; gap: 5px; min-width: 0; }
.safe-alternative-panel__field-head { display: flex; align-items: center; justify-content: space-between; gap: 6px; flex-wrap: wrap; }
.safe-alternative-panel__helper-bar { display: inline-flex; flex-wrap: wrap; gap: 5px; }
.safe-alternative-panel button.safe-alternative-panel__btn--helper { min-height: 25px; padding: 2px 8px; font-size: 11px; border-radius: 999px; background: rgba(141, 199, 170, 0.1); border-color: rgba(141, 199, 170, 0.3); }
.safe-alternative-panel__actions--split { justify-content: space-between; align-items: center; }
.safe-alternative-panel__recovery-group { display: inline-flex; flex-wrap: wrap; gap: 6px; padding-left: 6px; border-left: 1px solid rgba(152, 177, 150, 0.2); }
.entry-menu__account-scroll { max-height: min(60dvh, calc(100dvh - 140px)); overflow-y: auto; overscroll-behavior: contain; padding-right: 2px; }
`;

export function ensureSafeAlternativeStyles(doc = globalThis.document) {
  if (!doc?.head) return;
  if (doc.head.querySelector('style[data-viewer-scoped-style="safe-alternative"]')) return;
  const styleEl = doc.createElement("style");
  styleEl.setAttribute("data-viewer-scoped-style", "safe-alternative");
  styleEl.textContent = safeAlternativeStyles;
  doc.head.appendChild(styleEl);
}
