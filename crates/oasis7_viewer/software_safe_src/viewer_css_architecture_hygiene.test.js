import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { readExpandedCssSync } from "./test_support/read_expanded_css.js";

const VIEWER_ROOT = resolve(import.meta.dirname, "..");

const DECOMPRESSED_BASE_STYLESHEETS = [
  "viewer_base.css",
  "viewer_base_tokens.css",
  "viewer_base_visual_fixtures.css",
  "viewer_base_shell_surfaces.css",
  "viewer_base_cards.css",
  "viewer_base_layout.css",
  "viewer_base_stage_controls.css",
  "viewer_base_components.css",
  "viewer_base_overlays.css",
];

describe("Viewer base CSS layered architecture & line-hygiene contracts (#11980)", () => {
  it("keeps viewer_base_tokens.css dedicated to design tokens & base resets with zero visual-fixture overrides", () => {
    const tokensCss = readFileSync(resolve(VIEWER_ROOT, "viewer_base_tokens.css"), "utf8");
    const lines = tokensCss.split("\n").length - (tokensCss.endsWith("\n") ? 1 : 0);
    expect(tokensCss).toContain(":root {");
    expect(tokensCss).not.toContain("data-viewer-visual-fixture");
    expect(lines).toBeLessThanOrEqual(250);

    const visualFixturesCss = readFileSync(
      resolve(VIEWER_ROOT, "viewer_base_visual_fixtures.css"),
      "utf8",
    );
    expect(visualFixturesCss).toContain("#app[data-viewer-visual-fixture]");
  });

  it("keeps all viewer_base*.css stylesheets below the 950-line soft ratchet with zero >240-char code-golf lines", () => {
    for (const fileName of DECOMPRESSED_BASE_STYLESHEETS) {
      const content = readFileSync(resolve(VIEWER_ROOT, fileName), "utf8");
      const lines = content.split("\n");
      const lineCount = content.endsWith("\n") ? lines.length - 1 : lines.length;
      expect(lineCount, `${fileName} line count`).toBeLessThanOrEqual(900);
      const longLines = lines
        .map((text, idx) => ({ line: idx + 1, length: text.length }))
        .filter((item) => item.length > 240);
      expect(longLines, `${fileName} lines exceeding 240 chars`).toEqual([]);
    }

    expect(readExpandedCssSync("viewer_base.css")).toContain(".command-surface__diagnostic-strip .badge");
  });
});
