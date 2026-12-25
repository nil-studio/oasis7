import { cleanup, fireEvent, render, screen } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  drawCinematicAnamorphicScopeOverlay,
  drawCinematicNarrativeCommandArc,
  drawCinematicStarlightAndChiaroscuro,
  isCinematicFocusModeActive,
  isCinematicPureTheaterActive,
  resolveCinematicCrisisOrGoalTarget,
  resolveCinematicHeroTarget,
  shouldShowEngineeringAxesInView,
} from "./pixel_world_cinematic_director.js";
import { drawTacticalCoordinateAxes } from "./pixel_world_canvas_topology.js";
import { pixelWorldReadableModuleLabel } from "./pixel_world_identity.js";
import { PixelWorldFocusRail, PixelWorldZoomTierControls } from "./pixel_world_radar_minimap.jsx";
import {
  resolveStageAwareDensityPlan,
  shouldSilenceMacroSatellitePatrolPill,
} from "./pixel_world_stage_density.js";

afterEach(() => {
  document.body.classList.remove("pixel-world-focus-active", "pixel-world-focus-maximized");
  cleanup();
});

function createRecordingContext() {
  const texts = [];
  const quads = [];
  const rects = [];
  return {
    texts,
    quads,
    rects,
    font: "",
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineDashOffset: 0,
    textAlign: "left",
    textBaseline: "alphabetic",
    globalAlpha: 1,
    save() {},
    restore() {},
    beginPath() {},
    closePath() {},
    moveTo() {},
    lineTo() {},
    quadraticCurveTo(cx, cy, x, y) {
      quads.push({ cx, cy, x, y });
    },
    setLineDash() {},
    fill() {},
    stroke() {},
    arc() {},
    fillRect(x, y, w, h) {
      rects.push({ x, y, w, h });
    },
    strokeRect() {},
    createLinearGradient() {
      return { addColorStop() {} };
    },
    createRadialGradient() {
      return { addColorStop() {} };
    },
    measureText(str) {
      return { width: String(str || "").length * 6 };
    },
    fillText(text, x, y) {
      texts.push({ text: String(text), x, y });
    },
  };
}

describe("Round 33 Cinematic View vs Normal View visual, density, and director controls differentiation", () => {
  it("retires engineering coordinate axes in Cinematic View unless cursor-probing, while preserving full survey axes in Normal View", () => {
    const rs = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      selection: { kind: "location", id: "loc-0" },
      locations: [{ id: "loc-0", name: "Citadel", pos: { x_cm: 4_400_000, y_cm: 2_450_000, z_cm: 0 } }],
      agents: [],
    };
    const cam = { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 };

    // Normal View: axes render normally
    expect(isCinematicFocusModeActive(rs)).toBe(false);
    expect(shouldShowEngineeringAxesInView(rs, null, null)).toBe(true);
    const normalCtx = createRecordingContext();
    drawTacticalCoordinateAxes(normalCtx, rs, 1440, 900, cam, null, null, []);
    expect(normalCtx.texts.length).toBeGreaterThan(2);

    // Cinematic View without cursor probe: retires engineering ruler boxes
    document.body.classList.add("pixel-world-focus-active");
    expect(isCinematicFocusModeActive(rs)).toBe(true);
    expect(shouldShowEngineeringAxesInView(rs, null, null)).toBe(false);
    const cineCtx = createRecordingContext();
    drawTacticalCoordinateAxes(cineCtx, rs, 1440, 900, cam, null, null, []);
    expect(cineCtx.texts).toHaveLength(0);

    // Cinematic View WITH active cursor probe: restores live cursor coordinate feedback on demand
    expect(shouldShowEngineeringAxesInView(rs, { x: 640, y: 420 }, null)).toBe(true);
  });

  it("switches stage information density from all-outpost parity in Normal View to Hero Narrative Spotlight + quiet periphery in Cinematic View", () => {
    const metro = {
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      commercial_surface: { active_agent_id: "agent-0" },
      selection: { kind: "location", id: "loc-0" },
      locations: Array.from({ length: 8 }, (_, i) => ({
        id: `loc-${i}`,
        name: `Hub ${i}`,
        marker_role: i < 2 ? "primary_hub" : "logic_anchor",
        pos: { x_cm: 1_400_000 + i * 1_000_000, y_cm: 2_400_000, z_cm: 0 },
      })),
      agents: Array.from({ length: 9 }, (_, i) => ({
        id: `agent-${i}`,
        name: `Rover ${i}`,
        location_id: `loc-${i % 8}`,
        pos: { x_cm: 1_450_000 + (i % 8) * 1_000_000, y_cm: 2_350_000, z_cm: 0 },
      })),
      links: [],
    };
    const cam100 = { zoom: 1.0, pan_x_px: 0, pan_y_px: 0 };

    // Normal View at 100%: solo patrol rovers show operational pills; no hero spotlight override
    const normalPlan = resolveStageAwareDensityPlan(metro, cam100, "auto", true);
    expect(normalPlan.cinematicMode).toBe(false);
    expect(normalPlan.cinematicHeroSpotlight).toBe(false);
    expect(
      shouldSilenceMacroSatellitePatrolPill(metro.agents[4], { wingmanCount: 0 }, metro, null, normalPlan),
    ).toBe(false);

    // Cinematic View at 100%: promotes hero/selected to 2-row spotlight and quiets uninvolved peripheral solo patrol pills
    document.body.classList.add("pixel-world-focus-active");
    const cinePlan = resolveStageAwareDensityPlan(metro, cam100, "auto", true);
    expect(cinePlan.cinematicMode).toBe(true);
    expect(cinePlan.cinematicHeroSpotlight).toBe(true);
    expect(cinePlan.industrialFocalSpotlight).toBe(true);
    expect(
      shouldSilenceMacroSatellitePatrolPill(metro.agents[4], { wingmanCount: 0 }, metro, null, cinePlan),
    ).toBe(true);
    // Active hero rover is never silenced
    expect(
      shouldSilenceMacroSatellitePatrolPill(metro.agents[0], { wingmanCount: 0 }, metro, null, cinePlan),
    ).toBe(false);
  });

  it("renders volumetric chiaroscuro key-lights, quadratic Bézier narrative command arcs, and bilingual Cinema Scope / Pure Theater slates", () => {
    const world = {
      cinematic_focus_mode: true,
      cinematic_maximized: false,
      world_bounds: { width_cm: 10_000_000, depth_cm: 5_000_000 },
      commercial_surface: { active_agent_id: "agent-0" },
      selection: { kind: "location", id: "loc-0" },
      locations: [
        { id: "loc-0", name: "Central Foundry", pos: { x_cm: 3_800_000, y_cm: 2_450_000, z_cm: 0 } },
      ],
      agents: [
        { id: "agent-0", name: "Vanguard 0", location_id: "loc-0", pos: { x_cm: 4_100_000, y_cm: 2_300_000, z_cm: 0 } },
      ],
      spatial_crises: [
        { id: "storm-1", kind: "radiation_storm", phase: "active", pos: { x_cm: 6_600_000, y_cm: 2_250_000, z_cm: 0 } },
      ],
    };
    const cam = { zoom: 1.4, pan_x_px: 0, pan_y_px: 0 };

    expect(resolveCinematicHeroTarget(world)?.id).toBe("agent-0");
    expect(resolveCinematicCrisisOrGoalTarget(world)?.isCrisis).toBe(true);

    const ctxEn = createRecordingContext();
    const lightRes = drawCinematicStarlightAndChiaroscuro(ctxEn, world, 1440, 900, cam, 800);
    expect(lightRes.dustMotes).toBe(28);
    expect(lightRes.keyLights).toBeGreaterThanOrEqual(2);

    expect(drawCinematicNarrativeCommandArc(ctxEn, world, 1440, 900, cam, 800, false)).toBe(true);
    expect(ctxEn.quads.length).toBeGreaterThanOrEqual(2);
    expect(ctxEn.texts.some((t) => t.text.includes("★ Relief Vector"))).toBe(true);

    expect(
      drawCinematicAnamorphicScopeOverlay(ctxEn, world, 1440, 900, cam, { upperLabel: "INDUSTRIAL" }, false),
    ).toBe(true);
    expect(ctxEn.texts.some((t) => t.text.startsWith("● CINEMA SCOPE · ") && t.text.includes("→") && !t.text.includes("INDUSTRIAL"))).toBe(true);

    const pureWorld = { ...world, cinematic_maximized: true, spatial_crises: [], fragment_terrain: [{ id: "f-1", pos: { x_cm: 5_500_000, y_cm: 2_700_000, z_cm: 0 } }] };
    expect(isCinematicPureTheaterActive(pureWorld)).toBe(true);
    const ctxZh = createRecordingContext();
    drawCinematicNarrativeCommandArc(ctxZh, pureWorld, 1440, 900, { zoom: 2.49, pan_x_px: 0, pan_y_px: 0 }, 400, true);
    drawCinematicAnamorphicScopeOverlay(ctxZh, pureWorld, 1440, 900, { zoom: 2.49, pan_x_px: 0, pan_y_px: 0 }, { upperLabel: "开拓初期" }, true);
    expect(ctxZh.texts.some((t) => t.text.includes("★ 采掘航向"))).toBe(true);
    expect(ctxZh.texts.some((t) => t.text.startsWith("● 纯净剧场 · ") && t.text.includes("→") && !t.text.includes("开拓初期"))).toBe(true);
  });

  it("exposes Cinematic Director Shot controls only in Cinematic View, resolves module.name labels, and safely handles blocker:null in Focus surfaces", () => {
    expect(pixelWorldReadableModuleLabel({ id: "mod-1", kind: "factory", name: "Arc Foundry Mk2" }, "mod-1", false)).toBe("Arc Foundry Mk2");

    // Null blocker safety in PixelWorldFocusRail
    const nullBlockerState = {
      commercial_surface: { active_agent_id: "agent-0", blocker: null },
      selection: null,
      locations: [],
      agents: [{ id: "agent-0", name: "Pioneer Rover 0" }],
      links: [],
    };
    const { container: railContainer } = render(() => (
      <PixelWorldFocusRail locale={() => "zh"} renderState={() => nullBlockerState} />
    ));
    expect(railContainer.querySelector(".pixel-world-focus-rail")).toBeTruthy();
    expect(railContainer.querySelector(".pixel-world-focus-rail__item--blocker")).toBeNull();
    cleanup();

    const onShot = vi.fn();
    const onPure = vi.fn();
    const rsWithCrisis = {
      locations: [{ id: "loc-0" }],
      agents: [{ id: "agent-0" }],
      spatial_crises: [{ id: "c-1", phase: "active" }],
    };

    // Normal View: Director buttons hidden
    const { queryByTestId: qNormal } = render(() => (
      <PixelWorldZoomTierControls
        locale={() => "en"}
        cameraState={() => ({ zoom: 1 })}
        renderState={() => rsWithCrisis}
        focusMode={() => false}
        onSetZoom={() => {}}
        onDirectorShot={onShot}
        onTogglePureTheater={onPure}
      />
    ));
    expect(qNormal("cinematic-director-shot-hero")).toBeNull();
    cleanup();

    // Cinematic View: Director buttons active and bilingual
    render(() => (
      <PixelWorldZoomTierControls
        locale={() => "en"}
        cameraState={() => ({ zoom: 1.4 })}
        renderState={() => rsWithCrisis}
        focusMode={() => true}
        maximized={() => false}
        onSetZoom={() => {}}
        onDirectorShot={onShot}
        onTogglePureTheater={onPure}
      />
    ));
    const heroBtn = screen.getByTestId("cinematic-director-shot-hero");
    const crisisBtn = screen.getByTestId("cinematic-director-shot-crisis");
    const pureBtn = screen.getByTestId("cinematic-director-pure-toggle");
    expect(heroBtn).toHaveTextContent("★ Hero");
    expect(crisisBtn).toHaveTextContent("⚡ Crisis");
    expect(pureBtn).toHaveTextContent("✦ Pure");

    fireEvent.click(heroBtn);
    expect(onShot).toHaveBeenCalledWith("hero");
    fireEvent.click(crisisBtn);
    expect(onShot).toHaveBeenCalledWith("crisis");
    fireEvent.click(pureBtn);
    expect(onPure).toHaveBeenCalledTimes(1);
  });
});
