import { expect, it } from "vitest";
import { keepFocusInDialog } from "./viewer_modal_focus.js";

it("keeps late renderer focus in the account modal and releases it on cleanup", () => {
  document.body.innerHTML = '<canvas tabindex="0"></canvas><div role="dialog" tabindex="-1"><button>Sign in</button></div>';
  const dialog = document.querySelector('[role="dialog"]');
  const canvas = document.querySelector("canvas");
  const release = keepFocusInDialog(() => dialog);
  canvas.focus();
  expect(document.activeElement).toBe(dialog.querySelector("button"));
  release();
  canvas.focus();
  expect(document.activeElement).toBe(canvas);
  document.body.innerHTML = "";
});

it("does not redirect focus to a detached dialog", () => {
  const dialog = document.createElement("div");
  document.body.innerHTML = '<button>Continue</button>';
  const release = keepFocusInDialog(() => dialog);
  document.querySelector("button").focus();
  expect(document.activeElement).toBe(document.querySelector("button"));
  release();
  document.body.innerHTML = "";
});

it("allows persistent global viewer controls such as the locale toggle to receive focus while the dialog is open", () => {
  document.body.innerHTML = `
    <div data-viewer-global-control="locale"><button data-testid="viewer-locale-toggle">EN</button></div>
    <canvas tabindex="0"></canvas>
    <div role="dialog" tabindex="-1"><button data-testid="dialog-primary">Sign in</button></div>
  `;
  const dialog = document.querySelector('[role="dialog"]');
  const toggle = document.querySelector('[data-testid="viewer-locale-toggle"]');
  const canvas = document.querySelector("canvas");
  const release = keepFocusInDialog(() => dialog);

  toggle.focus();
  expect(document.activeElement).toBe(toggle);

  canvas.focus();
  expect(document.activeElement).toBe(dialog.querySelector('[data-testid="dialog-primary"]'));

  release();
  document.body.innerHTML = "";
});
